use std::{
    borrow::Cow,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::{
    FutureExt,
    future::{BoxFuture, MaybeDone, join_all, maybe_done},
};
use tokio_postgres::{
    Error, Row,
    types::{ToSql, Type},
};

use crate::{
    Connection, Pool, Result,
    measure::{code, known, measured},
    pool::{Db, Ready},
};

/// What is given to a statement, owned: it is kept until its batch is sent.
pub type Param = Box<dyn ToSql + Sync + Send>;

/// How a transaction begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// For what changes something.
    Write,
    /// The same by one who sits in the seat of another, in a system for trying: the tables that stay when it is reset refuse it.
    Seated,
    /// For what finds a few rows by the order of an index in a table that is small now and huge a moment later: how a statement is done is kept
    /// from the time it was small, when reading all of it, or all that may fit, was the quickest. There is one way, so it is planned once.
    ByIndex,
    /// For what only reads: it sees one moment throughout.
    Look,
}

/// A transaction that goes to the database in as few trips as can be: it begins with
/// the first statements sent, and ends with the last. Dropped before it is committed it is rolled back.
pub struct Tx {
    db: Connection,
    mode: Mode,
    state: Mutex<State>,
    after: Mutex<Vec<After>>,
    /// Statements sent at the same time go in the order they were asked for, all of each call together.
    order: tokio::sync::Mutex<()>,
    /// How many of them are on their way.
    under_way: AtomicUsize,
}

/// How far a transaction is.
struct State {
    /// What it begins with, as long as that is not sent.
    begins: Option<Cow<'static, str>>,
    /// How long one statement of it may take, where that is less than usual: said with each beginning.
    within: String,
    /// It was said that it begins: it has to be ended.
    begun: bool,
    over: bool,
    /// Something of it was not done, or nobody knows: what the database does not know of, for it would not let such a transaction
    /// be committed.
    spoilt: Option<&'static str>,
}

/// Counts one as answered when it is.
struct Back<'a>(&'a AtomicUsize);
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

    pub fn is_followed_by_nothing(&self) -> bool {
        self.after.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.after.is_empty()
    }

    /// Nothing in it changes anything.
    pub fn only_reads(&self) -> bool {
        self.after.is_empty() && self.all.iter().all(|one| matches!(one.kind, Kind::Read))
    }

    /// How much is in it by now, for [`Batch::back_to`].
    pub fn mark(&self) -> (usize, usize) {
        (self.all.len(), self.after.len())
    }

    /// Takes out what was added since.
    pub fn back_to(&mut self, (all, after): (usize, usize)) {
        self.all.truncate(all);
        self.after.truncate(after);
    }

    /// Has those that only read say something else where `says` gives it, of what they say and how many parameters they have: with more
    /// parameters behind theirs.
    pub fn reads_instead(&mut self, says: impl Fn(&str, usize) -> Option<(String, Vec<Param>)>) {
        for one in &mut self.all {
            if matches!(one.kind, Kind::Read)
                && let Some((sql, more)) = says(&one.sql, one.with.len())
            {
                one.sql = sql.into();
                one.with.extend(more);
            }
        }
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

    /// Sends all of it outside any transaction, each statement by itself, and waits for all of it: the first that went wrong is the
    /// error. There is no commit that something could wait for ([`Batch::after`]).
    pub async fn alone(self, db: &Connection) -> Result<Vec<Got>> {
        if !self.after.is_empty() {
            return Err(crate::Error::Wrong(
                "what is to be done after the commit is sent in no transaction".to_owned(),
            ));
        }
        run(db, self.all, None, None).await
    }
}

/// How the statements sent in a transaction stand to it.
struct Within<'a> {
    tx: &'a Tx,
    /// The word that ends it goes behind them.
    ends: Option<&'static str>,
}

