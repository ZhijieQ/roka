use std::{
    borrow::Cow,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures_util::{
    FutureExt,
    future::{BoxFuture, join, join_all},
};
use tokio_postgres::{
    Error, Row,
    types::{ToSql, Type},
};

use crate::{Connection, Pool, Result, measure::measured};

/// What is given to a statement, owned: it is kept until its batch is sent.
pub type Param = Box<dyn ToSql + Sync + Send>;

/// How a transaction begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// For what changes something.
    Write,
    /// For what only reads: it sees one moment throughout.
    Look,
}

/// A transaction that goes to the database in as few trips as can be: it begins with
/// the first statements sent, and ends with the last. Dropped before it is committed it is rolled back.
pub struct Tx {
    db: Connection,
    /// Not said yet that it begins.
    begins: Mutex<Option<&'static str>>,
    over: AtomicBool,
    after: Mutex<Vec<After>>,
    /// Statements sent at the same time go in the order they were asked for, all of each call together.
    sending: Sending,
}

/// The order in which statements of one transaction go out, and how many are on their way.
#[derive(Default)]
pub(crate) struct Sending {
    order: tokio::sync::Mutex<()>,
    under_way: std::sync::atomic::AtomicUsize,
}

/// Counts one as answered when it is.
struct Back<'a>(&'a std::sync::atomic::AtomicUsize);
impl Drop for Back<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Statements that go together: none waits for the answer to the one before it.
#[derive(Default)]
pub struct Batch {
    all: Vec<Statement>,
    after: Vec<After>,
}

/// What this program does once the transaction is through; what it begins there is waited for.
type After = Box<dyn FnOnce() -> Option<BoxFuture<'static, ()>> + Send + Sync>;

struct Statement {
    /// For whoever reads the error.
    what: Cow<'static, str>,
    sql: Cow<'static, str>,
    with: Vec<Param>,
    kind: Kind,
}

enum Kind {
    /// So many rows have to be changed by it, or any number.
    Change(Option<u64>),
    Read,
    /// Words of the transaction itself, such as SAVEPOINT.
    Plain,
}

/// What one statement of a batch gave.
pub enum Got {
    Changed(u64),
    Rows(Vec<Row>),
}

impl Got {
    pub fn rows(self) -> Vec<Row> {
        match self {
            Self::Rows(rows) => rows,
            Self::Changed(_) => Vec::new(),
        }
    }
}

impl Batch {
    /// Adds all of another behind these.
    pub fn append(&mut self, mut other: Self) {
        self.all.append(&mut other.all);
        self.after.append(&mut other.after);
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.after.is_empty()
    }

    /// What each of them says to the database, in their order.
    pub fn statements(&self) -> impl Iterator<Item = &str> {
        self.all.iter().map(|s| &*s.sql)
    }

    /// Has this program do something once the transaction it goes into is committed, and not if it is not. It has to be over at
    /// once, and may be lost: the program can stop in between.
    pub fn after(&mut self, does: impl FnOnce() + Send + Sync + 'static) {
        self.after.push(Box::new(|| {
            does();
            None
        }));
    }

    /// The same for something that takes a moment: whoever committed hears so only when it is done.
    pub fn after_waiting<Fut>(&mut self, does: impl FnOnce() -> Fut + Send + Sync + 'static)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.after.push(Box::new(|| Some(does().boxed())));
    }

    /// Changes rows, `rows` of them: another number is an error.
    pub fn change(
        &mut self,
        what: impl Into<Cow<'static, str>>,
        rows: Option<u64>,
        sql: impl Into<Cow<'static, str>>,
        with: Vec<Param>,
    ) {
        self.all.push(Statement {
            what: what.into(),
            sql: sql.into(),
            with,
            kind: Kind::Change(rows),
        });
    }

    pub fn read(
        &mut self,
        what: impl Into<Cow<'static, str>>,
        sql: impl Into<Cow<'static, str>>,
        with: Vec<Param>,
    ) {
        self.all.push(Statement {
            what: what.into(),
            sql: sql.into(),
            with,
            kind: Kind::Read,
        });
    }

    /// A word of the transaction: SAVEPOINT and the like.
    pub fn say(&mut self, sql: &'static str) {
        self.all.push(Statement {
            what: sql.into(),
            sql: sql.into(),
            with: Vec::new(),
            kind: Kind::Plain,
        });
    }

    /// Sends all of it outside any transaction, each statement by itself.
    pub async fn alone(self, db: &Connection) -> Result<Vec<Got>> {
        self.run(db).await
    }

