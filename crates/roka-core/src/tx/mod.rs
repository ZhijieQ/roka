//! What is asked of the database for a caller, and what is changed in it: a transaction with all that goes with it.

mod guard;
mod numbers;
mod parts;
mod personal;
mod places;
mod read;
mod touched;
mod unchecked;
mod write;

use std::{
    collections::{BTreeSet, HashMap},
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use anyhow::anyhow;
use jiff::Timestamp;
use roka_database::{Ask, Batch, Got};
use serde_json::{Map, Value as Json};
use tokio_postgres::{
    Row,
    types::{FromSql, ToSql},
};
use uuid::Uuid;

use tokio_postgres::error::SqlState;

use crate::{
    Access, Account, Action, Caller, Context, Error, Id, Once, Params, Permission, PlaceAt, Reach,
    Record, Refusal, Result, Rule, Topic, error::Earlier, once::Kept, rule::Asked, run::Answered,
};

/// What a statement is given, in the order of its `$1`, `$2`.
pub(crate) type Asking<'a> = &'a [&'a (dyn ToSql + Sync)];

pub use unchecked::Unchecked;
pub use write::Key;

use numbers::Numbered;
use touched::{AllTouched, Touched};

/// Looks into the database for somebody: it sees one moment throughout, and what it opens or lists by a [`Resource`] is only
/// what he may see.
#[derive(Clone)]
pub struct Reader(Arc<Inner>);

/// A [`Reader`] that also changes things. All it did stands together or not at all: it is committed when the handler gives back
/// `Ok`, and undone when it gives back an error. It can be handed on by `clone()`.
#[derive(Clone)]
pub struct Tx {
    reader: Reader,
    changes: Arc<Mutex<Changes>>,
}

impl Deref for Tx {
    type Target = Reader;
    fn deref(&self) -> &Reader {
        &self.reader
    }
}

pub(crate) struct Inner {
    cx: Context,
    caller: Caller,
    action: Action,
    now: Timestamp,
    /// It sees the database as it was at this moment or later; none on a copy, which is behind by nobody knows how much.
    from: Option<Instant>,
    db: roka_database::Tx,
    /// Sent together with the first statement; until that has come back no other is sent.
    opening: tokio::sync::Mutex<Option<Opening>>,
    /// What was answered to this request before.
    answered: Mutex<Option<Kept>>,
    /// A statement went wrong: the database does nothing more in this transaction.
    broken: AtomicBool,
    /// What went wrong first.
    first: Mutex<Option<Earlier>>,
    /// It was asked whether the permission of the route goes as far as what this is about.
    weighed: AtomicBool,
    watched: Mutex<BTreeSet<Topic>>,
    /// Of a transaction that changes something: what is done with what was read in it, once it is committed. None: it only looks.
    after: Option<Mutex<Vec<Box<dyn FnOnce() + Send + Sync>>>>,
    /// The records this transaction locked or made, by table: their parts are its to read ([`Reader::parts_of`]).
    held: Mutex<std::collections::HashSet<(&'static str, Uuid)>>,
}

struct Opening {
    once: Option<Once>,
}

/// What goes with the commit.
#[derive(Default)]
pub(crate) struct Changes {
    last: Batch,
    /// Records as they were when they were locked.
    before: HashMap<(&'static str, Uuid), Json>,
    /// Records this transaction made: nobody else sees them before the commit, so they are its to change, and only their ids
    /// are kept (a transaction may make many).
    created: std::collections::HashSet<(&'static str, Uuid)>,
    /// Why a record was locked past what the caller sees ([`Unchecked::lock`]): said in the audit of what becomes of it.
    unchecked: HashMap<(&'static str, Uuid), &'static str>,
    /// Their fields the caller does not see whole.
    not_his: HashMap<(&'static str, Uuid), Vec<&'static str>>,
    touched: AllTouched,
    /// A statement of one's own changed rows.
    changed: bool,
    topics: BTreeSet<Topic>,
    notes: Map<String, Json>,
    /// Records `If-Match` was compared with: once each, when first locked; what this transaction saved since is no change of
    /// somebody else's.
    matched: std::collections::HashSet<Uuid>,
    /// A mistake of the code found where nothing could be answered at once ([`Tx::note`] of a name of Roka's, a statement of
    /// [`Tx::with_commit`] over the table of a [`Resource`]).
    mistake: Option<String>,
    /// Gapless numbers to be taken with the commit ([`Tx::gapless_number`]), of records still there then.
    numbered: Vec<Numbered>,
}

/// What the names of Roka's own in the detail of the audit begin with.
pub(crate) const RESERVED: &str = "roka.";

/// A transaction on the copy that sees all that was committed on the database when it was asked for: none where the copy does not
/// have that within `most`. A copy that was cut off has played all it was sent, so the database is asked how far it is itself.
async fn on_copy(
    cx: &Context,
    copy: &roka_database::Pool,
    most: std::time::Duration,
) -> Result<Option<roka_database::Tx>> {
    let look = roka_database::Mode::Look;
    let first = roka_database::Tx::begin(&cx.write, look).await?;
    let now = "SELECT pg_current_wal_flush_lsn()::text";
    let rows = roka_database::rows(first.db().await?, now, &[]).await?;
    let at: String = rows
        .first()
        .ok_or_else(|| anyhow!("no answer"))?
        .try_get(0)?;
    drop(first);
    let begun = Instant::now();
    loop {
        // What a transaction sees is fixed with its first statement: each look is one of its own.
        let db = roka_database::Tx::begin(copy, look).await?;
        let has = "SELECT NOT pg_is_in_recovery() OR coalesce(pg_last_wal_replay_lsn() >= $1::text::pg_lsn, false)";
        let rows = roka_database::rows(db.db().await?, has, &[&at]).await?;
        if rows
            .first()
            .ok_or_else(|| anyhow!("no answer"))?
            .try_get(0)?
        {
            return Ok(Some(db));
        }
        drop(db);
        if begun.elapsed() >= most {
            return Ok(None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Reader {
    /// Begins to look for somebody. It ends when it is dropped.
    pub async fn begin(cx: &Context, caller: Caller, action: Action) -> Result<Self> {
        let db = roka_database::Tx::begin(&cx.write, roka_database::Mode::Look).await?;
        let from = Some(Instant::now());
        Ok(Self::new(cx, caller, action, db, from, None, false))
    }

    /// Begins to look for a report or an export: on the copy that follows the database, where there is one that answers and soon has
    /// all that was committed by now; else on the database itself, and that is in the log. What is read is never older than the
    /// question.
    pub async fn for_reports(cx: &Context, caller: Caller, action: Action) -> Result<Self> {
        if let Some((copy, most)) = &cx.reports {
            match on_copy(cx, copy, *most).await {
                Ok(Some(db)) => {
                    return Ok(Self::new(cx, caller, action, db, None, None, false));
                }
                Ok(None) => tracing::warn!(
                    action = %action.name,
                    "the copy of the database is behind: this report reads the database itself"
                ),
                Err(e) => tracing::warn!(
                    error = %e,
                    action = %action.name,
                    "the copy of the database does not answer: this report reads the database itself"
                ),
            }
        }
        Self::begin(cx, caller, action).await
    }

    fn new(
        cx: &Context,
        caller: Caller,
        action: Action,
        db: roka_database::Tx,
        from: Option<Instant>,
        once: Option<Once>,
        writes: bool,
    ) -> Self {
        Self(Arc::new(Inner {
            after: writes.then(Mutex::default),
            cx: cx.clone(),
            caller,
            action,
            now: cx.now(),
            from,
            db,
            opening: tokio::sync::Mutex::new(Some(Opening { once })),
            answered: Mutex::default(),
            broken: AtomicBool::new(false),
            first: Mutex::default(),
            weighed: AtomicBool::new(false),
            watched: Mutex::default(),
            held: Mutex::default(),
        }))
    }

    pub fn context(&self) -> &Context {
        &self.0.cx
    }
    /// Who this is for.
    pub fn caller(&self) -> &Caller {
        &self.0.caller
    }
    /// His account; nobody who is signed in has none.
    pub fn account(&self) -> Result<Id<Account>> {
        self.0.caller.account()
    }
    /// What is being done: `orders.refund`.
    pub fn action(&self) -> &str {
        &self.0.action.name
    }
    /// The moment this began: the same for all that it does.
    pub fn now(&self) -> Timestamp {
        self.0.now
    }
    /// Since when, by the clock of the machine, the database is as this sees it, or later: what it reads may be kept for others
    /// only where nothing was changed since. None on a copy for reports, which may be behind, and in a transaction, which sees what
    /// it changed itself and may yet undo.
    pub fn sees_from(&self) -> Option<Instant> {
        self.0.from.filter(|_| self.0.after.is_none())
    }
    /// The same in a transaction too: what is read there may be kept only [`Reader::once_true`].
    pub(crate) fn began(&self) -> Option<Instant> {
        self.0.from
    }
    /// Does something with what was read once it is sure to be so: at once by who only looks, with the commit in a transaction,
    /// and not at all if that is undone.
    pub(crate) fn once_true(&self, does: impl FnOnce() + Send + Sync + 'static) {
        match &self.0.after {
            Some(after) => locked(after).push(Box::new(does)),
            None => does(),
        }
    }
    /// Something the system was given at the start, by its type.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.0.cx.shared()
    }

    /// The first that went wrong is what is told, whichever statement after it is asked.
    fn failed(&self, error: roka_database::Error) -> Error {
        self.0.broken.store(true, Ordering::Release);
        let mut first = locked(&self.0.first);
        if error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION)
            && let Some(earlier) = &*first
        {
            let earlier = Earlier {
                state: earlier.state.clone(),
                said: earlier.said.clone(),
            };
            return anyhow::Error::new(earlier).into();
        }
        if first.is_none() {
            *first = Some(Earlier {
                state: error.code().cloned(),
                said: error.to_string(),
            });
        }
        error.into()
    }

    /// Sends several statements in one trip; with them, if they are the first, what begins the transaction.
    pub(crate) async fn send_batch(&self, batch: Batch) -> Result<Vec<Got>> {
        let mut opening = self.0.opening.lock().await;
        if matches!(&*opening, Some(Opening { once: Some(_) })) {
            // What has to be known before anything is done goes first, by itself.
            drop(opening);
            self.send(None).await?;
            return Box::pin(self.send_batch(batch)).await;
        }
        // The transaction begins with these: the database is told so before them in the same trip.
        let _beginning = opening.take();
        self.0
            .db
            .send(batch)
            .await
            .map_err(|error| self.failed(error))
    }

    /// Sends one statement; with it, if it is the first, what begins the transaction.
    async fn send(&self, ask: Option<Ask<'_>>) -> Result<Option<Got>> {
        let mut opening = self.0.opening.lock().await;
        let result = match opening.take() {
            None => {
                drop(opening);
                let Some(ask) = ask else { return Ok(None) };
                self.0.db.ask(Batch::default(), ask).await
            }
            Some(Opening { once }) => {
                let mut before = Batch::default();
                if let Some(once) = &once {
                    once.lock(&mut before);
                    // What is done from here can be undone alone, so that a refusal is kept under the same lock.
                    before.say("SAVEPOINT work");
                }
                let result = match ask {
                    Some(ask) => self.0.db.ask(before, ask).await,
                    None => self.0.db.send(before).await,
                };
                match (once, result) {
                    (Some(once), Ok(mut got)) => {
                        let last = (got.len() > 3).then(|| got.pop()).flatten();
                        if let Some(kept) = once.before(got.remove(1))? {
                            *locked(&self.0.answered) = Some(kept);
                            return Err(anyhow!(Answered).into());
                        }
                        Ok(last.into_iter().collect())
                    }
                    (_, result) => result,
                }
            }
        };
        match result {
            Ok(mut got) => Ok(got.pop()),
            Err(error) => Err(self.failed(error)),
        }
    }

    pub(crate) async fn rows_of(&self, sql: &str, with: Asking<'_>) -> Result<Vec<Row>> {
        self.rows(sql, with).await
    }

    async fn rows(&self, sql: &str, with: Asking<'_>) -> Result<Vec<Row>> {
        let ask = Ask {
            sql,
            with,
            rows: true,
        };
        Ok(self
            .send(Some(ask))
            .await?
            .map(Got::rows)
            .unwrap_or_default())
    }

    /// All rows of a query. The columns are found by the names of the fields.
    ///
    /// A statement of one's own may not be over the table of a [`Resource`]: that goes by `find`, `lock`, a listing,
    /// `all_visible`, `save`, which keep to what he may see and write the audit. Where it has to, `unchecked("why")`.
    pub async fn all<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        self.over_none(sql, None)?;
        self.all_of(sql, with).await
    }
    /// The first row of a query, if there is one.
    pub async fn maybe<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Option<T>> {
        self.over_none(sql, None)?;
        self.maybe_of(sql, with).await
    }
    /// The first row of a query; 404 where there is none.
    pub async fn one<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<T> {
        self.maybe(sql, with)
            .await?
            .ok_or_else(|| Refusal::not_found().into())
    }
    /// The one value of a query; 404 where there is no row.
    pub async fn scalar<V: for<'a> FromSql<'a>>(&self, sql: &str, with: Asking<'_>) -> Result<V> {
        self.over_none(sql, None)?;
        self.scalar_of(sql, with).await
    }

    /// Statements of one's own over the table of a [`Resource`], past what he may see and without the audit: `why` says what
    /// makes that right (`"the system forgets a closed account"`).
    pub fn unchecked(&self, why: &'static str) -> Unchecked<'_, Self> {
        Unchecked { db: self, why }
    }

    pub(crate) async fn all_of<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        let rows = self.rows(sql, with).await?;
        Ok(rows.iter().map(T::read).collect::<Result<_, _>>()?)
    }
    pub(crate) async fn maybe_of<T: Record>(
        &self,
        sql: &str,
        with: Asking<'_>,
    ) -> Result<Option<T>> {
        let rows = self.rows(sql, with).await?;
        Ok(rows.first().map(T::read).transpose()?)
    }
    pub(crate) async fn scalar_of<V: for<'a> FromSql<'a>>(
        &self,
        sql: &str,
        with: Asking<'_>,
    ) -> Result<V> {
        let rows = self.rows(sql, with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        Ok(row.try_get(0)?)
    }

    /// What a rule says for whoever this is for, in SQL.
    pub(crate) fn rule<T>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> String {
        let says = rule.sql(&mut Asked {
            caller: &self.0.caller,
            now: self.0.now,
            params,
            prefix,
        });
        // Over what the route's permission is held is said by a rule that holds it: one about something else says nothing of it,
        // whether the route reads or writes.
        if let Access::Needs(needed) = self.0.action.access
            && rule.permissions().contains(&needed)
        {
            self.0.weighed.store(true, Ordering::Release);
        }
        says
    }

    /// How far a permission goes for him.
    pub fn reach(&self, permission: Permission) -> Reach {
        if self.0.caller.is_system() {
            return Reach {
                everything: true,
                ..Reach::default()
            };
        }
        self.0.caller.held.reach(permission.name)
    }

    fn weigh(&self, permission: Permission) -> Reach {
        if self.0.action.access == Access::Needs(permission) {
            self.0.weighed.store(true, Ordering::Release);
        }
        self.reach(permission)
    }

    /// Refuses who does not hold the permission in this place.
    pub fn require(&self, permission: Permission, at: PlaceAt) -> Result<()> {
        if !permission.held_in(at.place.name) {
            return Err(anyhow::anyhow!(
                "{} is asked in a {}, where it cannot be held: Permission::in_places",
                permission.name,
                at.place.name
            )
            .into());
        }
        let reach = self.weigh(permission);
        if reach.covers(at) {
            Ok(())
        } else {
            Err(missing(permission, &reach).into())
        }
    }
    /// Refuses who has not shown lately that it is he: for an operation that wants it only for some of what it is given. One that
    /// always does says so where its route stands: `.confirmed()`.
    pub fn confirmed(&self) -> Result<()> {
        self.caller().confirmed_lately(self.now())
    }

    /// Refuses who does not hold the permission over everything: for what is in no place.
    pub fn require_everywhere(&self, permission: Permission) -> Result<()> {
        let reach = self.weigh(permission);
        if reach.everything {
            Ok(())
        } else {
            Err(missing(permission, &reach).into())
        }
    }

    /// Refuses who does not hold the permission over anything: for what hangs on no data, such as which roles there are.
    pub fn require_anywhere(&self, permission: Permission) -> Result<()> {
        let reach = self.weigh(permission);
        if reach.is_none() && !self.0.caller.held.has(permission.name) {
            return Err(missing(permission, &reach).into());
        }
        Ok(())
    }

    /// Says what the answer hangs on: where it is sent live, it is sent again when that changes. What is opened or listed by a
    /// [`Resource`] is watched without this.
    pub fn watch(&self, topic: impl Into<Topic>) {
        locked(&self.0.watched).insert(topic.into());
    }
    pub fn watched(&self) -> BTreeSet<Topic> {
        locked(&self.0.watched).clone()
    }

    /// A route that needs a permission has to say over what it is needed. One that forgets it lets in nobody but who holds it over
    /// everything: else a role in one place would do in all.
    pub fn check_weighed(&self) -> Result<()> {
        let Access::Needs(permission) = self.0.action.access else {
            return Ok(());
        };
        if self.0.weighed.load(Ordering::Acquire) || self.reach(permission).everything {
            return Ok(());
        }
        tracing::error!(
            action = %self.0.action.name,
            permission = permission.name,
            "never asked over what the permission is held: refused; use require, or a rule with may"
        );
        Err(Refusal::not_allowed("out_of_scope", permission.name).into())
    }
}

fn missing(permission: Permission, reach: &Reach) -> Refusal {
    let reason = if reach.is_none() {
        "no_permission"
    } else {
        "out_of_scope"
    };
    Refusal::not_allowed(reason, permission.name)
}

impl Tx {
    pub(crate) async fn begin(
        cx: &Context,
        caller: Caller,
        action: Action,
        once: Option<Once>,
    ) -> Result<Self> {
        let db = roka_database::Tx::begin(&cx.write, roka_database::Mode::Write).await?;
        Ok(Self {
            reader: Reader::new(cx, caller, action, db, Some(Instant::now()), once, true),
            changes: Arc::default(),
        })
    }

    fn changes(&self) -> MutexGuard<'_, Changes> {
        locked(&self.changes)
    }

    /// A new id, in the order of the moments they are made at.
    pub fn new_id<T>(&self) -> Id<T> {
        Id::new(roka_values::made(self.now()))
    }

    /// Sends one statement and gives how many rows it changed.
    pub async fn execute(&self, sql: &str, with: Asking<'_>) -> Result<u64> {
        self.over_none(sql, None)?;
        self.execute_of(sql, with).await
    }

    /// Waits until no other transaction is at the same thing, and keeps all others from it until this one is through. For what no
    /// row stands for: what one counts before one adds to it (`"loans of <account>"`: at most three), or what is made once. What
    /// is read after it sees all the others did.
    pub async fn one_at_a_time(&self, at: &str) -> Result<()> {
        let ask = Ask {
            sql: "SELECT pg_advisory_xact_lock(hashtextextended('at ' || $1, 0))",
            with: &[&at],
            rows: true,
        };
        self.send(Some(ask)).await?;
        Ok(())
    }

    /// Statements of one's own over the table of a [`Resource`], past what he may see and without the audit: `why` says what
    /// makes that right (`"the system forgets a closed account"`).
    pub fn unchecked(&self, why: &'static str) -> Unchecked<'_, Self> {
        Unchecked { db: self, why }
    }

    pub(crate) async fn execute_of(&self, sql: &str, with: Asking<'_>) -> Result<u64> {
        let ask = Ask {
            sql,
            with,
            rows: false,
        };
        Ok(match self.send(Some(ask)).await? {
            Some(Got::Changed(n)) => {
                self.changes().changed |= n > 0;
                n
            }
            Some(Got::Rows(_)) | None => 0,
        })
    }

    /// Tells whoever watches it that something has changed, once this is committed.
    pub fn changed(&self, topic: impl Into<Topic>) {
        self.changes().topics.insert(topic.into());
    }

    /// Places were put within others, or moved out: every instance reads them anew, this one at once.
    pub fn places_moved(&self) {
        self.changed(Topic::new(crate::PLACES_CHANGED));
        let places = self.context().places.clone();
        self.after_commit(move || places.changed());
    }

    /// Says in the audit what this was done to, where that is no [`Resource`].
    pub fn about(&self, kind: &'static str, id: impl Into<Uuid>) {
        self.changes().touched.push(Touched {
            kind,
            id: id.into(),
            changes: None,
            personal: None,
            op: None,
            unchecked: None,
        });
    }

    /// Writes something down beside what this did, in the audit.
    /// Names under `roka.` are Roka's own in the detail (`roka.unchecked`): one of them noted by the code is a mistake, and
    /// nothing done is kept.
    pub fn note(&self, name: &str, value: impl Into<Json>) {
        let mut changes = self.changes();
        if name.starts_with(RESERVED) {
            changes.mistake.get_or_insert_with(|| {
                format!("a note named {name}: the names under {RESERVED} are Roka's own")
            });
            return;
        }
        changes.notes.insert(name.to_owned(), value.into());
    }

    /// A mistake of the code that was told to nothing at once: the transaction is not committed.
    pub(crate) fn mistake(&self) -> Option<String> {
        self.changes().mistake.clone()
    }

    /// Adds statements that are sent with the commit: no trip of their own, and no answer. None of them is over the table of a
    /// [`Resource`], as none of [`Tx::execute`] is: one that is, is a mistake of the code, and nothing done is kept. Where it has
    /// to be, `unchecked("why").with_commit(…)`.
    pub fn with_commit(&self, add: impl FnOnce(&mut Batch)) {
        let mut more = Batch::default();
        add(&mut more);
        let over = more
            .statements()
            .find_map(|sql| self.over_none(sql, None).err());
        let mut changes = self.changes();
        match over {
            Some(over) => {
                changes.mistake.get_or_insert_with(|| over.to_string());
            }
            None => changes.last.append(more),
        }
    }

    /// Does something in this program once this is committed. It has to be over at once, and can be lost.
    pub fn after_commit(&self, does: impl FnOnce() + Send + Sync + 'static) {
        self.changes().last.after(does);
    }

    /// Something to be done in the background goes in with this: whoever does it hears so once it is committed.
    pub fn wakes(&self) {
        let cx = self.context().clone();
        self.after_commit(move || cx.wake());
    }

    /// The same for something that takes a moment and that whoever did this must find done: he hears that it is committed only
    /// then.
    pub fn after_commit_waiting<Fut>(&self, does: impl FnOnce() -> Fut + Send + Sync + 'static)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.changes().last.after_waiting(does);
    }

    /// Makes sure that it has begun, and that the same request was not answered before.
    pub(crate) async fn open(&self) -> Result<()> {
        self.send(None).await.map(drop)
    }
    pub(crate) fn answered(&self) -> Option<Kept> {
        locked(&self.reader.0.answered).take()
    }
    pub(crate) fn is_broken(&self) -> bool {
        self.reader.0.broken.load(Ordering::Acquire)
    }
    /// Whether `If-Match` was compared with a record it named.
    pub(crate) fn if_matched(&self) -> bool {
        !self.changes().matched.is_empty()
    }
    /// All it changes and leaves to the commit, and whether that is anything at all.
    pub(crate) fn take_changes(
        &self,
    ) -> (
        Batch,
        Vec<Touched>,
        BTreeSet<Topic>,
        Map<String, Json>,
        bool,
    ) {
        let mut all = std::mem::take(&mut *self.changes());
        let any = all.changed
            || !all.touched.is_empty()
            || !all.notes.is_empty()
            || !all.numbered.is_empty()
            || !all.last.is_empty();
        for n in std::mem::take(&mut all.numbered) {
            n.into_batch(&mut all.last);
        }
        for does in self
            .reader
            .0
            .after
            .iter()
            .flat_map(|after| std::mem::take(&mut *locked(after)))
        {
            all.last.after(does);
        }
        (all.last, all.touched.into_vec(), all.topics, all.notes, any)
    }
    pub(crate) async fn finish(&self, last: Batch) -> Result<()> {
        self.reader.0.db.finish(last).await?;
        Ok(())
    }

    /// Does the last of it like [`Self::finish`], and then undoes everything.
    pub(crate) async fn undo(&self, last: Batch) -> Result<()> {
        self.reader.0.db.undo(last).await?;
        Ok(())
    }
}

impl AsRef<Reader> for Reader {
    fn as_ref(&self) -> &Reader {
        self
    }
}
impl AsRef<Reader> for Tx {
    fn as_ref(&self) -> &Reader {
        &self.reader
    }
}
