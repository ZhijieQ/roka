//! When what is old is put aside, how it stands with it, and how it comes back.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::ensure;
use jiff::{SignedDuration, Timestamp, civil::Time};
use roka_core::{
    Account, Before, Caller, Context, Due, Event, GoesWarm, HasOld, Id, MANAGE_OLD, OLD_DATA,
    Outcome, Reader, Refusal, Result, Round, Schema, Setting, Stretch, Tx, check, refuse,
};
use roka_web::{Json, Module, Query, get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::Settings;

pub const WARM: Setting<bool> = Setting::new("warm.on", "Put aside what is old", || false)
    .for_all()
    .in_group(OLD_DATA);
pub const HOURS: Setting<Option<Stretch>> =
    Setting::new("old.hours", "The hours in which it is put aside", || None)
        .for_all()
        .in_group(OLD_DATA);
/// In GB, where the program does not see the disk of the database.
pub const DATABASE_MOST: Setting<Option<i64>> = Setting::new(
    "old.database_most",
    "How large the database may become, in GB",
    || None,
)
.least(1)
.most(1_000_000)
.for_all()
.in_group(OLD_DATA);
pub const AUDIT_WARM_AFTER: Setting<Option<i64>> = Setting::new(
    "audit.warm_after_days",
    "Days until what was done is put aside",
    || None,
)
.least(1)
.most(36_500)
.for_all()
.in_group(OLD_DATA);

const ROUND: &str = "roka.warm";
/// It goes on in its next turn: a round that is stopped with the program is lost by no more than this.
const AT_MOST: Duration = Duration::from_mins(4);
/// Counted no further.
const COUNTED: i64 = 1_000_000;
const GB: i64 = 1_000_000_000;
/// So much is left at any rate while records are moved.
const SPARE: i64 = GB;

pub(crate) fn module() -> Module {
    let module = Module::new("old")
        .permissions(&[MANAGE_OLD])
        .setting(&WARM)
        .setting(&HOURS)
        .setting(&DATABASE_MOST)
        .setting(&AUDIT_WARM_AFTER)
        .warm(GoesWarm::rows(("audit", "roka.audit"), "at", &AUDIT_WARM_AFTER, "true").only_added())
        .round(Round::every(Duration::from_mins(5), ROUND, moves))
        .check("old", async |cx| told(&cx).await)
        .routes([
            get("/api/old", MANAGE_OLD, stands),
            get("/api/old/would", MANAGE_OLD, would).refuses(&["setting_does_not_fit"]),
            post("/api/old/bring-back", MANAGE_OLD, bring_back)
                .named("bring_back")
                .refuses(&["record_is_not_old"]),
            post("/api/old/bring-back-all", MANAGE_OLD, bring_all_back)
                .named("bring_all_back")
                .confirmed()
                .refuses(&[roka_core::Code::from("old_is_on"), room_too_small()]),
        ]);
    #[cfg(feature = "files")]
    let module = module.round(Round::every(
        Duration::from_mins(5),
        "files.cold",
        files_follow,
    ));
    module
}

/// The files of what is old go after their records, and come back after them.
#[cfg(feature = "files")]
async fn files_follow(due: Due) -> Result<()> {
    let cx = due.context();
    let goes = {
        let set = Set::read(&due.read().await?).await?;
        set.on && set.returns.is_none() && set.is_time(time_of_day(cx))
    };
    let went = roka_files::cold::follow(cx, goes, Instant::now() + AT_MOST).await?;
    let sql = "UPDATE roka.old_state SET files_away = $1 WHERE files_away <> $1";
    cx.write.get().await?.execute(sql, &[&went.away]).await?;
    said(cx, "files.cold", "files", (went.there, went.back)).await
}

fn room_too_small() -> roka_core::Code {
    roka_core::Code::new("room_too_small")
        .tells::<i64>("needed")
        .tells::<i64>("left")
}

/// Something that is lacking for records to be moved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "OldLacks")]
struct Lacks {
    code: String,
    /// In bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    needed: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left: Option<i64>,
}
impl Lacks {
    fn of(code: &'static str) -> Self {
        Self {
            code: code.to_owned(),
            needed: None,
            left: None,
        }
    }
}

/// So many; more than a million are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "OldCount")]
struct Counted {
    n: i64,
    more: bool,
}
impl Counted {
    fn of(n: i64) -> Self {
        Self {
            n: n.min(COUNTED),
            more: n > COUNTED,
        }
    }
    fn without(self, other: Self) -> Self {
        Self {
            n: (self.n - other.n).max(0),
            more: self.more,
        }
    }
}

/// How it is set just now.
struct Set {
    on: bool,
    hours: Option<Stretch>,
    most: Option<i64>,
    returns: Option<Returns>,
}

#[derive(roka_core::Record, Clone, Copy, Debug, Serialize, Schema)]
#[schema(name = "OldReturns")]
struct Returns {
    since: Timestamp,
    by: Id<Account>,
}

#[derive(roka_core::Record)]
struct State {
    all_back_at: Option<Timestamp>,
    all_back_by: Option<Id<Account>>,
    held: Value,
    looked_at: Option<Timestamp>,
    files_away: bool,
}

async fn state(db: &Reader) -> Result<State> {
    let sql = "SELECT all_back_at, all_back_by, held, looked_at, files_away FROM roka.old_state";
    db.one(sql, &[]).await
}

impl Set {
    async fn read(db: &Reader) -> Result<Self> {
        let state = state(db).await?;
        let returns = state.all_back_at.zip(state.all_back_by);
        Ok(Self {
            on: db.setting(&WARM, None).await?,
            hours: db.setting(&HOURS, None).await?,
            most: db.setting(&DATABASE_MOST, None).await?,
            returns: returns.map(|(since, by)| Returns { since, by }),
        })
    }
    /// Whether it is one of the hours in which records are moved.
    fn is_time(&self, now: Time) -> bool {
        self.hours.is_some_and(|hours| {
            if hours.from < hours.to {
                hours.from <= now && now < hours.to
            } else {
                hours.from <= now || now < hours.to
            }
        })
    }
}

fn time_of_day(cx: &Context) -> Time {
    cx.zone.to_datetime(cx.now()).time()
}

fn before(cx: &Context, days: i64) -> Option<Timestamp> {
    let days = SignedDuration::from_hours(days.max(0).saturating_mul(24));
    cx.now().checked_sub(days).ok()
}

/// How many bytes are left for the database: on its disk where that is seen, and up to what it may become where that is said.
async fn left(cx: &Context, db: &Reader, most: Option<i64>) -> Result<Option<i64>> {
    let settings: std::sync::Arc<Settings> = cx.shared()?;
    let disk = settings.database_disk.as_deref().and_then(left_on);
    let within = match most {
        Some(gb) => {
            let has: i64 = db
                .scalar("SELECT pg_database_size(current_database())", &[])
                .await?;
            Some((gb.saturating_mul(GB) - has).max(0))
        }
        None => None,
    };
    Ok(disk.into_iter().chain(within).min())
}

fn left_on(path: &Path) -> Option<i64> {
    match rustix::fs::statvfs(path) {
        Ok(disk) => i64::try_from(disk.f_bavail.saturating_mul(disk.f_frsize)).ok(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "how much room the database has left is not seen");
            None
        }
    }
}