/// Sends statements on a connection, and waits for all of them: the first that went wrong is the error. `last` is one more behind
/// them, whose parameters are only borrowed; what it gave comes last.
///
/// Written once for all who send something: a boxed future, which is little beside a trip to the database.
fn run<'a>(
    db: &'a Db,
    all: Vec<Statement>,
    last: Option<Ask<'a>>,
    within: Option<Within<'a>>,
) -> BoxFuture<'a, Result<Vec<Got>>> {
    Box::pin(async move {
        // Held while they are prepared and sent, not while they are answered: whoever sends in the same transaction at the same
        // time comes before or after all of these.
        let turn = match &within {
            Some(within) => Some(within.tx.order.lock().await),
            None => None,
        };
        let begins = match &within {
            Some(within) => within.tx.may_go_on(&all)?,
            None => None,
        };
        let looks = within.as_ref().is_some_and(|w| w.tx.mode == Mode::Look);
        let asking = db.asking();
        // Prepared first, one after the other: a statement still to be prepared would be overtaken by those after it. After
        // the first time on a connection this asks the database nothing.
        let ready = async {
            let mut ready = Vec::with_capacity(all.len());
            for s in &all {
                let prepared = match s.kind {
                    Kind::Plain => None,
                    Kind::Change(_) | Kind::Read => {
                        let prepared = db.prepared(&s.sql).await;
                        Some(prepared.map_err(|e| failed(&s.what, &s.sql, e))?)
                    }
                };
                ready.push(prepared);
            }
            let last = match &last {
                None => None,
                Some(ask) => {
                    let prepared = db.prepared(ask.sql).await;
                    Some(prepared.map_err(|e| failed("", ask.sql, e))?)
                }
            };
            Ok((ready, last))
        };
        let (ready, last_ready) = match ready.await {
            Ok(ready) => ready,
            Err(error) => {
                asking.answered();
                return Err(error);
            }
        };
        // Each sends when it is first asked, and they are asked in this order.
        let mut sent: Vec<BoxFuture<'_, std::result::Result<Got, Error>>> = Vec::new();
        if let Some(begins) = &begins {
            sent.push(word(db, begins).boxed());
        }
        for (s, prepared) in all.iter().zip(&ready) {
            let Some(prepared) = prepared else {
                sent.push(word(db, &s.sql).boxed());
                continue;
            };
            let rows = matches!(s.kind, Kind::Read);
            let with = s.with.iter().map(|p| &**p as &(dyn ToSql + Sync)).collect();
            sent.push(asked(db, &s.sql, prepared, with, rows).boxed());
        }
        if let (Some(ask), Some(prepared)) = (&last, &last_ready) {
            sent.push(asked(db, ask.sql, prepared, ask.with.to_vec(), ask.rows).boxed());
        }
        // Counted before they go: what is sent while an answer is still awaited on the same connection is waited for together
        // with it.
        let under_way = within.as_ref().map(|within| &within.tx.under_way);
        if under_way.is_none_or(|n| n.fetch_add(1, Ordering::AcqRel) == 0) {
            db.trip();
        }
        let _back = under_way.map(Back);
        let mut sent: Vec<_> = sent.into_iter().map(maybe_done).collect();
        // Asked once, each is on its way; one that is over at once was never sent, for what it was given cannot be written.
        let unsent = std::future::poll_fn(|cx| {
            let mut unsent = false;
            for one in &mut sent {
                let _ = one.poll_unpin(cx);
                unsent |= matches!(one, MaybeDone::Done(Err(_)));
            }
            std::task::Poll::Ready(unsent)
        });
        let unsent = unsent.await;
        let mut spoils = None;
        if let Some(Within { tx, ends }) = &within {
            let mut state = tx.state();
            if begins.is_some() {
                state.begins = None;
                state.begun = true;
            }
            if let Some(ends) = ends {
                // What of the others was sent is done by now: only all of it is committed.
                let ends = if unsent { "ROLLBACK" } else { *ends };
                state.over = true;
                let mut end = maybe_done(word(db, ends).boxed());
                let _ = std::future::poll_fn(|cx| {
                    let _ = end.poll_unpin(cx);
                    std::task::Poll::Ready(())
                })
                .now_or_never();
                sent.push(end);
            } else if tx.mode == Mode::Look {
                // It changes nothing: what of it was not answered is missed by nobody.
            } else if unsent {
                state.spoilt = Some("a statement before it was not sent");
            } else {
                spoils = Some(Spoils(tx));
            }
        }
        drop(turn);
        join_all(sent.iter_mut()).await;
        asking.answered();
        if let Some(spoils) = spoils {
            spoils.not();
        }
        let mut answers = sent
            .into_iter()
            .map(|one| match one {
                MaybeDone::Done(answer) => Some(answer),
                MaybeDone::Future(_) | MaybeDone::Gone => None,
            })
            .map(|answer| answer.unwrap_or(Ok(Got::Changed(0))));
        if let Some(begins) = &begins
            && let Some(answer) = answers.next()
        {
            answer.map_err(|e| failed("", begins, e))?;
        }
        let mut got = Vec::with_capacity(all.len() + 1);
        for (s, answer) in all.iter().zip(answers.by_ref()) {
            let one = answer.map_err(|e| {
                db.went_wrong(&s.sql, &e);
                failed_in(looks, &s.what, &s.sql, e)
            })?;
            if let (Kind::Change(Some(want)), Got::Changed(n)) = (&s.kind, &one)
                && n != want
            {
                let said = format!("{}: {n} rows, not {want}", s.what);
                return Err(crate::Error::Wrong(said));
            }
            got.push(one);
        }
        if let (Some(ask), Some(answer)) = (&last, last.and_then(|_| answers.next())) {
            got.push(answer.map_err(|e| {
                db.went_wrong(ask.sql, &e);
                failed_in(looks, "", ask.sql, e)
            })?);
        }
        for end in answers {
            end.map_err(|e| failed("the end of the transaction", "", e))?;
        }
        Ok(got)
    })
}

