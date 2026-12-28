//! What is asked of the database for a caller, and what is changed in it: a transaction with all that goes with it.

mod apart;
mod belongs;
mod bin;
mod due;
mod grants;
mod guard;
mod numbers;
mod order;
mod parts;
mod personal;
mod places;
mod read;
pub(crate) mod steps;
mod strict;
mod together;
mod touched;
mod unchecked;
mod watching;
mod write;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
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
    Access, Account, Action, ByRight, Caller, Context, Error, Held, Id, Once, Opened, Params,
    Permission, PlaceAt, Reach, Record, Refusal, Resource, Result, Rule, StandsFor, Topic,
    error::Earlier,
    once::Kept,
    owing::{First, Owing},
    rule::{Here, NO, Somebody, YES},
    run::{Answered, Weighed},
};

/// What a statement is given, in the order of its `$1`, `$2`.
pub(crate) type Asking<'a> = &'a [&'a (dyn ToSql + Sync)];

pub(crate) use bin::{Asks as DeletedAsks, Judged, judged};
pub use bin::{BIN_CHANGED, Deleted, MANAGE_BIN, TAKE_BACK};
pub use steps::{Did, MADE, SAME};
pub use together::Together;
pub use unchecked::Unchecked;
pub use write::Key;

use due::Due;
use grants::{Grants, tightest};
use numbers::Numbered;
pub(crate) use order::Order;
use steps::Steps;
pub use strict::Topics;
use strict::{Looks, Open};
use together::Gathered;
use touched::AllTouched;
pub(crate) use touched::{PARTS, Touched};
use watching::Watching;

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
    /// The request, where it may come again: whether it was answered before is asked with the first statement, and until that is
    /// known no other is sent.
    once: tokio::sync::Mutex<Option<Once>>,
    /// What was answered to this request before.
    answered: Mutex<Option<Kept>>,
    /// A statement went wrong: the database does nothing more in this transaction.
    broken: AtomicBool,
    /// What went wrong first.
    first: Mutex<Option<Earlier>>,
    /// It was asked whether the permission of the route goes as far as what this is about.
    weighed: Weighed,
    /// The types whose forms were asked of what was sent.
    asked_forms: Mutex<BTreeSet<&'static str>>,
    /// By what right the first thing was done that asked for one.
    by_right: OnceLock<ByRight>,
    watched: Mutex<BTreeSet<Topic>>,
    /// What this transaction has changed: told once it is committed.
    changed: Mutex<BTreeSet<Topic>>,
    /// Of a transaction that changes something: what is done with what was read in it, once it is committed. None: it only looks.
    after: Option<Mutex<Vec<Box<dyn FnOnce() + Send + Sync>>>>,
    /// The records this transaction locked or made, by table: their parts are its to read ([`Reader::parts_of`]).
    held: Mutex<std::collections::HashSet<(&'static str, Uuid)>>,
    /// What tells a mistake of the code, while it is made.
    looks: Mutex<Looks>,
    /// What of the records it comes for is to be done first ([`crate::Owing`]).
    due: Mutex<Due>,
    /// What lies in blocks and was undone for it.
    undone: Mutex<crate::cold::Undone>,
    /// The marks it goes by for what is kept in memory: those of the request it is for, else those it read itself.
    marks: Mutex<Option<crate::Marks>>,
}

/// What goes with the commit.
#[derive(Default)]
pub(crate) struct Changes {
    last: Batch,
    /// Records as they were when they were locked, as he sees them.
    before: HashMap<(&'static str, Uuid), Before>,
    /// Records this transaction made: nobody else sees them before the commit, so they are its to change, and only their ids
    /// are kept (a transaction may make many).
    created: std::collections::HashSet<(&'static str, Uuid)>,
    /// What each of those names that is then its own ([`crate::Belonging`]), where it names any.
    named: HashMap<(&'static str, Uuid), Vec<Uuid>>,
    /// Why a record was locked past what the caller sees ([`Unchecked::lock`]): said in the audit of what becomes of it.
    unchecked: HashMap<(&'static str, Uuid), &'static str>,
    /// By whose right a record was locked, where the operation asked for one: that of somebody he stands in for, or his own.
    by_right: HashMap<(&'static str, Uuid), ByRight>,
    /// Their fields the caller does not see whole.
    not_his: HashMap<(&'static str, Uuid), Vec<&'static str>>,
    /// The steps done here of records that keep who did them.
    steps: Steps,
    /// For which operation each was locked last, and the files it takes ([`crate::Operation::takes_files`]).
    takes: HashMap<(&'static str, Uuid), Locked>,
    touched: AllTouched,
    /// A statement of one's own changed rows.
    changed: bool,
    notes: Map<String, Json>,
    /// Records `If-Match` was compared with: once each, when first locked; what this transaction saved since is no change of
    /// somebody else's.
    matched: std::collections::HashSet<Uuid>,
    /// A mistake of the code found where nothing could be answered at once ([`Tx::note`] of a name of Roka's, a statement of
    /// [`Tx::with_commit`] over the table of a [`Resource`]).
    mistake: Option<String>,
    /// Gapless numbers to be taken with the commit ([`Tx::gapless_number`]), of records still there then.
    numbered: Vec<Numbered>,
    /// What goes with the commit in one statement for all of a sort ([`Tx::together`]), by the name of the sort.
    together: BTreeMap<&'static str, Box<dyn Gathered>>,
    /// What is known of the conditions over what is changed here ([`crate::Whenever`]).
    watching: Watching,
    /// Where the database ends and forgets it, all of it is done again ([`Tx::may_be_done_again`]).
    again: bool,
    /// The work is done, and what follows from it goes on by itself.
    goes_on: bool,
    /// What was locked and has not been done with yet, while the system is made.
    open: Open,
    /// The records that went into the bin, by themselves or with another.
    binned: std::collections::HashSet<(&'static str, Uuid)>,
    /// Those of them that were deleted by themselves.
    in_bin: Vec<(&'static str, Uuid)>,
    /// What is deleted goes for good.
    for_good: bool,
}

/// For which operation a record was locked.
#[derive(Clone, Default)]
pub(crate) struct Locked {
    /// Empty: a rule alone.
    name: &'static str,
    files: Option<&'static [&'static str]>,
    /// Of a rule alone: the permissions it asks for, and whether it lets one's own.
    asks: Vec<&'static str>,
    own: bool,
}

impl Changes {
    /// Something was changed, or is with the commit.
    fn are_any(&self) -> bool {
        self.changed
            || !self.touched.is_empty()
            || !self.numbered.is_empty()
            || !self.together.is_empty()
            || !self.last.is_empty()
    }
}

/// A record as it was when it was locked.
#[derive(Clone)]
pub(crate) struct Before {
    /// As he sees it: what he gives back is compared with this.
    seen: Json,
    /// As it is, where he does not see all of it: what is kept of it when it goes.
    whole: Option<Json>,
    /// What is kept sealed in it, by field: as JSON any two look alike.
    sealed: Vec<Option<Vec<u8>>>,
}

/// What the names of Roka's own in the detail of the audit begin with.
pub(crate) const RESERVED: &str = "roka.";
/// When he showed for what was done, and for nothing else, that it is he.
const FOR_THIS: &str = "roka.confirmed_for_this";

/// A transaction on the copy that sees all that was committed on the database when it was asked for: none where the copy does not
/// have that within `most`. A copy that was cut off has played all it was sent, so the database is asked how far it is itself.
async fn on_copy(
    cx: &Context,
    copy: &roka_database::Pool,
    most: std::time::Duration,
) -> Result<Option<roka_database::Tx>> {
    let now = "SELECT pg_current_wal_flush_lsn()::text";
    let rows = roka_database::rows(&cx.write.get().await?, now, &[]).await?;
    let at: String = rows
        .first()
        .ok_or_else(|| anyhow!("no answer"))?
        .try_get(0)?;
    let begun = Instant::now();
    loop {
        // Asked before the transaction begins: what that sees is fixed with its first statement, and has to be of later.
        let db = copy.get().await?;
        let has = "SELECT NOT pg_is_in_recovery() OR coalesce(pg_last_wal_replay_lsn() >= $1::text::pg_lsn, false)";
        let rows = roka_database::rows(&db, has, &[&at]).await?;
        if rows
            .first()
            .ok_or_else(|| anyhow!("no answer"))?
            .try_get(0)?
        {
            return Ok(Some(roka_database::Tx::on(db, roka_database::Mode::Look)));
        }
        drop(db);
        if begun.elapsed() >= most {
            return Ok(None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// How far the copy for reports is behind; none where it soon has all that was committed when it was asked, or where there is none.
#[doc(hidden)]
pub async fn copy_is_behind(
    cx: &Context,
    soon: std::time::Duration,
) -> Result<Option<jiff::SignedDuration>> {
    let Some((copy, _)) = &cx.reports else {
        return Ok(None);
    };
    if on_copy(cx, copy, soon).await?.is_some() {
        return Ok(None);
    }
    let sql =
        "SELECT coalesce(extract(epoch FROM now() - pg_last_xact_replay_timestamp()), 0)::float8";
    let rows = roka_database::rows(&copy.get().await?, sql, &[]).await?;
    let behind: f64 = rows
        .first()
        .ok_or_else(|| anyhow!("no answer"))?
        .try_get(0)?;
    Ok(Some(jiff::SignedDuration::from_secs_f64(
        behind.max(soon.as_secs_f64()),
    )))
}

/// What a rule says for somebody, in SQL ([`Reader::says`]). Nothing but a rule gives one, so that no statement of one's own passes for
/// what one says ([`Reader::all_ruled`]).
#[doc(hidden)]
pub struct Ruled(String);

impl Ruled {
    /// It holds of none, whatever there is.
    pub fn is_of_none(&self) -> bool {
        self.0 == NO
    }
}

impl std::fmt::Display for Ruled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Reader {
    /// Begins to look for somebody. It ends when it is dropped.
    pub async fn begin(cx: &Context, caller: Caller, action: Action) -> Result<Self> {
        let db = roka_database::Tx::begin(&cx.write, roka_database::Mode::Look).await?;
        let db = action.within(db)?;
        let from = Some(Instant::now());
        Ok(Self::new(cx, caller, action, db, from, None, false))
    }

    /// Begins to look for a report or an export: on the copy that follows the database, where there is one that answers and soon has
    /// all that was committed by now; else on the database itself, and that is in the log. What is read is never older than the
    /// question.
    #[doc(hidden)]
    pub async fn for_reports(cx: &Context, caller: Caller, action: Action) -> Result<Self> {
        if let Some((copy, most)) = &cx.reports {
            match on_copy(cx, copy, *most).await {
                Ok(Some(db)) => {
                    let db = action.within(db)?;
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
        // As they are now, not as somebody has them read later in the same request: it may see the database as it was before that.
        let marks = caller.seen.as_ref().and_then(crate::Seen::marks);
        Self(Arc::new(Inner {
            after: writes.then(Mutex::default),
            cx: cx.clone(),
            caller,
            weighed: action.weighed.clone().unwrap_or_default(),
            asked_forms: Mutex::default(),
            by_right: OnceLock::new(),
            action,
            now: cx.now(),
            from,
            db,
            once: tokio::sync::Mutex::new(once),
            answered: Mutex::default(),
            broken: AtomicBool::new(false),
            first: Mutex::default(),
            watched: Mutex::default(),
            changed: Mutex::default(),
            held: Mutex::default(),
            looks: Mutex::default(),
            due: Mutex::default(),
            undone: Mutex::default(),
            marks: Mutex::new(marks),
        }))
    }

    pub fn context(&self) -> &Context {
        &self.0.cx
    }
    pub(crate) fn undone_of(&self) -> &Mutex<crate::cold::Undone> {
        &self.0.undone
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
    #[doc(hidden)]
    pub fn sees_from(&self) -> Option<Instant> {
        self.0.from.filter(|_| self.0.after.is_none())
    }
    /// Whether this transaction has told of this change ([`Tx::changed`]): what is kept in memory of it is what was before.
    #[doc(hidden)]
    pub fn has_changed(&self, topic: impl FnOnce() -> Topic) -> bool {
        let changed = locked(&self.0.changed);
        !changed.is_empty() && changed.contains(&topic())
    }
    pub(crate) fn own_marks(&self) -> Option<crate::Marks> {
        *locked(&self.0.marks)
    }
    pub(crate) fn keep_marks(&self, marks: crate::Marks) {
        *locked(&self.0.marks) = Some(marks);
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

    /// From here on it sees the database as it is by the next statement: for what is read up to a point that had to be taken by a
    /// look of its own. What was read before is of another moment.
    #[doc(hidden)]
    pub fn look_anew(&self) -> Result<()> {
        if self.0.after.is_some() {
            return Err(anyhow!("a transaction sees what others commit anyway").into());
        }
        self.0.db.look_anew();
        *locked(&self.0.marks) = None;
        Ok(())
    }

    /// What was sent beside others may hear first that one of them went wrong: that one is asked before, so that it is what is told.
    pub(crate) async fn went<T>(
        &self,
        sent: std::result::Result<T, roka_database::Error>,
    ) -> Result<T> {
        if let Err(error) = &sent
            && error.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION)
            && locked(&self.0.first).is_none()
        {
            tokio::task::yield_now().await;
        }
        sent.map_err(|error| self.failed(error))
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
                collided: earlier.collided,
                said: earlier.said.clone(),
            };
            return anyhow::Error::new(earlier).into();
        }
        if first.is_none() {
            *first = Some(Earlier {
                state: error.code().cloned(),
                collided: error.is_well_again(),
                said: error.to_string(),
            });
        }
        error.into()
    }

    /// Sends several statements in one trip.
    pub(crate) async fn send_batch(&self, batch: Batch) -> Result<Vec<Got>> {
        if !batch.is_empty() && batch.only_reads() {
            return self.send(batch, None).await;
        }
        // What has to be known before anything is done goes first, by itself.
        self.send(Batch::default(), None).await?;
        let mut batch = batch;
        locked(&self.0.undone).all_asked(&mut batch);
        let sent = self.0.db.send(batch).await;
        self.went(sent).await
    }

    /// Sends what only reads and one statement behind it, or one of the two, in one trip, and gives what each of them gave; with it, if it is
    /// the first, what has to be known before anything is done.
    async fn send(&self, mut reads: Batch, ask: Option<Ask<'_>>) -> Result<Vec<Got>> {
        let instead = {
            let undone = locked(&self.0.undone);
            undone.all_asked(&mut reads);
            let ask = ask.as_ref();
            ask.and_then(|ask| undone.asked(ask.sql, ask.with.len()))
        };
        let Some((sql, rows)) = instead else {
            return self.send_as_it_is(reads, ask).await;
        };
        let given = rows
            .iter()
            .map(|rows| rows as &(dyn tokio_postgres::types::ToSql + Sync));
        let (with, rows) = ask.map_or((&[][..], false), |ask| (ask.with, ask.rows));
        let with: Vec<_> = with.iter().copied().chain(given).collect();
        let ask = Ask {
            sql: &sql,
            with: &with,
            rows,
        };
        self.send_as_it_is(reads, Some(ask)).await
    }
    async fn send_as_it_is(&self, reads: Batch, ask: Option<Ask<'_>>) -> Result<Vec<Got>> {
        let mut first = self.0.once.lock().await;
        let Some(once) = &*first else {
            drop(first);
            let sent = match ask {
                Some(ask) => self.0.db.ask(reads, ask).await,
                None if reads.is_empty() => return Ok(Vec::new()),
                None => self.0.db.send(reads).await,
            };
            return self.went(sent).await;
        };
        let mut before = Batch::default();
        once.lock(&mut before);
        // What is done from here can be undone alone, so that a refusal is kept under the same lock.
        before.say("SAVEPOINT work");
        let known = before.mark().0;
        before.append(reads);
        let sent = match ask {
            Some(ask) => self.0.db.ask(before, ask).await,
            None => self.0.db.send(before).await,
        };
        let mut got = sent.map_err(|error| self.failed(error))?;
        let asked = got.split_off(known);
        let kept = once.before(got.remove(1))?;
        // Only now: where nobody waited for it, it is still to be asked.
        *first = None;
        if let Some(kept) = kept {
            *locked(&self.0.answered) = Some(kept);
            return Err(anyhow!(Answered).into());
        }
        Ok(asked)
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
            .send(Batch::default(), Some(ask))
            .await?
            .pop()
            .map(Got::rows)
            .unwrap_or_default())
    }

    /// The rows of a statement, whatever was undone for this.
    pub(crate) async fn rows_as_they_are(&self, sql: &str, with: Asking<'_>) -> Result<Vec<Row>> {
        let ask = Ask {
            sql,
            with,
            rows: true,
        };
        let mut got = self.send_as_it_is(Batch::default(), Some(ask)).await?;
        Ok(got.pop().map(Got::rows).unwrap_or_default())
    }
    /// What these ask, and a statement behind them, in one trip.
    pub(crate) async fn ask_behind(
        &self,
        reads: Batch,
        sql: &str,
        with: Asking<'_>,
    ) -> Result<Vec<Got>> {
        let ask = Ask {
            sql,
            with,
            rows: true,
        };
        self.send(reads, Some(ask)).await
    }

    /// All rows of a query. The columns are found by the names of the fields.
    ///
    /// A statement of one's own may not be over the table of a [`Resource`]: that goes by `find`, `lock`, a listing,
    /// `all_visible`, `save`, which keep to what he may see and write the audit. Where it has to, `unchecked("why")`.
    pub async fn all<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        self.over_none(sql, &[])?;
        self.reads_by_itself(sql);
        self.all_of(sql, with).await
    }
    /// The same, and behind what these ask, in one trip.
    pub(crate) async fn all_behind<T: Record>(
        &self,
        reads: Batch,
        sql: &str,
        with: Asking<'_>,
    ) -> Result<(Vec<Got>, Vec<T>)> {
        self.over_none(sql, &[])?;
        self.reads_by_itself(sql);
        let mut got = self.ask_behind(reads, sql, with).await?;
        let rows = got.pop().map(Got::rows).unwrap_or_default();
        let all = rows.iter().map(T::read).collect::<Result<_, _>>()?;
        Ok((got, all))
    }
    /// The first row of a query, if there is one.
    pub async fn maybe<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Option<T>> {
        self.over_none(sql, &[])?;
        self.reads_by_itself(sql);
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
        self.over_none(sql, &[])?;
        self.reads_by_itself(sql);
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

    /// Who asks, when, and in which system.
    pub(crate) fn here(&self) -> Here<'_> {
        Here {
            caller: self.caller(),
            now: self.now(),
            places: &self.context().places,
        }
    }
    /// What a rule says of a row of its kind's table for whoever this is for, in SQL.
    pub(crate) fn rule<T: Resource>(&self, rule: &Rule<T>, params: &mut Params) -> String {
        self.rule_at(rule, &its_own::<T>(), params)
    }
    /// The same, where the columns have something else before them.
    pub(crate) fn rule_at<T>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> String {
        let says = rule.said(self.here(), prefix, params);
        self.weighed_by(rule);
        says
    }
    /// What it says by the rights of one of those they are weighed by ([`crate::Operation::turns`]).
    pub(crate) fn rule_in<T: Resource>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        params: &mut Params,
    ) -> String {
        self.rule_in_at(turn, rule, &its_own::<T>(), params)
    }
    /// The same, where the columns have something else before them.
    pub(crate) fn rule_in_at<T>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        prefix: &str,
        params: &mut Params,
    ) -> String {
        self.weighed_by(rule);
        rule.said_in(turn, self.here(), prefix, params)
    }
    fn weighed_by<T>(&self, rule: &Rule<T>) {
        // Over what the route's permission is held is said by a rule that holds it: one about something else says nothing of it,
        // whether the route reads or writes.
        if let Access::Needs(needed) = self.0.action.access
            && rule.permissions().contains(&needed)
        {
            self.0.weighed.say();
        }
    }

    /// The same, and asked aside: it is not over this that the route's permission is weighed.
    pub(crate) fn aside<T: Resource>(&self, rule: &Rule<T>, params: &mut Params) -> String {
        rule.said(self.here(), &its_own::<T>(), params)
    }
    pub(crate) fn aside_in<T: Resource>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        params: &mut Params,
    ) -> String {
        rule.said_in(turn, self.here(), &its_own::<T>(), params)
    }
    /// The same for a statement of Roka's own over a table of a kind, each column with this before it.
    #[doc(hidden)]
    pub fn says<T: Resource>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> Ruled {
        Ruled(rule.said(self.here(), prefix, params))
    }
    /// A rule said for whom it falls to: whoever holds what it asks for by a role that names it. The administrator holds all, and is let by
    /// every rule; to him it falls where nobody else may: the rule is asked once more, each right in it of all who are there ([`crate::Callers::nobody_holds`]).
    #[doc(hidden)]
    pub fn falls_to<T: Resource>(
        &self,
        rule: &Rule<T>,
        prefix: &str,
        params: &mut Params,
    ) -> Result<Ruled> {
        let caller = self.caller();
        let Some(given) = caller.held.as_given() else {
            return Ok(self.says(rule, prefix, params));
        };
        let given = Caller {
            held: given,
            ..caller.clone()
        };
        let here = Here {
            caller: &given,
            ..self.here()
        };
        let given = rule.said(here, prefix, params);
        if given == YES || rule.is_open() {
            return Ok(Ruled(given));
        }
        let all = rule.said(self.here(), prefix, params);
        let callers = self.shared::<crate::CallersOf>()?;
        let somebody = Somebody::of(&*callers.0, rule, prefix);
        let somebody = rule.sql(&mut crate::Asked {
            caller,
            now: self.now(),
            params,
            prefix,
            places: &self.context().places,
            turn: None,
            denied: false,
            somebody: Some(&somebody),
            unshared: false,
        });
        Ok(Ruled(format!(
            "({given} OR ({all}) AND ({somebody}) IS NOT TRUE)"
        )))
    }

    /// How far a permission goes for him, with that of those he stands in for.
    pub fn reach(&self, permission: Permission) -> Arc<Reach> {
        self.0.caller.reach(permission)
    }

    pub fn needs(&self) -> Option<Permission> {
        match self.0.action.access {
            Access::Needs(permission) => Some(permission),
            Access::Public | Access::SignedIn => None,
        }
    }

    #[doc(hidden)]
    pub fn narrowed_by(&self, permission: Permission) -> Arc<Reach> {
        if self.0.action.access == Access::Needs(permission) {
            self.0.weighed.say();
        }
        self.reach(permission)
    }

    /// Refuses where the permission does not go as far as this for himself nor for anybody he stands in for: by whose it does, it is
    /// done.
    fn weigh(&self, permission: Permission, goes: impl Fn(&Held) -> bool) -> Result<()> {
        if self.0.action.access == Access::Needs(permission) {
            self.0.weighed.say();
        }
        let caller = self.caller();
        // The tightest of his grants that is enough by itself; else it is all of them together.
        let by = |held: &Held| {
            Grants::enough(held, held.giving(&[permission]), |one| {
                goes(&held.by(Some(one)))
            })
        };
        if permission.is_in_no_place() {
            self.may_in(None);
        }
        if caller.is_system() || goes(&caller.held) {
            self.first_by(|| by(&caller.held).by(None));
            return Ok(());
        }
        let others = caller.held.stands_for().iter();
        let others: Vec<_> = others.filter(|one| goes(&one.held)).collect();
        if others.is_empty() {
            return Err(missing(permission, &self.reach(permission)).into());
        }
        self.first_by(|| tightest(others.into_iter().map(|one| (one.account, by(&one.held)))));
        Ok(())
    }
    fn first_by(&self, right: impl FnOnce() -> ByRight) {
        self.0.by_right.get_or_init(right);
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
        self.weigh(permission, |held| held.reach(permission.name).covers(at))?;
        self.may_in(Some(at));
        Ok(())
    }
    /// Refuses who has not shown lately that it is he: for an operation that wants it only for some of what it is given. One that
    /// always does says so where its route stands: `.confirmed()`. What he has to mean each time asks `tx.confirmed_for_this()`.
    pub fn confirmed(&self) -> Result<()> {
        self.caller().confirmed_lately(self.now())
    }

    /// Refuses who does not hold the permission over everything: for what is in no place.
    pub fn require_everywhere(&self, permission: Permission) -> Result<()> {
        self.weigh(permission, |held| held.reach(permission.name).everything)?;
        self.may_in(None);
        Ok(())
    }

    /// Refuses who does not hold the permission over anything: for what hangs on no data, such as which roles there are.
    pub fn require_anywhere(&self, permission: Permission) -> Result<()> {
        // Over which of it is asked by what he does with it: whatever gives it him let him.
        self.weigh(permission, |held| held.has(permission.name))
    }

    /// Says what the answer hangs on: where it is sent live, it is sent again when that changes. What is opened or listed by a
    /// [`Resource`] is watched without this. All of a kind is its [`Resource::NAME`], one of them its `Id`, one place
    /// `STORE.at(id)`; a name of one's own is said with `Module::topics`.
    pub fn watch(&self, topic: impl Into<Topic>) {
        let topic = topic.into();
        self.looks_for(&topic);
        locked(&self.0.watched).insert(topic);
    }
    /// From where on an answer tells what is new, where who asks did not say it: from now. Of one that is sent live it is what the first
    /// said, each time: from another moment each time it would never have anything to tell.
    #[doc(hidden)]
    pub fn from_the_first(&self, now: String) -> String {
        match &self.0.action.live {
            Some(live) => live.from.get_or_init(|| now).clone(),
            None => now,
        }
    }
    /// Something has happened that cannot be told yet, and nothing will say when it can: an answer that is sent live is asked for
    /// again soon.
    #[doc(hidden)]
    pub fn is_not_all(&self) {
        if let Some(live) = &self.0.action.live {
            live.not_all.store(true, Ordering::Relaxed);
        }
    }
    /// By the clock alone it is another then: an answer that is sent live is asked for again at that moment, though nothing is said.
    pub fn holds_until(&self, at: Timestamp) {
        if let Some(live) = &self.0.action.live {
            let mut until = locked(&live.until);
            *until = Some(until.map_or(at, |before| before.min(at)));
        }
    }
    /// Whether the answer is sent live, and again whenever it has become another.
    #[doc(hidden)]
    pub fn is_live(&self) -> bool {
        self.0.action.live.is_some()
    }
    /// How far the answers before this one looked without finding anything for him, of one that is sent live.
    pub fn passed(&self) -> Option<String> {
        let live = self.0.action.live.as_ref()?;
        locked(&live.passed).clone()
    }
    /// Up to here there is nothing for him. He is not told so: that something was there is not his to know.
    pub fn passes(&self, to: String) {
        if let Some(live) = &self.0.action.live {
            *locked(&live.passed) = Some(to);
        }
    }
    pub fn watched(&self) -> BTreeSet<Topic> {
        locked(&self.0.watched).clone()
    }
    /// What this part of an answer hangs on by itself, beside what comes of it. One part after the other, not two at once.
    #[doc(hidden)]
    pub async fn watched_by<O>(&self, part: impl Future<Output = O>) -> (O, BTreeSet<Topic>) {
        let before = std::mem::take(&mut *locked(&self.0.watched));
        let came = part.await;
        let mut watched = locked(&self.0.watched);
        let its = watched.clone();
        watched.extend(before);
        (came, its)
    }

    /// A route that needs a permission has to say over what it is needed. One that forgets it lets in nobody but who holds it over
    /// everything: else a role in one place would do in all.
    #[doc(hidden)]
    pub fn check_weighed(&self) -> Result<()> {
        self.0.weighed.check(&self.0.caller, &self.0.action)
    }
}

/// What stands before the columns of a kind in a statement over its table: a rule that looks something up in another table which has a
/// column of the same name would else mean that one.
pub(crate) fn its_own<T: Resource>() -> String {
    format!("{}.", T::TABLE)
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
        let mode = match caller.is_seated() {
            true => roka_database::Mode::Seated,
            false => roka_database::Mode::Write,
        };
        let db = action.within(roka_database::Tx::begin(&cx.write, mode).await?)?;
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
        self.over_none(sql, &[])?;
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
        self.send(Batch::default(), Some(ask)).await?;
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
        Ok(match self.send(Batch::default(), Some(ask)).await?.pop() {
            Some(Got::Changed(n)) => {
                self.changes().changed |= n > 0;
                n
            }
            Some(Got::Rows(_)) | None => 0,
        })
    }

    /// Tells whoever watches it that something has changed, once this is committed.
    pub fn changed(&self, topic: impl Into<Topic>) {
        let topic = topic.into();
        if let Some(unknown) = self.is_unknown(&topic) {
            let told = format!("it is told that {unknown} has changed");
            self.changes().mistake.get_or_insert(told);
        }
        locked(&self.reader.0.changed).insert(topic);
    }

    /// Places were put within others, or moved out: it counts from the next request on, in every instance.
    pub fn places_moved(&self) {
        self.changed(Topic::new(crate::PLACES_CHANGED));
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
            by_right: None,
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

    /// The same where there may be several of it: each is added to a list under this name.
    pub fn note_one_of(&self, name: &str, value: impl Into<Json>) {
        let before = self.changes().notes.get(name).cloned();
        let mut all = match before {
            Some(Json::Array(all)) => all,
            Some(_) | None => Vec::new(),
        };
        all.push(value.into());
        self.note(name, all);
    }

    /// He showed at this moment, for this alone, that it is he.
    #[doc(hidden)]
    pub fn confirmed_for(&self, at: Timestamp) {
        let at = Json::from(at.to_string());
        self.changes().notes.insert(FOR_THIS.to_owned(), at);
    }
    #[doc(hidden)]
    pub fn is_confirmed_for_this(&self) -> bool {
        self.changes().notes.contains_key(FOR_THIS)
    }

    /// A mistake of the code that was told to nothing at once: the transaction is not committed.
    pub(crate) fn mistake(&self) -> Option<String> {
        self.changes().mistake.clone()
    }

    /// What was sent was checked by the form of this type.
    pub(crate) fn asks_its_form(&self, of: &'static str) {
        locked(&self.0.asked_forms).insert(of);
    }
    /// The route has a form, and what was sent was never checked by it.
    pub(crate) fn never_asked_its_form(&self) -> Option<String> {
        let of = self.0.action.asks?;
        (!locked(&self.0.asked_forms).contains(of)).then(|| {
            format!(
                "{} never asked whether what was sent is as its form has it: tx.lock_for(id, &input), or tx.fits(&input) where it makes something ({of})",
                self.0.action.name
            )
        })
    }

    /// Adds statements that are sent with the commit: no trip of their own, and no answer. None of them is over the table of a
    /// [`Resource`], as none of [`Tx::execute`] is: one that is, is a mistake of the code, and nothing done is kept. Where it has
    /// to be, `unchecked("why").with_commit(…)`.
    pub fn with_commit(&self, add: impl FnOnce(&mut Batch)) {
        let mut more = Batch::default();
        add(&mut more);
        let over = more
            .statements()
            .find_map(|sql| self.over_none(sql, &[]).err());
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
    #[doc(hidden)]
    pub fn wakes(&self) {
        let cx = self.context().clone();
        self.after_commit(move || cx.wake());
    }

    /// The same for a task, due from this moment on.
    #[doc(hidden)]
    pub fn wakes_from(&self, at: Timestamp) {
        let cx = self.context().clone();
        self.after_commit(move || cx.wake_from(at));
    }

    /// The same for something that takes a moment and that whoever did this must find done: he hears that it is committed only
    /// then.
    #[doc(hidden)]
    pub fn after_commit_waiting<Fut>(&self, does: impl FnOnce() -> Fut + Send + Sync + 'static)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.changes().last.after_waiting(does);
    }

    /// Opens one by its id to answer with it, once something was done: as [`Reader::open`] does, and by which grant it was done
    /// ([`Opened::by`]).
    pub async fn open<T: Resource>(&self, id: Id<T>) -> Result<Opened<T>> {
        self.steps_so_far(id).await?;
        let opened = self.reader.open(id).await?;
        Ok(opened.done_by(self.by(id)))
    }
    /// The same, and none where he does not see it any more: he is answered with nothing then.
    pub async fn open_maybe<T: Resource>(&self, id: Id<T>) -> Result<Option<Opened<T>>> {
        self.steps_so_far(id).await?;
        let opened = self.reader.open_maybe(id).await?;
        Ok(opened.map(|one| one.done_by(self.by(id))))
    }

    /// What was done of it so far is written before it is asked what can be done with it.
    async fn steps_so_far<T: Resource>(&self, id: Id<T>) -> Result<()> {
        let mut batch = Batch::default();
        if self.changes().are_any() {
            self.write_steps(Some((T::TABLE, &[id.uuid()])), &mut batch);
        }
        if !batch.is_empty() {
            self.send_batch(batch).await?;
        }
        Ok(())
    }

    /// By what right the caller does this to a record it locked: by which grant, and of whom, where he stands in for somebody by whose
    /// right alone the operation let him. For what the record itself says of who did it, beside [`Reader::account`].
    pub fn by_right<T: Resource>(&self, id: Id<T>) -> ByRight {
        let changes = self.changes();
        let one = changes.by_right.get(&(T::TABLE, id.uuid())).cloned();
        one.unwrap_or_else(|| self.by_first_right())
    }
    /// The same of what is about no record it locked: by the first right that was asked for here.
    pub fn by_first_right(&self) -> ByRight {
        if let Some(first) = self.reader.0.by_right.get() {
            return first.clone();
        }
        // Nothing was asked but what let him in: held over something, whatever that is.
        let Access::Needs(permission) = self.reader.0.action.access else {
            return ByRight::default();
        };
        let by = |held: &Held| Grants::of(held, held.giving(&[permission]));
        let held = &self.caller().held;
        if held.has(permission.name) {
            return by(held).by(None);
        }
        let others = held.stands_for().iter();
        let others = others.filter(|one| one.held.has(permission.name));
        tightest(others.map(|one| (one.account, by(&one.held))))
    }
    /// The caller as the audit is to have him, of what is about no record this transaction locked.
    #[doc(hidden)]
    pub fn who_did_it(&self) -> Caller {
        self.caller().as_one(self.by_first_right().of).into_owned()
    }

    /// Which files are put to a record by the operation it was locked for ([`crate::Operation::takes_files`]); none where it was made here, or
    /// locked by a rule alone: whatever the system takes. An operation that does not say so takes none.
    #[doc(hidden)]
    pub fn files_taken<T: Resource>(&self, id: Uuid) -> Result<Option<&'static [&'static str]>> {
        let locked = self.changes().takes.get(&(T::TABLE, id)).cloned();
        match locked {
            Some(Locked {
                files: Some(types), ..
            }) => Ok(Some(types)),
            Some(Locked { name, .. }) if !name.is_empty() => Err(anyhow!(
                "files are put to a {} by its operation {name}, which does not say that it takes any, so no page is told which: Operation::takes_files",
                T::NAME
            )
            .into()),
            _ => Ok(None),
        }
    }

    /// Whether this transaction locked or made a record: it alone changes it, and what is kept beside it.
    #[doc(hidden)]
    pub fn has_locked<T: Resource>(&self, id: Id<T>) -> bool {
        locked(&self.reader.0.held).contains(&(T::TABLE, id.uuid()))
    }

    /// Goes no further where something is to be done first of one of these, which it has just locked. Seen at once: whatever the
    /// record is like now, for who comes later than that it is not.
    async fn nothing_first(&self, kind: &'static str, ids: Vec<Uuid>) -> Result<()> {
        if self.reader.0.action.owed || ids.is_empty() {
            return Ok(());
        }
        let Ok(owing) = self.shared::<Owing>() else {
            return Ok(());
        };
        if !owing.0.is_kept_of(kind) || !owing.0.is_owed(self, kind, &ids).await? {
            return Ok(());
        }
        let first = First {
            kind,
            ids,
            found: false,
        };
        let mut due = locked(&self.reader.0.due);
        due.first.get_or_insert_with(|| first.clone());
        Err(anyhow::Error::new(first).into())
    }

    /// Makes sure that it has begun, and that the same request was not answered before.
    pub(crate) async fn begun(&self) -> Result<()> {
        self.send(Batch::default(), None).await.map(drop)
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
    /// What asked for it does all of it again where the database ends and forgets it. So the commit waits for no disk, where nobody hears
    /// of it either: nothing is put in to be done, no page is told, and nothing is done after it.
    #[doc(hidden)]
    pub fn may_be_done_again(&self) {
        self.changes().again = true;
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
        // Of what was locked for a step and left as it was, while something else was done: that was the step.
        let changed = self.changes().are_any();
        if changed {
            let mut last = Batch::default();
            self.write_steps(None, &mut last);
            self.changes().last.append(last);
        }
        let mut all = std::mem::take(&mut *self.changes());
        let mut alone = all.again && all.together.is_empty() && all.last.is_followed_by_nothing();
        let any = changed || !all.notes.is_empty();
        // What others may wait for comes in the same order whoever sends it, so that no two wait for each other: the numbers by
        // their numbering, then each sort of what goes together, which orders its own.
        let mut numbered = std::mem::take(&mut all.numbered);
        numbered.sort_by(|a, b| a.order().cmp(&b.order()));
        for n in numbered {
            n.into_batch(&mut all.last);
        }
        for (_, sort) in std::mem::take(&mut all.together) {
            sort.into_batch(&mut all.last);
        }
        for does in self
            .reader
            .0
            .after
            .iter()
            .flat_map(|after| std::mem::take(&mut *locked(after)))
        {
            alone = false;
            all.last.after(does);
        }
        let mut topics = std::mem::take(&mut *locked(&self.reader.0.changed));
        // His pages show that he cannot do the other any more, also where the record itself was left as it was.
        if changed {
            for ((_, id), done) in all.steps {
                topics.extend([Topic::new(done.kind), Topic::of(done.kind, id)]);
            }
        }
        if crate::Marks::become_others(&topics, &mut all.last)
            && let Some(seen) = self.caller().seen.clone()
        {
            all.last.after(move || seen.are_over());
        }
        if alone && topics.is_empty() {
            all.last.say("SET LOCAL synchronous_commit = off");
        }
        (all.last, all.touched.into_vec(), topics, all.notes, any)
    }
    pub(crate) async fn finish(&self, last: Batch) -> Result<()> {
        let ended = self.reader.0.db.commit(last).await;
        ended.map(drop).map_err(|error| self.failed(error))
    }

    /// Does the last of it like [`Self::finish`], and then undoes everything.
    pub(crate) async fn undo(&self, last: Batch) -> Result<()> {
        let ended = self.reader.0.db.undo(last).await;
        ended.map_err(|error| self.failed(error))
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