#[derive(roka_core::Record)]
struct Size {
    rows: i64,
    bytes: i64,
}

/// How many bytes the records take that are to be put aside, as far as the database knows how many it has.
async fn weight(db: &Reader, kind: &str, due: Counted) -> Result<i64> {
    if due.n == 0 {
        return Ok(0);
    }
    let sql = "SELECT greatest(max(c.reltuples) FILTER (WHERE l.nth = 0), 0)::bigint AS rows, coalesce(sum(pg_total_relation_size(c.oid)), 0)::bigint AS bytes FROM roka.warm_link l JOIN pg_class c ON c.oid = to_regclass(l.\"table\") WHERE l.kind = $1";
    let size: Size = db.one(sql, &[&kind]).await?;
    if due.more || due.n >= size.rows {
        return Ok(size.bytes);
    }
    let bytes = i128::from(size.bytes) * i128::from(due.n) / i128::from(size.rows.max(1));
    Ok(i64::try_from(bytes).unwrap_or(i64::MAX))
}

/// How it stands with one kind.
struct OfKind<'a> {
    kind: &'a GoesWarm,
    days: Option<i64>,
    due: Counted,
}

async fn each_kind<'a>(cx: &'a Context, db: &Reader) -> Result<Vec<OfKind<'a>>> {
    let mut all = Vec::new();
    for kind in cx.kinds.warm() {
        let days = db.setting(kind.days, None).await?;
        let due = match days.and_then(|days| before(cx, days)) {
            Some(before) => Counted::of(kind.count_due(db, before, COUNTED).await?),
            None => Counted::default(),
        };
        all.push(OfKind { kind, days, due });
    }
    Ok(all)
}