/// A word of the transaction itself.
async fn word(db: &Db, sql: &str) -> std::result::Result<Got, Error> {
    let said = measured(db.whose, sql, code, db.batch_execute(sql));
    said.await.map(|()| Got::Changed(0))
}

async fn asked(
    db: &Db,
    sql: &str,
    prepared: &Ready,
    with: Vec<&(dyn ToSql + Sync)>,
    rows: bool,
) -> std::result::Result<Got, Error> {
    let asked = async {
        if rows {
            db.query(&prepared.statement, &with).await.map(Got::Rows)
        } else {
            db.execute(&prepared.statement, &with)
                .await
                .map(Got::Changed)
        }
    };
    known(db.whose, sql, Some(prepared.named), code, asked).await
}

/// Statements of a transaction that are sent: where nobody waits for their answers, nobody knows what came of them, and it is not
/// committed.
struct Spoils<'a>(&'a Tx);
impl Spoils<'_> {
    fn not(self) {
        std::mem::forget(self);
    }
}
impl Drop for Spoils<'_> {
    fn drop(&mut self) {
        self.0.state().spoilt = Some("whoever asked a statement before it did not wait for it");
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

/// With the statement as it was sent, and nothing of what was given to it.
fn failed(what: &str, sql: &str, source: Error) -> crate::Error {
    let doing = [what, sql].map(str::trim).into_iter();
    let doing: Vec<_> = doing.filter(|said| !said.is_empty()).collect();
    crate::Error::Database {
        doing: doing.join(": "),
        source,
    }
}

/// The same in a transaction: in one that only looks, that nothing may be written is a mistake of the code. Everywhere else it means
/// that this database follows another now.
fn failed_in(looks: bool, what: &str, sql: &str, source: Error) -> crate::Error {
    let read_only = &tokio_postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION;
    if looks && source.code() == Some(read_only) {
        let said = "something is written where only is looked";
        return crate::Error::Wrong(format!("{what}: {said}: {sql}"));
    }
    failed(what, sql, source)
}

impl Tx {
    pub async fn begin(pool: &Pool, mode: Mode) -> Result<Self> {
        Ok(Self::on(pool.get().await?, mode))
    }

    /// The same on a connection that was asked something before.
    pub fn on(db: Connection, mode: Mode) -> Self {
        let begins = match mode {
            Mode::Write => "BEGIN",
            Mode::Seated => "BEGIN; SET LOCAL roka.seated = 'yes'",
            Mode::ByIndex => {
                "BEGIN; SET LOCAL enable_seqscan = off; SET LOCAL enable_bitmapscan = off; SET LOCAL plan_cache_mode = force_generic_plan"
            }
            Mode::Look => "BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY",
        };
        Self {
            db,
            mode,
            state: Mutex::new(State {
                begins: Some(begins.into()),
                within: String::new(),
                begun: false,
                over: false,
                spoilt: None,
            }),
            after: Mutex::default(),
            order: tokio::sync::Mutex::default(),
            under_way: AtomicUsize::new(0),
        }
    }

    /// Nobody waits for it any longer than this: the database ends a statement that is not done by then. Said before its first.
    #[doc(hidden)]
    #[must_use]
    pub fn no_longer_than(mut self, left: Duration) -> Self {
        let left = left.min(crate::open::STATEMENT).as_millis().max(1);
        let state = self.state.get_mut();
        let state = state.unwrap_or_else(PoisonError::into_inner);
        state.within = format!("; SET LOCAL statement_timeout = {left}");
        if let Some(begins) = &mut state.begins {
            *begins = format!("{begins}{}", state.within).into();
        }
        self
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether anything more may be sent, and what it begins with where nothing was yet.
    fn may_go_on(&self, all: &[Statement]) -> Result<Option<Cow<'static, str>>> {
        let mut state = self.state();
        if state.over {
            return Err(crate::Error::Wrong("the transaction is over".to_owned()));
        }
        // What went wrong since the savepoint goes with what was done since.
        let back = all.first().is_some_and(|first| {
            matches!(first.kind, Kind::Plain) && first.sql.starts_with("ROLLBACK TO ")
        });
        if back {
            state.spoilt = None;
        }
        match state.spoilt {
            Some(why) => Err(crate::Error::Wrong(format!(
                "the transaction does nothing more: {why}"
            ))),
            None => Ok(state.begins.clone()),
        }
    }

    /// What only looks sees the database as it is by the next statement, which begins it anew.
    #[doc(hidden)]
    pub fn look_anew(&self) {
        let mut state = self.state();
        if state.begun {
            let begins = "COMMIT; BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY";
            state.begins = Some(format!("{begins}{}", state.within).into());
        }
    }

    pub async fn send(&self, batch: Batch) -> Result<Vec<Got>> {
        self.pass(batch, None, None).await
    }

    /// Sends a batch and one more statement behind it, in one trip; what that one gave comes last.
    pub async fn ask(&self, before: Batch, ask: Ask<'_>) -> Result<Vec<Got>> {
        self.pass(before, Some(ask), None).await
    }

    fn pass<'a>(
        &'a self,
        mut batch: Batch,
        ask: Option<Ask<'a>>,
        ends: Option<&'static str>,
    ) -> BoxFuture<'a, Result<Vec<Got>>> {
        self.after().append(&mut batch.after);
        run(&self.db, batch.all, ask, Some(Within { tx: self, ends }))
    }

    /// Sends the last of it, and commits: in one trip. What goes wrong in the batch undoes all, also what could not be sent. A
    /// change of a wrong number of rows is found only when it is done: what must not happen has to be an error of the database (see
    /// [`sure`]). Whatever is sent afterwards by others who hold it is an error.
    pub async fn commit(&self, batch: Batch) -> Result<Vec<Got>> {
        let got = self.pass(batch, None, Some("COMMIT")).await?;
        let after = std::mem::take(&mut *self.after());
        let begun: Vec<_> = after.into_iter().filter_map(|does| does()).collect();
        join_all(begun).await;
        Ok(got)
    }

    /// Sends the last of it, has the database look at what it would look at when it is committed, and undoes all: what would have
    /// gone wrong goes wrong here. What was to be done once it is through is not done.
    #[doc(hidden)]
    pub async fn undo(&self, mut batch: Batch) -> Result<()> {
        batch.say("SET CONSTRAINTS ALL IMMEDIATE");
        self.pass(batch, None, Some("ROLLBACK")).await?;
        self.after().clear();
        Ok(())
    }

    fn after(&self) -> MutexGuard<'_, Vec<After>> {
        self.after.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The types of what a statement is given, as the database has them; none for one the program does not know (a type of the
    /// database's own). Asked once on each connection.
    pub async fn types(&self, sql: &str) -> Result<Vec<Type>> {
        let asking = self.db.asking();
        let prepared = self.db.prepared(sql).await;
        asking.answered();
        let prepared = prepared.map_err(|e| failed("types", "", e))?;
        Ok(prepared.statement.params().to_vec())
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        let state = self.state();
        if state.begun && !state.over {
            // Asked once it has been sent; what comes back is for nobody.
            let _ = self.db.batch_execute("ROLLBACK").now_or_never();
        }
    }
}

/// A change that has to touch just one row, said so that the database fails when it does not: it can then go together with
/// the commit. `sql` is the change without RETURNING.
pub fn sure(sql: &str) -> String {
    format!("WITH changed AS ({sql} RETURNING 1) SELECT 1 / (count(*) = 1)::int FROM changed")
}