    /// Sends all of it on a connection, and waits for all of it: the first that went wrong is the error.
    async fn run(self, db: &Connection) -> Result<Vec<Got>> {
        self.run_with(db, None, None).await
    }

    /// The same with one more statement behind it, whose parameters are only borrowed; what it gave comes last.
    /// `turn` is held while they are prepared and sent, not while they are answered: whoever sends on the same connection at the
    /// same time comes before or after all of these.
    async fn run_with(
        self,
        db: &Connection,
        last: Option<Ask<'_>>,
        turn: Option<&Sending>,
    ) -> Result<Vec<Got>> {
        let held = match turn {
            Some(turn) => Some(turn.order.lock().await),
            None => None,
        };
        // Prepared first, one after the other: a statement still to be prepared would be overtaken by those after it. After
        // the first time on a connection this asks the database nothing.
        let mut ready = Vec::with_capacity(self.all.len());
        for s in self.all {
            let prepared = match s.kind {
                Kind::Plain => None,
                Kind::Change(_) | Kind::Read => {
                    Some(db.prepared(&s.sql).await.map_err(|e| failed(&s.what, e))?)
                }
            };
            ready.push((s, prepared));
        }
        let last = match last {
            None => None,
            Some(ask) => {
                let prepared = db.prepared(ask.sql).await;
                Some((prepared.map_err(|e| failed(ask.what(), e))?, ask))
            }
        };
        // Each sends when it is first asked, and they are asked in this order.
        let batch = join_all(ready.iter().map(|(s, prepared)| async move {
            let with = s.with.iter().map(|p| &**p as &(dyn ToSql + Sync));
            let asked = async {
                match (&s.kind, prepared) {
                    (Kind::Read, Some(p)) => {
                        let with: Vec<_> = with.collect();
                        db.query(p, &with).await.map(Got::Rows)
                    }
                    (Kind::Change(_), Some(p)) => db.execute_raw(p, with).await.map(Got::Changed),
                    (Kind::Plain, _) | (_, None) => {
                        db.batch_execute(&s.sql).await.map(|()| Got::Changed(0))
                    }
                }
            };
            measured(&s.sql, asked).await
        }));
        let behind = async {
            let (prepared, ask) = last.as_ref()?;
            let asked = async {
                if ask.rows {
                    db.query(prepared, ask.with).await.map(Got::Rows)
                } else {
                    db.execute(prepared, ask.with).await.map(Got::Changed)
                }
            };
            let got = measured(ask.sql, asked).await;
            Some(got.map_err(|e| failed(ask.what(), e)))
        };
        // What is sent while an answer is still awaited on the same connection is waited for together with it.
        let alone = turn.is_none_or(|t| t.under_way.fetch_add(1, Ordering::AcqRel) == 0);
        if alone {
            crate::measure::trip();
        }
        let _back = turn.map(|t| Back(&t.under_way));
        let mut both = std::pin::pin!(join(batch, behind));
        // Polled once, all of it is on its way, in this order.
        let sent = std::future::poll_fn(|cx| std::task::Poll::Ready(both.as_mut().poll(cx))).await;
        drop(held);
        let (answers, behind) = match sent {
            std::task::Poll::Ready(all) => all,
            std::task::Poll::Pending => both.await,
        };
        let mut all = Vec::with_capacity(answers.len());
        for (answer, (s, _)) in answers.into_iter().zip(&ready) {
            let got = answer.map_err(|e| failed(&s.what, e))?;
            if let (Kind::Change(Some(want)), Got::Changed(n)) = (&s.kind, &got)
                && n != want
            {
                return Err(crate::Error::Wrong(format!(
                    "{}: {n} rows, not {want}",
                    s.what
                )));
            }
            all.push(got);
        }
        all.extend(behind.transpose()?);
        Ok(all)
    }
}

/// One statement with what it is given, borrowed.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub sql: &'a str,
    pub with: &'a [&'a (dyn ToSql + Sync)],
    /// Its rows are wanted, not how many it changed.
    pub rows: bool,
}

impl Ask<'_> {
    /// For whoever reads the error: what it begins with.
    fn what(&self) -> &str {
        let end = self
            .sql
            .char_indices()
            .nth(60)
            .map_or(self.sql.len(), |(i, _)| i);
        self.sql.get(..end).unwrap_or_default()
    }
}

fn failed(what: &str, source: Error) -> crate::Error {
    crate::Error::Database {
        doing: what.to_owned(),
        source,
    }
}