async fn needed(db: &Reader, kinds: &[OfKind<'_>]) -> Result<i64> {
    let mut needed = 0_i64;
    for one in kinds {
        needed = needed.saturating_add(weight(db, one.kind.kind, one.due).await?);
    }
    Ok(needed.saturating_mul(2))
}

/// What is lacking for any to be moved.
fn lacks(set: &Set, needed: i64, left: Option<i64>) -> Vec<Lacks> {
    let hours = set.hours.is_none().then(|| Lacks::of("hours_not_set"));
    let room = match left {
        None => Some(Lacks::of("room_unknown")),
        Some(left) if left < needed => Some(Lacks {
            code: "room_too_small".to_owned(),
            needed: Some(needed),
            left: Some(left),
        }),
        Some(_) => None,
    };
    hours.into_iter().chain(room).collect()
}

/// What was done in a round: put aside, and brought back.
#[derive(Default)]
struct Did(BTreeMap<String, (i64, i64)>);

/// Puts aside what is old enough and brings back what is not any more, some at a time, for as long as it is to. What is set is
/// looked at anew before each of them.
async fn moves(due: Due) -> Result<()> {
    let cx = due.context();
    let mut did = Did::default();
    let went = go(cx, &due, &mut did).await;
    for (kind, moved) in did.0 {
        said(cx, ROUND, &kind, moved).await?;
    }
    went
}

/// One line in the audit for all of a kind that one round moved.
async fn said(cx: &Context, round: &'static str, of: &str, (away, back): (i64, i64)) -> Result<()> {
    for (action, n) in [("old.put_away", away), ("old.come_back", back)] {
        if n > 0 {
            let mut event = Event::new(action, Outcome::Done);
            event.detail = Some(json!({"of": of, "n": n}));
            cx.recorded(&Caller::system(round), event).await?;
        }
    }
    Ok(())
}

async fn go(cx: &Context, due: &Due, did: &mut Did) -> Result<()> {
    let began = Instant::now();
    let mut goes_on: BTreeMap<&'static str, (Timestamp, Uuid)> = BTreeMap::new();
    let mut through: BTreeSet<&'static str> = BTreeSet::new();
    let mut held: BTreeMap<&'static str, BTreeMap<String, i64>> = BTreeMap::new();
    let mut wrong = None;
    let needed = {
        let db = due.read().await?;
        match Set::read(&db).await?.on {
            true => needed(&db, &each_kind(cx, &db).await?).await?,
            false => 0,
        }
    };
    while began.elapsed() < AT_MOST {
        let db = due.read().await?;
        let set = Set::read(&db).await?;
        let have_old = db.have_old().await?;
        if set.returns.is_some() {
            if set.on {
                drop(db);
                due.transaction(async |tx: Tx| end_returning(&tx).await)
                    .await?;
                continue;
            }
            let mut any = false;
            for of in have_old {
                let ids = db.next_to_come_back(&of, None).await?;
                any |= !ids.is_empty();
                come_back(due, &of, ids, did).await?;
            }
            if any {
                continue;
            }
            drop(db);
            if cx
                .write
                .get()
                .await?
                .query_one("SELECT roka.warm_unmake()", &[])
                .await?
                .try_get(0)?
            {
                due.transaction(async |tx: Tx| end_returning(&tx).await)
                    .await?;
            }
            break;
        }
        let room = left(cx, &db, set.most).await?;
        let needed = needed.min(if did.0.is_empty() { needed } else { SPARE });
        if !set.on || !set.is_time(time_of_day(cx)) || !lacks(&set, needed, room).is_empty() {
            break;
        }
        let mut any = false;
        for kind in cx.kinds.warm() {
            let Some(before) = db
                .setting(kind.days, None)
                .await?
                .and_then(|days| before(cx, days))
            else {
                continue;
            };
            for of in have_old.iter().filter(|of| of.kind == kind.kind) {
                let ids = db.next_to_come_back(of, Some(before)).await?;
                any |= !ids.is_empty();
                come_back(due, of, ids, did).await?;
            }
            if through.contains(kind.kind) {
                continue;
            }
            let page = Before {
                at: before,
                after: goes_on.get(kind.kind).copied(),
            };
            let done = match kind.put_away(cx, page).await {
                Ok(done) => done,
                Err(error) if error.is_database_away() || error.is_out_of_room() => {
                    return Err(error);
                }
                Err(error) => {
                    through.insert(kind.kind);
                    wrong = wrong.or(Some(error));
                    continue;
                }
            };
            did.0.entry(kind.kind.to_owned()).or_default().0 += done.moved;
            let its = held.entry(kind.kind).or_default();
            for (table, n) in done.held {
                *its.entry(table).or_default() += n;
            }
            match done.after {
                Some(after) => {
                    goes_on.insert(kind.kind, after);
                    any = true;
                }
                None => {
                    through.insert(kind.kind);
                }
            }
        }
        if !any {
            let now = cx.now();
            let held = serde_json::to_value(&held)?;
            due.transaction(async |tx: Tx| {
                let sql = "UPDATE roka.old_state SET held = $1, looked_at = $2";
                tx.execute(sql, &[&held, &now]).await
            })
            .await?;
            break;
        }
    }
    wrong.map_or(Ok(()), Err)
}

async fn end_returning(tx: &Tx) -> Result<()> {
    let sql = "UPDATE roka.old_state SET all_back_at = NULL, all_back_by = NULL";
    tx.execute(sql, &[]).await.map(drop)
}

async fn come_back(due: &Due, of: &HasOld, ids: Vec<Uuid>, did: &mut Did) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let work = |tx: Tx| {
        let (kind, ids) = (of.kind.clone(), ids.clone());
        async move { tx.bring_back(&kind, ids, false).await }
    };
    let back = due.transaction(work).await?;
    did.0.entry(of.kind.clone()).or_default().1 += back;
    Ok(())
}

