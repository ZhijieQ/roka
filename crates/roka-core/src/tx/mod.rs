mod apart;
mod belongs;
mod bin;
mod due;
mod erase;
mod grants;
mod guard;
mod known;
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
use futures_util::{FutureExt, future::BoxFuture};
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
    closed::Closed,
    error::Earlier,
    once::Kept,
    owing::{First, Owing},
    rule::{Here, NO, Somebody, YES},
    run::{Answered, Weighed},
};

pub(crate) type Asking<'a> = &'a [&'a (dyn ToSql + Sync)];

pub(crate) use bin::{Asks as DeletedAsks, Judged, judged};
pub use bin::{BIN_CHANGED, Deleted, MANAGE_BIN, TAKE_BACK};
pub use erase::InHistory;
pub use steps::{Did, MADE, SAME};
pub use together::Together;
pub use unchecked::Unchecked;
pub use write::Key;

use due::Due;
use grants::{Grants, tightest};
pub(crate) use guard::{names, tables};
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
pub struct Reader(Closed<Inner>);

/// A [`Reader`] that also changes things. All it did stands together or not at all: it is committed when the handler gives back
/// `Ok`, and undone when it gives back an error. It can be handed on by `clone()`.
#[derive(Clone)]
pub struct Tx {
    reader: Reader,
    changes: Closed<Mutex<Changes>>,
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
    from: Option<Instant>,
    db: roka_database::Tx,
    once: tokio::sync::Mutex<Option<Once>>,
    answered: Mutex<Option<Kept>>,
    broken: AtomicBool,
    first: Mutex<Option<Earlier>>,
    weighed: Weighed,
    asked_forms: Mutex<BTreeSet<&'static str>>,
    by_right: OnceLock<ByRight>,
    watched: Mutex<BTreeSet<Topic>>,
    changed: Mutex<BTreeSet<Topic>>,
    after: Option<Mutex<Vec<Box<dyn FnOnce() + Send + Sync>>>>,
    held: Mutex<std::collections::HashSet<(&'static str, Uuid)>>,
    looks: Mutex<Looks>,
    due: Mutex<Due>,
    undone: Mutex<crate::cold::Undone>,
    marks: Mutex<Option<crate::Marks>>,
    rights: Arc<crate::rights::Known>,
    crowd: OnceLock<crate::crowd::Crowd>,
    known: Mutex<known::Known>,
}

#[derive(Default)]
pub(crate) struct Changes {
    last: Batch,
    before: HashMap<(&'static str, Uuid), Before>,
    created: std::collections::HashSet<(&'static str, Uuid)>,
    named: HashMap<(&'static str, Uuid), Vec<Uuid>>,
    unchecked: HashMap<(&'static str, Uuid), &'static str>,
    by_right: HashMap<(&'static str, Uuid), ByRight>,
    not_his: HashMap<(&'static str, Uuid), Vec<&'static str>>,
    steps: Steps,
    takes: HashMap<(&'static str, Uuid), Locked>,
    touched: AllTouched,
    changed: bool,
    notes: Map<String, Json>,
    matched: std::collections::HashSet<Uuid>,
    mistake: Option<String>,
    numbered: Vec<Numbered>,
    together: BTreeMap<&'static str, Box<dyn Gathered>>,
    watching: Watching,
    again: bool,
    goes_on: bool,
    open: Open,
    binned: std::collections::HashSet<(&'static str, Uuid)>,
    in_bin: Vec<(&'static str, Uuid)>,
    for_good: bool,
    numbers_by_itself: bool,
    erased: HashMap<(&'static str, Uuid), BTreeSet<String>>,
}

#[derive(Clone, Default)]
pub(crate) struct Locked {
    name: &'static str,
    files: Option<&'static [&'static str]>,
    asks: Vec<&'static str>,
    own: bool,
}

impl Changes {
    fn are_any(&self) -> bool {
        self.changed
            || !self.touched.is_empty()
            || !self.numbered.is_empty()
            || !self.together.is_empty()
            || !self.last.is_empty()
    }
}

#[derive(Clone)]
pub(crate) struct Before {
    seen: Json,
    whole: Option<Json>,
    sealed: Vec<Option<Vec<u8>>>,
}

pub(crate) const RESERVED: &str = "roka.";
const FOR_THIS: &str = "roka.confirmed_for_this";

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
    /// Whatever in it may be the name of a table or a function with its schema; a column behind the name of its table looks alike.
    pub fn names(&self) -> std::collections::BTreeSet<String> {
        tables(&self.0).collect()
    }
    /// Each of them holds.
    pub fn all(each: impl IntoIterator<Item = Self>) -> Self {
        let each: Vec<_> = each.into_iter().map(|one| format!("({one})")).collect();
        Self(match each.is_empty() {
            true => YES.to_owned(),
            false => each.join(" AND "),
        })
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
        let marks = caller.seen.as_ref().and_then(crate::Seen::marks);
        Self(Closed::new(Inner {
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
            rights: Arc::default(),
            crowd: OnceLock::new(),
            known: Mutex::default(),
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
    pub(crate) fn has_told(&self, what: crate::Memory) -> bool {
        what.is_told(&locked(&self.0.changed))
    }
    pub(crate) fn crowd(&self) -> &OnceLock<crate::crowd::Crowd> {
        &self.0.crowd
    }
    pub(crate) fn known_rights(&self) -> &crate::rights::Known {
        &self.0.rights
    }
    pub(crate) fn own_marks(&self) -> Option<crate::Marks> {
        *locked(&self.0.marks)
    }
    pub(crate) fn keep_marks(&self, marks: crate::Marks) {
        *locked(&self.0.marks) = Some(marks);
    }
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
        self.0.rights.is_over();
        locked(&self.0.known).forgets();
        Ok(())
    }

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

    pub(crate) fn send_batch(&self, mut batch: Batch) -> BoxFuture<'_, Result<Vec<Got>>> {
        if !batch.is_empty() && batch.only_reads() {
            return self.send(batch, None);
        }
        let sent = async move {
            self.send(Batch::default(), None).await?;
            self.knows_rights().await?;
            locked(&self.0.undone).all_asked(&mut batch);
            let sent = self.0.db.send(batch).await;
            self.went(sent).await
        };
        sent.boxed()
    }

    fn send<'a>(
        &'a self,
        mut reads: Batch,
        ask: Option<Ask<'a>>,
    ) -> BoxFuture<'a, Result<Vec<Got>>> {
        let sent = async move {
            self.knows_rights().await?;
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
        };
        sent.boxed()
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

    pub(crate) async fn rows_as_they_are(&self, sql: &str, with: Asking<'_>) -> Result<Vec<Row>> {
        let ask = Ask {
            sql,
            with,
            rows: true,
        };
        let mut got = self.send_as_it_is(Batch::default(), Some(ask)).await?;
        Ok(got.pop().map(Got::rows).unwrap_or_default())
    }
    /// The same, one after the other as they are read: for what a statement waits for that is told of it ([`crate::Callers::rights`]).
    #[doc(hidden)]
    pub async fn all_beneath<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        let rows = self.rows_as_they_are(sql, with).await?;
        Ok(rows.iter().map(T::read).collect::<Result<_, _>>()?)
    }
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
    /// A statement of one's own may not be over the table of a [`Resource`]: that goes by `find`, `lock`, a listing,
    /// `all_visible`, `save`, which keep to what he may see and write the audit. Where it has to, `unchecked("why")`.
    pub async fn all<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        self.over_none(sql, &[])?;
        self.reads_by_itself(sql);
        self.all_of(sql, with).await
    }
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

    pub(crate) fn here(&self) -> Here<'_> {
        Here {
            caller: self.caller(),
            now: self.now(),
            places: &self.context().places,
            rights: &self.0.rights,
            by_row: false,
            among: self.of_many(false),
        }
    }
    fn of_many(&self, by_name: bool) -> Option<crate::crowd::Seat<'_>> {
        self.0.crowd.get().map(|crowd| crate::crowd::Seat {
            crowd,
            by_name,
            turn: 0,
        })
    }
    pub(crate) fn rule<T: Resource>(&self, rule: &Rule<T>, params: &mut Params) -> String {
        self.rule_at(rule, &its_own::<T>(), params)
    }
    pub(crate) fn rule_by_row<T: Resource>(&self, rule: &Rule<T>, params: &mut Params) -> String {
        self.weighed_by(rule);
        let (prefix, by_row) = (its_own::<T>(), true);
        let here = Here {
            by_row,
            ..self.here()
        };
        self.looks_by(&prefix, rule.said(here, &prefix, params))
    }
    pub(crate) fn rule_at<T>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> String {
        self.weighed_by(rule);
        self.aside_at(rule, prefix, params)
    }
    pub(crate) fn rule_in<T: Resource>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        params: &mut Params,
    ) -> String {
        self.rule_in_at(turn, rule, &its_own::<T>(), params)
    }
    pub(crate) fn rule_in_at<T>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        prefix: &str,
        params: &mut Params,
    ) -> String {
        self.weighed_by(rule);
        self.looks_by(prefix, rule.said_in(turn, self.here(), prefix, params))
    }
    fn weighed_by<T>(&self, rule: &Rule<T>) {
        if let Access::Needs(needed) = self.0.action.access
            && rule.weighs(needed)
        {
            self.0.weighed.say();
        }
    }

    pub(crate) fn aside<T: Resource>(&self, rule: &Rule<T>, params: &mut Params) -> String {
        self.aside_at(rule, &its_own::<T>(), params)
    }
    pub(crate) fn aside_at<T>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> String {
        self.looks_by(prefix, rule.said(self.here(), prefix, params))
    }
    fn looks_by(&self, prefix: &str, says: String) -> String {
        if self.is_live() {
            for table in self.context().kinds.tables_in(&says.replace(prefix, "")) {
                self.watch_table(&table);
            }
            if self.0.rights.was_asked() {
                self.hears(Topic::new(crate::PLACES_CHANGED));
            }
        }
        says
    }
    pub(crate) fn aside_in<T: Resource>(
        &self,
        turn: Option<&StandsFor>,
        rule: &Rule<T>,
        params: &mut Params,
    ) -> String {
        let prefix = its_own::<T>();
        self.looks_by(&prefix, rule.said_in(turn, self.here(), &prefix, params))
    }
    /// The same for a statement of Roka's own over a table of a kind, each column with this before it.
    #[doc(hidden)]
    pub fn says<T: Resource>(&self, rule: &Rule<T>, prefix: &str, params: &mut Params) -> Ruled {
        Ruled(self.aside_at(rule, prefix, params))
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
        let given = match caller.held.as_given() {
            Some(held) => held,
            None if self.0.crowd.get().is_none() => {
                return Ok(self.says(rule, prefix, params));
            }
            None => Held::default(),
        };
        let given = Caller {
            held: given,
            ..caller.clone()
        };
        let here = Here {
            caller: &given,
            among: self.of_many(true),
            ..self.here()
        };
        let given = self.looks_by(prefix, rule.said(here, prefix, params));
        if given == YES || rule.is_open() {
            return Ok(Ruled(given));
        }
        let all = self.aside_at(rule, prefix, params);
        let callers = self.shared::<crate::CallersOf>()?;
        let somebody = Somebody::of(&*callers.0, rule, prefix);
        let somebody = rule.sql(&mut crate::Asked {
            caller,
            now: self.now(),
            params,
            prefix,
            places: &self.context().places,
            rights: &self.0.rights,
            turn: None,
            denied: false,
            somebody: Some(&somebody),
            unshared: false,
            by_row: false,
            among: None,
            only: None,
        });
        let somebody = self.looks_by(prefix, somebody);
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

    fn weigh(&self, permission: Permission, goes: impl Fn(&Held) -> bool) -> Result<()> {
        if self.0.action.access == Access::Needs(permission) {
            self.0.weighed.say();
        }
        let caller = self.caller();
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
        self.weigh(permission, |held| held.has(permission.name))
    }

    /// Says what the answer hangs on: where it is sent live, it is sent again when that changes. What is opened or listed by a
    /// [`Resource`] is watched without this, and so is every kind whose table a statement of one's own names, unless it is said here
    /// what of that kind to watch, or a name of one's own, which then stands for all of them. Not what a function of the database
    /// reads for it. All of a kind is its [`Resource::NAME`], one of them its `Id`, one place `STORE.at(id)`; a name of one's own is
    /// said with `Module::topics`.
    pub fn watch(&self, topic: impl Into<Topic>) {
        let topic = topic.into();
        self.looks_for(&topic);
        self.is_said(&topic);
        self.hears(topic);
    }
    pub(crate) fn hears(&self, topic: impl Into<Topic>) {
        locked(&self.0.watched).insert(topic.into());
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
        let mut watched = locked(&self.0.watched).clone();
        watched.extend(self.follows());
        watched
    }
    /// What this part of an answer hangs on, beside what comes of it: it is not said for the whole, that is for whoever asks. One part after
    /// the other, not two at once.
    #[doc(hidden)]
    pub async fn watched_by<O>(&self, part: impl Future<Output = O>) -> (O, BTreeSet<Topic>) {
        let before = std::mem::take(&mut *locked(&self.0.watched));
        let (mut read, mut said) = Default::default();
        self.swap_read(&mut read, &mut said);
        let came = part.await;
        let its = self.watched();
        *locked(&self.0.watched) = before;
        self.swap_read(&mut read, &mut said);
        (came, its)
    }

    /// A route that needs a permission has to say over what it is needed. One that forgets it lets in nobody but who holds it over
    /// everything: else a role in one place would do in all.
    #[doc(hidden)]
    pub fn check_weighed(&self) -> Result<()> {
        self.0.weighed.check(&self.0.caller, &self.0.action)
    }
}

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
            changes: Closed::new(Mutex::default()),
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
        let which = topic.as_str().contains('/');
        let kind = (!which).then(|| self.context().kinds.get(topic.as_str()));
        let all = kind.flatten().map(|kind| Topic::all_of(kind.name));
        let mut changed = locked(&self.reader.0.changed);
        changed.extend(all);
        changed.insert(topic);
    }
    pub(crate) fn changed_these(&self, kind: &str, ids: impl IntoIterator<Item = Uuid>) {
        let mut changed = locked(&self.reader.0.changed);
        changed.extend(ids.into_iter().map(|id| Topic::of(kind, id)));
        changed.insert(Topic::new(kind));
    }

    /// Places were put within others, or moved out, with SQL of one's own: it counts from the next request on, in every instance. A record
    /// that is made, saved or deleted says it by itself.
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
            erased: None,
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

    pub(crate) fn mistake(&self) -> Option<String> {
        self.changes().mistake.clone()
    }

    pub(crate) fn asks_its_form(&self, of: &'static str) {
        locked(&self.0.asked_forms).insert(of);
    }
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

    pub(crate) async fn begun(&self) -> Result<()> {
        self.send(Batch::default(), None).await.map(drop)
    }
    pub(crate) fn answered(&self) -> Option<Kept> {
        locked(&self.reader.0.answered).take()
    }
    pub(crate) fn is_broken(&self) -> bool {
        self.reader.0.broken.load(Ordering::Acquire)
    }
    pub(crate) fn if_matched(&self) -> bool {
        !self.changes().matched.is_empty()
    }
    /// What asked for it does all of it again where the database ends and forgets it. So the commit waits for no disk, where nobody hears
    /// of it either: nothing is put in to be done, no page is told, and nothing is done after it.
    #[doc(hidden)]
    pub fn may_be_done_again(&self) {
        self.changes().again = true;
    }
    pub(crate) fn take_changes(
        &self,
    ) -> (
        Batch,
        Vec<Touched>,
        BTreeSet<Topic>,
        Map<String, Json>,
        bool,
    ) {
        let changed = self.changes().are_any();
        if changed {
            let mut last = Batch::default();
            self.write_steps(None, &mut last);
            self.changes().last.append(last);
        }
        let mut all = std::mem::take(&mut *self.changes());
        let mut alone = all.again && all.together.is_empty() && all.last.is_followed_by_nothing();
        let any = changed || !all.notes.is_empty();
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
        let mut touched = all.touched.into_vec();
        for one in &mut touched {
            if let Some(fields) = all.erased.get(&(one.kind, one.id)) {
                one.without(fields);
            }
        }
        (all.last, touched, topics, all.notes, any)
    }
    pub(crate) async fn finish(&self, last: Batch) -> Result<()> {
        self.knows_rights().await?;
        let ended = self.reader.0.db.commit(last).await;
        ended.map(drop).map_err(|error| self.failed(error))
    }

    pub(crate) async fn undo(&self, last: Batch) -> Result<()> {
        self.knows_rights().await?;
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