impl Tx {
    pub async fn begin(pool: &Pool, mode: Mode) -> Result<Self> {
        let begin = match mode {
            Mode::Write => "BEGIN",
            Mode::Look => "BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY",
        };
        Ok(Self {
            db: pool.get().await?,
            begins: Mutex::new(Some(begin)),
            over: AtomicBool::new(false),
            after: Mutex::default(),
            sending: Sending::default(),
        })
    }

    fn opening(&self) -> Option<&'static str> {
        self.begins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// The connection, inside the transaction: for the functions written from `.sql` files, and statements of one's own.
    pub async fn db(&self) -> Result<&Connection> {
        if let Some(begin) = self.opening() {
            self.db
                .batch_execute(begin)
                .await
                .map_err(|e| failed(begin, e))?;
        }
        Ok(&self.db)
    }

    pub async fn send(&self, batch: Batch) -> Result<Vec<Got>> {
        self.pass(batch, None).await
    }

    /// Sends a batch and one more statement behind it, in one trip; what that one gave comes last. Two calls must not run side by
    /// side before the first of the transaction has come back: the second would overtake its beginning.
    pub async fn ask(&self, before: Batch, ask: Ask<'_>) -> Result<Vec<Got>> {
        self.pass(before, Some(ask)).await
    }

    async fn pass(&self, mut batch: Batch, ask: Option<Ask<'_>>) -> Result<Vec<Got>> {
        if self.over.load(Ordering::Acquire) {
            return Err(crate::Error::Wrong("the transaction is over".to_owned()));
        }
        let begins = self.opening();
        if let Some(begin) = begins {
            let statement = Statement {
                what: begin.into(),
                sql: begin.into(),
                with: Vec::new(),
                kind: Kind::Plain,
            };
            batch.all.insert(0, statement);
        }
        self.after().append(&mut batch.after);
        let mut got = batch.run_with(&self.db, ask, Some(&self.sending)).await?;
        if begins.is_some() {
            got.remove(0);
        }
        Ok(got)
    }

    /// Sends the last of it, and commits: in one trip. What goes wrong in the batch undoes all. A change of a wrong number
    /// of rows is found only when it is done: what must not happen has to be an error of the database (see [`sure`]).
    pub async fn commit(self, batch: Batch) -> Result<Vec<Got>> {
        self.finish(batch).await
    }

    /// The same for a transaction others still hold: whatever they send it afterwards is an error.
    pub async fn finish(&self, mut batch: Batch) -> Result<Vec<Got>> {
        batch.say("COMMIT");
        let mut got = self.send(batch).await?;
        self.over.store(true, Ordering::Release);
        got.pop();
        let after = std::mem::take(&mut *self.after());
        let begun: Vec<_> = after.into_iter().filter_map(|does| does()).collect();
        join_all(begun).await;
        Ok(got)
    }

    /// Sends the last of it, has the database look at what it would look at when it is committed, and undoes all: what would have
    /// gone wrong goes wrong here. What was to be done once it is through is not done.
    pub async fn undo(&self, mut batch: Batch) -> Result<()> {
        batch.say("SET CONSTRAINTS ALL IMMEDIATE");
        batch.say("ROLLBACK");
        self.send(batch).await?;
        self.over.store(true, Ordering::Release);
        self.after().clear();
        Ok(())
    }

    fn after(&self) -> std::sync::MutexGuard<'_, Vec<After>> {
        self.after
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The types of what a statement is given, as the database has them; none for one the program does not know (a type of the
    /// database's own). Asked once on each connection.
    pub async fn types(&self, sql: &str) -> Result<Vec<Type>> {
        let prepared = self.db.prepared(sql).await;
        let prepared = prepared.map_err(|e| failed("types", e))?;
        Ok(prepared.params().to_vec())
    }

    /// Ends what only looked, without waiting to hear so.
    pub fn done(self) {
        self.end("COMMIT");
    }

    fn end(&self, word: &'static str) {
        if !self.over.swap(true, Ordering::AcqRel) && self.opening().is_none() {
            // Asked once it has been sent; what comes back is for nobody.
            let _ = self.db.batch_execute(word).now_or_never();
        }
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        self.end("ROLLBACK");
    }
}

/// A change that has to touch just one row, said so that the database fails when it does not: it can then go together with
/// the commit. `sql` is the change without RETURNING.
pub fn sure(sql: &str) -> String {
    format!("WITH changed AS ({sql} RETURNING 1) SELECT 1 / (count(*) = 1)::int FROM changed")
}