/// How it stands with what is old.
#[derive(Serialize, Schema)]
#[schema(name = "OldSeen")]
struct Seen {
    on: bool,
    hours: Option<Stretch>,
    /// It is on, nothing is lacking, and it is one of its hours.
    moves: bool,
    /// While something is, no record is moved; `files_not_set` and `files_away` are only of files.
    lacks: Vec<Lacks>,
    /// So many files are in the second place.
    files_there: i64,
    /// Bytes left for the database, as far as it is seen or said.
    left: Option<i64>,
    /// All of it is coming back.
    returns: Option<Returns>,
    /// How many bytes all that is old needs to come back.
    back_needs: i64,
    kinds: Vec<KindSeen>,
    /// When all were last looked through.
    looked_at: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
#[schema(name = "OldKind")]
struct KindSeen {
    kind: String,
    /// The setting that says after how many days; none: the program does not put any of it aside any more.
    setting: Option<String>,
    days: Option<i64>,
    lacks: Vec<Lacks>,
    hot: Counted,
    warm: Counted,
    /// Old enough, and not yet put aside.
    due: Counted,
    /// How many of those something else still points to, as they were last looked through.
    held: Vec<HeldSeen>,
}

#[derive(Serialize, Schema)]
#[schema(name = "OldHeld")]
struct HeldSeen {
    /// The table of what points to them.
    by: String,
    n: i64,
}

async fn count_hot(db: &Reader, table: &str) -> Result<Counted> {
    Ok(Counted::of(db.count_not_old(table, COUNTED).await?))
}

async fn stands(db: Reader) -> Result<Json<Seen>> {
    db.require_everywhere(MANAGE_OLD)?;
    let cx = db.context().clone();
    let (set, state) = (Set::read(&db).await?, state(&db).await?);
    let (each, have_old) = (each_kind(&cx, &db).await?, db.have_old().await?);
    let left = left(&cx, &db, set.most).await?;
    let mut lacks = match set.on {
        true => lacks(&set, needed(&db, &each).await?, left),
        false => Vec::new(),
    };
    let moves = set.on && lacks.is_empty() && set.is_time(time_of_day(&cx));
    let (files_there, files_lack) = files_stand(&cx, &set, &state).await?;
    lacks.extend(files_lack.map(Lacks::of));
    let mut kinds = Vec::new();
    for one in &each {
        let old = have_old.iter().find(|of| of.kind == one.kind.kind);
        let held = state.held.get(one.kind.kind).and_then(Value::as_object);
        let held = held.into_iter().flatten().map(|(by, n)| HeldSeen {
            by: by.clone(),
            n: n.as_i64().unwrap_or_default(),
        });
        kinds.push(KindSeen {
            kind: one.kind.kind.to_owned(),
            setting: Some(one.kind.days.name.to_owned()),
            days: one.days,
            lacks: one
                .days
                .is_none()
                .then(|| Lacks::of("days_not_set"))
                .into_iter()
                .collect(),
            hot: count_hot(&db, one.kind.table).await?,
            warm: count_warm(&db, old).await?,
            due: one.due,
            held: held.collect(),
        });
    }
    for of in have_old
        .iter()
        .filter(|of| !each.iter().any(|one| one.kind.kind == of.kind))
    {
        kinds.push(KindSeen {
            kind: of.kind.clone(),
            setting: None,
            days: None,
            lacks: Vec::new(),
            hot: count_hot(&db, &of.beside).await?,
            warm: count_warm(&db, Some(of)).await?,
            due: Counted::default(),
            held: Vec::new(),
        });
    }
    Ok(Json(Seen {
        on: set.on,
        hours: set.hours,
        moves,
        lacks,
        files_there,
        left,
        returns: set.returns,
        back_needs: back_needs(&db).await?,
        kinds,
        looked_at: state.looked_at,
    }))
}

/// How many files are in the second place, and what that lacks.
#[cfg(feature = "files")]
async fn files_stand(
    cx: &Context,
    set: &Set,
    state: &State,
) -> Result<(i64, Option<&'static str>)> {
    let stands = roka_files::cold::stands(cx).await?;
    let lacks = match (stands.is_set, state.files_away) {
        (true, true) => Some("files_away"),
        (true, false) => None,
        (false, _) if stands.there > 0 => Some("files_away"),
        (false, _) => set.on.then_some("files_not_set"),
    };
    Ok((stands.there, lacks))
}
#[cfg(not(feature = "files"))]
async fn files_stand(_: &Context, _: &Set, _: &State) -> Result<(i64, Option<&'static str>)> {
    Ok((0, None))
}

async fn count_warm(db: &Reader, of: Option<&HasOld>) -> Result<Counted> {
    match of {
        Some(of) => Ok(Counted::of(db.count_old(of, None, COUNTED).await?)),
        None => Ok(Counted::default()),
    }
}

/// Twice what the old takes: it is there twice until what was put aside goes.
async fn back_needs(db: &Reader) -> Result<i64> {
    let sql = "SELECT coalesce(sum(pg_total_relation_size(oid)), 0)::bigint * 2 FROM pg_class WHERE relnamespace = 'roka_warm'::regnamespace AND relkind = 'r'";
    db.scalar(sql, &[]).await
}

#[derive(Deserialize, Schema)]
struct Asked {
    /// The setting: when one kind of record is put aside, or whether any is.
    setting: String,
    /// What it would be, as JSON; none: nothing.
    value: Option<String>,
}

/// About how many records would move if a setting were another, beside those that do as it is.
#[derive(Serialize, Schema)]
#[schema(name = "OldWould")]
struct Would {
    put_away: Counted,
    come_back: Counted,
}

async fn would(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Would>> {
    db.require_everywhere(MANAGE_OLD)?;
    let cx = db.context().clone();
    let set = Set::read(&db).await?;
    let mut would = Would {
        put_away: Counted::default(),
        come_back: Counted::default(),
    };
    let does_not_fit = || refuse("setting_does_not_fit");
    if asked.setting == WARM.name {
        let on: bool = asked
            .value
            .as_deref()
            .and_then(|said| said.parse().ok())
            .ok_or_else(does_not_fit)?;
        if on && !set.on {
            for one in each_kind(&cx, &db).await? {
                would.put_away.n += one.due.n;
                would.put_away.more |= one.due.more;
            }
        }
        return Ok(Json(would));
    }
    let kind = cx.kinds.warm().find(|kind| kind.days.name == asked.setting);
    let kind = kind.ok_or_else(Refusal::not_found)?;
    let said = asked.value.as_deref().filter(|said| *said != "null");
    let days: Option<i64> = match said {
        Some(said) => Some(said.parse().map_err(|_| does_not_fit())?),
        None => None,
    };
    let fits = |days: i64| (1..=36_500).contains(&days);
    check(days.is_none_or(fits), "setting_does_not_fit")?;
    let Some(then) = days.and_then(|days| before(&cx, days)) else {
        return Ok(Json(would));
    };
    let now = match db.setting(kind.days, None).await?.filter(|_| set.on) {
        Some(days) => before(&cx, days),
        None => None,
    };
    let goes_now = match now {
        Some(now) => Counted::of(kind.count_due(&db, now, COUNTED).await?),
        None => Counted::default(),
    };
    let goes_then = Counted::of(kind.count_due(&db, then, COUNTED).await?);
    would.put_away = goes_then.without(goes_now);
    if let Some(of) = db.have_old().await?.iter().find(|of| of.kind == kind.kind) {
        would.come_back = Counted::of(db.count_old(of, Some(then), COUNTED).await?);
    }
    Ok(Json(would))
}

#[derive(Deserialize, Schema)]
#[schema(name = "OldRecord")]
struct Which {
    kind: String,
    id: Uuid,
}

/// Brings one record back, with all that is its own and what it points to: it can be worked with again.
async fn bring_back(tx: Tx, Json(which): Json<Which>) -> Result<()> {
    tx.require_everywhere(MANAGE_OLD)?;
    let kind = tx.context().kinds.get(&which.kind);
    let kind = kind.ok_or_else(Refusal::not_found)?;
    let goes = tx.context().kinds.warm().any(|one| one.kind == kind.name);
    if !goes || !(kind.sees)(Reader::clone(&tx), which.id).await? {
        return Err(Refusal::not_found().into());
    }
    let since: Option<Timestamp> = tx
        .scalar("SELECT roka.warm_since($1, $2)", &[&kind.table, &which.id])
        .await?;
    check(since.is_some(), "record_is_not_old")?;
    tx.bring_back(kind.name, vec![which.id], true).await?;
    tx.about(kind.name, which.id);
    Ok(())
}

/// Has all of it come back, some at a time from now on.
async fn bring_all_back(tx: Tx) -> Result<()> {
    tx.require_everywhere(MANAGE_OLD)?;
    let set = Set::read(&tx).await?;
    check(!set.on, "old_is_on")?;
    let needed = back_needs(&tx).await?;
    if let Some(left) = left(tx.context(), &tx, set.most).await?
        && left < needed
    {
        let mut no = Refusal::new(422, "room_too_small");
        no.values.insert("needed".to_owned(), needed.into());
        no.values.insert("left".to_owned(), left.into());
        return Err(no.into());
    }
    let sql = "UPDATE roka.old_state SET all_back_at = coalesce(all_back_at, $1), all_back_by = coalesce(all_back_by, $2)";
    tx.execute(sql, &[&tx.now(), &tx.account()?]).await?;
    let sql =
        "UPDATE roka.round SET due = least(due, $2), at = $2 WHERE name = $1 AND until IS NULL";
    tx.execute(sql, &[&ROUND, &tx.now()]).await?;
    tx.note("needs", needed);
    tx.wakes();
    Ok(())
}

async fn told(cx: &Context) -> Result<Vec<String>> {
    let action = roka_core::Action::new(ROUND);
    let db = Reader::begin(cx, Caller::system(ROUND), action).await?;
    let set = Set::read(&db).await?;
    let mut said = Vec::new();
    match files_stand(cx, &set, &state(&db).await?).await? {
        (there, Some("files_away")) => said.push(format!(
            "--   the second place of files (APP_FILES_COLD) is away, or not set any more: {there} files are read from it"
        )),
        (_, Some(_)) => said.push("--   the files of what is old stay where all are: APP_FILES_COLD is not set".to_owned()),
        (_, None) => {}
    }
    if !set.on {
        said.push("ok   what is old is not put aside".to_owned());
        return Ok(said);
    }
    let each = each_kind(cx, &db).await?;
    let left = left(cx, &db, set.most).await?;
    for one in lacks(&set, needed(&db, &each).await?, left) {
        let room = one.needed.zip(one.left);
        let room = room.map(|(needed, left)| format!(": {needed} bytes needed, {left} left"));
        said.push(format!(
            "--   what is old stays where it is: {}{}",
            one.code,
            room.unwrap_or_default()
        ));
    }
    for one in each.iter().filter(|one| one.days.is_none()) {
        said.push(format!(
            "--   nothing old of {} is put aside: {} is not set",
            one.kind.kind, one.kind.days.name
        ));
    }
    if !said.iter().any(|one| one.contains("stays where it is")) {
        said.push("ok   what is old is put aside".to_owned());
    }
    Ok(said)
}

impl crate::App {
    /// All that is put aside, with the tables of what goes with it.
    #[doc(hidden)]
    pub fn goes_warm(&self) -> roka_core::Kinds {
        let own = [
            module(),
            roka_notices::module(),
            #[cfg(feature = "hooks")]
            roka_hooks::module(),
        ];
        let mut kinds = roka_core::Kinds::default();
        for one in self.modules.iter().chain(&own).map(Module::brought) {
            one.parts.iter().for_each(|part| kinds.add_part(*part));
            one.with.iter().for_each(|with| kinds.add_with(*with));
            for it in &one.warm {
                if !kinds.warm().any(|other| other.kind == it.kind) {
                    kinds.add_warm(it.clone());
                }
            }
        }
        kinds
    }
}

/// What is put aside is written into the database, for its functions to go by: as `migrate` does it at its end.
pub(crate) async fn say(
    db: &tokio_postgres::Client,
    kinds: &roka_core::Kinds,
) -> anyhow::Result<()> {
    let links = serde_json::to_value(kinds.warm_links())?;
    db.batch_execute("SET roka.old = 'migrates'").await?;
    db.execute("SELECT roka.warm_say($1)", &[&links]).await?;
    db.batch_execute("RESET roka.old").await?;
    Ok(())
}

/// The database goes by what this program says is put aside.
pub(crate) async fn is_said(
    db: &roka_database::Connection,
    kinds: &roka_core::Kinds,
) -> anyhow::Result<()> {
    let sql = "SELECT coalesce(jsonb_agg(to_jsonb(l) - 'live' ORDER BY kind, nth), '[]') FROM roka.warm_link l WHERE live";
    let row = db.query_one(sql, &[]).await?;
    let mut there: Vec<roka_core::WarmLink> = serde_json::from_value(row.try_get(0)?)?;
    there.sort();
    ensure!(
        there == kinds.warm_links(),
        "what of this program is put aside is not what the database goes by: run migrate"
    );
    Ok(())
}
