//! When what is old is put aside, how it stands with it, and how it comes back.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::ensure;
use jiff::{SignedDuration, Timestamp, civil::Time};
use roka_core::{
    Account, AtWork, Before, Behind, Caller, Context, Due, Event, GoesCold, GoesWarm, HasOld, Id,
    MANAGE_OLD, OLD_DATA, Outcome, Reader, Refusal, Result, Round, Schema, Setting, Stretch, Tx,
    check, forget_in_blocks,
    packs::{LARGE, Packs, PacksStand, follow_packs},
    refuse, still_forgetting,
};
use roka_web::{Found, Json, Module, Query, Said, Trouble, get, post};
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
pub const COLD: Setting<bool> = Setting::new("cold.on", "Press what is older still", || false)
    .for_all()
    .in_group(OLD_DATA);
pub const AUDIT_COLD_AFTER: Setting<Option<i64>> = Setting::new(
    "audit.cold_after_days",
    "Days until what was done is pressed",
    || None,
)
.least(1)
.most(36_500)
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
const PRESSES: &str = "roka.cold";
const PACKS: &str = "roka.packs";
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
        .setting(&COLD)
        .setting(&AUDIT_COLD_AFTER)
        .warm(GoesWarm::rows(("audit", "roka.audit"), "at", &AUDIT_WARM_AFTER, "true").only_added())
        .cold(GoesCold::rows("audit", "record_id", &AUDIT_COLD_AFTER))
        .may_be_pressed("roka.audit", "it is read, and nothing is counted by it")
        .round(
            Round::every(Duration::from_mins(5), ROUND, moves)
                .at_least_every(Duration::from_hours(1)),
        )
        .round(
            Round::every(Duration::from_mins(5), PRESSES, presses)
                .at_least_every(Duration::from_hours(1)),
        )
        .round(
            Round::every(Duration::from_mins(5), PACKS, packs)
                .at_least_every(Duration::from_hours(1)),
        )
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
            post("/api/old/unpack-all", MANAGE_OLD, unpack_all)
                .named("unpack_all")
                .confirmed()
                .refuses(&[roka_core::Code::from("old_is_on"), room_too_small()]),
        ]);
    #[cfg(feature = "files")]
    let module = module.round(
        Round::every(Duration::from_mins(5), "files.cold", files_follow)
            .at_least_every(Duration::from_hours(1)),
    );
    module
}

/// The files of what is so old that it is pressed go to their second place, and come back once their records are worked with again.
#[cfg(feature = "files")]
async fn files_follow(due: Due) -> Result<()> {
    let cx = due.context();
    let mut ripe = BTreeMap::new();
    {
        let db = due.read().await?;
        let set = Set::read(&db).await?;
        if set.presses && set.returns.is_none() && set.is_time(time_of_day(cx)) {
            for kind in cx.kinds.cold() {
                let days = db.setting(kind.days, None).await?;
                if let Some(before) = days.and_then(|days| before(cx, days)) {
                    ripe.insert(kind.kind, before);
                }
            }
        }
    }
    let went = roka_files::cold::follow(cx, &ripe, Instant::now() + AT_MOST).await?;
    let sql = "UPDATE roka.old_state SET files_away = $1 WHERE files_away <> $1";
    cx.write.get().await?.execute(sql, &[&went.away]).await?;
    said(cx, "files.cold", "files", (went.there, went.back)).await
}

/// What is pressed goes to the second place in packs, once there are enough blocks and a backup has them; those there are looked after.
async fn packs(due: Due) -> Result<()> {
    let cx = due.context();
    let began = Instant::now();
    let begins = {
        let db = due.read().await?;
        let set = Set::read(&db).await?;
        let is_time = set.is_time(time_of_day(cx));
        let stays = set.returns.is_none() && set.unpacks.is_none();
        set.presses && is_time && stays && db.packs_stand().await?.copied
    };
    let begins = begins.then_some(LARGE);
    let went = follow_packs(cx, begins, || began.elapsed() < AT_MOST).await?;
    let sql = "UPDATE roka.old_state SET packs_away = $1 WHERE packs_away <> $1";
    cx.write.get().await?.execute(sql, &[&went.away]).await?;
    if went.blocks > 0 {
        let mut event = Event::new("old.move_out", Outcome::Done);
        event.detail = Some(json!({"n": went.blocks}));
        cx.recorded(&Caller::system(PACKS), event).await?;
    }
    Ok(())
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
    presses: bool,
    unpacks: Option<Returns>,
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
    unpacks_at: Option<Timestamp>,
    unpacks_by: Option<Id<Account>>,
    held: Value,
    looked_at: Option<Timestamp>,
    files_away: bool,
}

async fn state(db: &Reader) -> Result<State> {
    let sql = "SELECT all_back_at, all_back_by, unpacks_at, unpacks_by, held, looked_at, files_away FROM roka.old_state";
    db.one(sql, &[]).await
}

impl Set {
    async fn read(db: &Reader) -> Result<Self> {
        let state = state(db).await?;
        let returns = state.all_back_at.zip(state.all_back_by);
        let unpacks = state.unpacks_at.zip(state.unpacks_by);
        Ok(Self {
            on: db.setting(&WARM, None).await?,
            hours: db.setting(&HOURS, None).await?,
            most: db.setting(&DATABASE_MOST, None).await?,
            returns: returns.map(|(since, by)| Returns { since, by }),
            presses: db.setting(&COLD, None).await?,
            unpacks: unpacks.map(|(since, by)| Returns { since, by }),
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
            drop(db);
            let unpacked = due.transaction(|tx: Tx| async move { tx.unpack_one().await });
            if let Some((kind, n)) = unpacked.await? {
                did.0.entry(kind).or_default().1 += n;
                continue;
            }
            let db = due.read().await?;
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

/// Takes those who left out of what is pressed, whatever the hour and whether or not any more is pressed. Then presses what is older
/// still, a block at a time, for as long as it is to; or takes the blocks apart where that is wanted. What is set is looked at anew
/// before each round of the kinds. What is written as a table looked before is written anew at last.
async fn presses(due: Due) -> Result<()> {
    let cx = due.context();
    let began = Instant::now();
    let left = forget_in_blocks(cx, || began.elapsed() < AT_MOST).await;
    let mut did: BTreeMap<String, i64> = BTreeMap::new();
    let mut action = "old.press";
    let mut went = press(cx, &due, began, &mut did, &mut action).await;
    if went.is_ok() {
        went = shapes(cx, &due, began).await;
    }
    for (kind, n) in did {
        let mut event = Event::new(action, Outcome::Done);
        event.detail = Some(json!({"of": kind, "n": n}));
        cx.recorded(&Caller::system(PRESSES), event).await?;
    }
    left.map(drop).and(went)
}

async fn press(
    cx: &Context,
    due: &Due,
    began: Instant,
    did: &mut BTreeMap<String, i64>,
    action: &mut &'static str,
) -> Result<()> {
    let mut wrong = None;
    let mut through: BTreeSet<&'static str> = BTreeSet::new();
    while began.elapsed() < AT_MOST {
        let db = due.read().await?;
        let set = Set::read(&db).await?;
        if set.returns.is_some() {
            break;
        }
        if set.unpacks.is_some() {
            drop(db);
            *action = "old.unpack";
            let is_on = set.presses;
            let one = due.transaction(|tx: Tx| async move {
                let one = match is_on {
                    true => None,
                    false => tx.unpack_one().await?,
                };
                if one.is_none() {
                    let sql = "UPDATE roka.old_state SET unpacks_at = NULL, unpacks_by = NULL";
                    tx.execute(sql, &[]).await?;
                }
                Ok(one)
            });
            match one.await? {
                Some((kind, n)) => *did.entry(kind).or_default() += n,
                None => break,
            }
            continue;
        }
        let room = left(cx, &db, set.most).await?;
        if !set.presses || !set.is_time(time_of_day(cx)) || !lacks(&set, SPARE, room).is_empty() {
            break;
        }
        let mut any = false;
        for kind in cx.kinds.cold() {
            let days = db.setting(kind.days, None).await?;
            let Some(before) = days.and_then(|days| before(cx, days)) else {
                continue;
            };
            if through.contains(kind.kind) {
                continue;
            }
            match press_some(cx, kind, before, began, did).await {
                Ok(true) => any = true,
                Ok(false) => {
                    through.insert(kind.kind);
                }
                Err(error) if error.is_database_away() || error.is_out_of_room() => {
                    return Err(error);
                }
                Err(error) => {
                    through.insert(kind.kind);
                    wrong = wrong.or(Some(error));
                }
            }
        }
        if !any {
            break;
        }
    }
    wrong.map_or(Ok(()), Err)
}

async fn shapes(cx: &Context, due: &Due, began: Instant) -> Result<()> {
    while began.elapsed() < AT_MOST {
        let db = due.read().await?;
        let set = Set::read(&db).await?;
        drop(db);
        if !set.is_time(time_of_day(cx)) || Behind::Shape.write_next(cx, &[]).await?.is_none() {
            break;
        }
    }
    Ok(())
}

/// Presses the next of a kind; whether there may be more.
async fn press_some(
    cx: &Context,
    kind: &GoesCold,
    before: Timestamp,
    began: Instant,
    did: &mut BTreeMap<String, i64>,
) -> Result<bool> {
    let Some(mut next) = kind.next(cx, before).await? else {
        return Ok(false);
    };
    while began.elapsed() < AT_MOST {
        match next.press(cx).await? {
            Some(n) => *did.entry(kind.kind.to_owned()).or_default() += n,
            None => return Ok(true),
        }
    }
    Ok(false)
}

async fn end_returning(tx: &Tx) -> Result<()> {
    let sql = "UPDATE roka.old_state SET all_back_at = NULL, all_back_by = NULL, unpacks_at = NULL, unpacks_by = NULL";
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
    /// While something is, no record is moved; `files_not_set` and `files_away` are only of files, `place_away` and `backup_not_set` only of
    /// what goes to the second place in packs.
    lacks: Vec<Lacks>,
    /// So many files are in the second place.
    files_there: i64,
    /// Bytes left for the database, as far as it is seen or said.
    left: Option<i64>,
    /// All of it is coming back.
    returns: Option<Returns>,
    /// How many bytes all that is old needs to come back.
    back_needs: i64,
    /// What is older still is pressed (`cold.on`).
    presses: bool,
    /// All that is pressed is coming out of its blocks.
    unpacks: Option<Returns>,
    /// How many bytes all that is pressed needs to come out.
    unpack_needs: i64,
    /// Those who left and are still to be taken out of what is pressed; nobody sees them there.
    leaving: Leaving,
    packs: PacksSeen,
    kinds: Vec<KindSeen>,
    /// When all were last looked through.
    looked_at: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
#[schema(name = "OldLeaving")]
struct Leaving {
    people: i64,
    /// So many blocks are still to be looked through.
    blocks: i64,
}
impl Leaving {
    async fn read(db: &Reader) -> Result<Self> {
        let (people, blocks) = still_forgetting(db).await?;
        let blocks = blocks + db.packs_stand().await?.clears;
        Ok(Self { people, blocks })
    }
}

/// What of what is pressed lies in the second place.
#[derive(Serialize, Schema)]
#[schema(name = "OldPacks")]
struct PacksSeen {
    n: i64,
    /// In bytes.
    size: i64,
    /// So many are missing there, or are not what they were.
    wrong: i64,
}

fn packs_lack(cx: &Context, set: &Set, stands: &PacksStand) -> Option<&'static str> {
    let is_set = cx.shared::<Packs>().is_ok();
    if stands.away || !is_set && stands.packs > 0 {
        return Some("place_away");
    }
    (is_set && set.presses && !stands.copied).then_some("backup_not_set")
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
    /// How it stands with pressing them; none: they never are, or the program does not any more.
    pressed: Option<PressedSeen>,
    cold: Counted,
}

#[derive(Serialize, Schema)]
#[schema(name = "OldPressed")]
struct PressedSeen {
    /// The setting that says after how many days.
    setting: String,
    days: Option<i64>,
    lacks: Vec<Lacks>,
    /// Old enough, and not yet pressed.
    due: Counted,
    /// So many are not: what came out of a block was not what went in.
    stay: i64,
}

async fn pressed(cx: &Context, db: &Reader, kind: &str) -> Result<(Option<PressedSeen>, Counted)> {
    let (there, stay) = db.count_pressed(kind).await?;
    let Some(cold) = cx.kinds.cold().find(|one| one.kind == kind) else {
        return Ok((None, Counted::of(there)));
    };
    let days = db.setting(cold.days, None).await?;
    let due = match days.and_then(|days| before(cx, days)) {
        Some(before) if cx.kinds.has_pressed(kind) => {
            Counted::of(cold.count_due(db, before, COUNTED).await?)
        }
        _ => Counted::default(),
    };
    let lacks = days.is_none().then(|| Lacks::of("cold_days_not_set"));
    let seen = PressedSeen {
        setting: cold.days.name.to_owned(),
        days,
        lacks: lacks.into_iter().collect(),
        due,
        stay,
    };
    Ok((Some(seen), Counted::of(there)))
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
        false if set.presses => lacks(&set, SPARE, left),
        false => Vec::new(),
    };
    let moves = set.on && lacks.is_empty() && set.is_time(time_of_day(&cx));
    let (files_there, files_lack) = files_stand(&cx, &set, &state).await?;
    let packs = db.packs_stand().await?;
    lacks.extend(files_lack.map(Lacks::of));
    lacks.extend(packs_lack(&cx, &set, &packs).map(Lacks::of));
    let mut kinds = Vec::new();
    for one in &each {
        let old = have_old.iter().find(|of| of.kind == one.kind.kind);
        let held = state.held.get(one.kind.kind).and_then(Value::as_object);
        let held = held.into_iter().flatten().map(|(by, n)| HeldSeen {
            by: by.clone(),
            n: n.as_i64().unwrap_or_default(),
        });
        let (pressed, cold) = pressed(&cx, &db, one.kind.kind).await?;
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
            pressed,
            cold,
        });
    }
    for of in have_old
        .iter()
        .filter(|of| !each.iter().any(|one| one.kind.kind == of.kind))
    {
        let (pressed, cold) = pressed(&cx, &db, &of.kind).await?;
        kinds.push(KindSeen {
            kind: of.kind.clone(),
            setting: None,
            days: None,
            lacks: Vec::new(),
            hot: count_hot(&db, &of.beside).await?,
            warm: count_warm(&db, Some(of)).await?,
            due: Counted::default(),
            held: Vec::new(),
            pressed,
            cold,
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
        presses: set.presses,
        unpacks: set.unpacks,
        unpack_needs: unpack_needs(&db).await?,
        leaving: Leaving::read(&db).await?,
        packs: PacksSeen {
            n: packs.packs,
            size: packs.size,
            wrong: packs.wrong,
        },
        kinds,
        looked_at: state.looked_at,
    }))
}

/// Whether the place answers where what is old lies for less, and all that should be there is.
pub(crate) async fn second_place(at: AtWork) -> Result<Found> {
    let cx = at.context();
    let (set, state, packs) = {
        let db = at.read().await?;
        (
            Set::read(&db).await?,
            state(&db).await?,
            db.packs_stand().await?,
        )
    };
    let (files, files_lack) = files_stand(cx, &set, &state).await?;
    let is_away =
        files_lack == Some("files_away") || packs_lack(cx, &set, &packs) == Some("place_away");
    if cx.shared::<Packs>().is_err() && !is_away {
        return Ok(Found::Nothing(Said::new("roka.watch.cold.none", json!({}))));
    }
    let away = is_away.then(|| {
        let trouble = Trouble::new("roka.watch.cold.away").which("away");
        trouble.once_it_lasts(Duration::from_mins(5))
    });
    let wrong = (packs.wrong > 0).then(|| {
        let trouble = Trouble::new("roka.watch.cold.wrong").which("wrong");
        trouble.with(json!({"n": packs.wrong}))
    });
    let now = Said::new(
        "roka.watch.cold.now",
        json!({"files": files, "packs": packs.packs}),
    );
    Ok(Found::of(
        away.into_iter().chain(wrong).collect(),
        Some(now),
    ))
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
    let warm: i64 = db.scalar(sql, &[]).await?;
    Ok(warm.saturating_add(unpack_needs(db).await?.saturating_mul(2)))
}

/// What is in blocks as it was before, with its indexes about twice as much again.
async fn unpack_needs(db: &Reader) -> Result<i64> {
    let sql = "SELECT coalesce(sum(size::bigint), 0)::bigint * 2 FROM roka_cold.block";
    db.scalar(sql, &[]).await
}

#[derive(Deserialize, Schema)]
struct Asked {
    /// The setting: when one kind of record is put aside or pressed, or whether any is.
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
    press: Counted,
}

async fn would(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Would>> {
    db.require_everywhere(MANAGE_OLD)?;
    let cx = db.context().clone();
    let set = Set::read(&db).await?;
    let mut would = Would {
        put_away: Counted::default(),
        come_back: Counted::default(),
        press: Counted::default(),
    };
    let does_not_fit = || refuse("setting_does_not_fit");
    let is_on = || -> Result<bool> {
        let said = asked.value.as_deref().and_then(|said| said.parse().ok());
        said.ok_or_else(does_not_fit)
    };
    if asked.setting == COLD.name {
        if is_on()? && !set.presses {
            for kind in cx.kinds.cold() {
                if !cx.kinds.has_pressed(kind.kind) {
                    continue;
                }
                let days = db.setting(kind.days, None).await?;
                if let Some(before) = days.and_then(|days| before(&cx, days)) {
                    let due = Counted::of(kind.count_due(&db, before, COUNTED).await?);
                    would.press.n += due.n;
                    would.press.more |= due.more;
                }
            }
        }
        return Ok(Json(would));
    }
    if asked.setting == WARM.name {
        let on = is_on()?;
        if on && !set.on {
            for one in each_kind(&cx, &db).await? {
                would.put_away.n += one.due.n;
                would.put_away.more |= one.due.more;
            }
        }
        return Ok(Json(would));
    }
    let warm = cx.kinds.warm().find(|kind| kind.days.name == asked.setting);
    let cold = cx.kinds.cold();
    let cold: Vec<&GoesCold> = cold.filter(|one| one.days.name == asked.setting).collect();
    if warm.is_none() && cold.is_empty() {
        return Err(Refusal::not_found().into());
    }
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
    for one in cold {
        if !cx.kinds.has_pressed(one.kind) {
            continue;
        }
        let now = db.setting(one.days, None).await?.filter(|_| set.presses);
        let goes_now = match now.and_then(|days| before(&cx, days)) {
            Some(now) => Counted::of(one.count_due(&db, now, COUNTED).await?),
            None => Counted::default(),
        };
        let more = Counted::of(one.count_due(&db, then, COUNTED).await?).without(goes_now);
        would.press.n += more.n;
        would.press.more |= more.more;
    }
    let Some(kind) = warm else {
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
    if !goes {
        return Err(Refusal::not_found().into());
    }
    if !(kind.sees)(Reader::clone(&tx), which.id).await? {
        return Err(Refusal::unseen(kind.name, [which.id]).into());
    }
    let since: Option<Timestamp> = tx
        .scalar("SELECT roka.warm_since($1, $2)", &[&kind.table, &which.id])
        .await?;
    check(since.is_some(), "record_is_not_old")?;
    tx.bring_back(kind.name, vec![which.id], true).await?;
    tx.about(kind.name, which.id);
    Ok(())
}

/// Refuses where there is no room for as much as that.
async fn has_room(tx: &Tx, set: &Set, needed: i64) -> Result<()> {
    if let Some(left) = left(tx.context(), tx, set.most).await?
        && left < needed
    {
        let mut no = Refusal::new(422, "room_too_small");
        no.values.insert("needed".to_owned(), needed.into());
        no.values.insert("left".to_owned(), left.into());
        return Err(no.into());
    }
    Ok(())
}

/// Has a round begin at once, and not wait for its turn.
async fn begins(tx: &Tx, round: &str) -> Result<()> {
    let sql = "UPDATE roka.round SET due = least(due, $2), at = $2, turn = roka.outside_turn() WHERE name = $1 AND until IS NULL";
    tx.execute(sql, &[&round, &tx.now()]).await?;
    tx.wakes();
    Ok(())
}

/// Has all that is pressed come out of its blocks, some at a time from now on: it is put aside as before.
async fn unpack_all(tx: Tx) -> Result<()> {
    tx.require_everywhere(MANAGE_OLD)?;
    let set = Set::read(&tx).await?;
    check(!set.presses, "old_is_on")?;
    let needed = unpack_needs(&tx).await?;
    has_room(&tx, &set, needed).await?;
    let sql = "UPDATE roka.old_state SET unpacks_at = coalesce(unpacks_at, $1), unpacks_by = coalesce(unpacks_by, $2)";
    tx.execute(sql, &[&tx.now(), &tx.account()?]).await?;
    tx.note("needs", needed);
    begins(&tx, PRESSES).await
}

/// Has all of it come back, some at a time from now on.
async fn bring_all_back(tx: Tx) -> Result<()> {
    tx.require_everywhere(MANAGE_OLD)?;
    let set = Set::read(&tx).await?;
    check(!set.on && !set.presses, "old_is_on")?;
    let needed = back_needs(&tx).await?;
    has_room(&tx, &set, needed).await?;
    let sql = "UPDATE roka.old_state SET all_back_at = coalesce(all_back_at, $1), all_back_by = coalesce(all_back_by, $2)";
    tx.execute(sql, &[&tx.now(), &tx.account()?]).await?;
    tx.note("needs", needed);
    begins(&tx, ROUND).await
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
    let leaving = Leaving::read(&db).await?;
    if leaving.people > 0 || leaving.blocks > 0 {
        said.push(format!(
            "--   {} who left are still to be taken out of what is pressed, where nobody sees them: {} blocks to look through",
            leaving.people, leaving.blocks
        ));
    }
    let packs = db.packs_stand().await?;
    match packs_lack(cx, &set, &packs) {
        Some("place_away") => said.push(format!(
            "--   the second place (APP_FILES_COLD) is away, or not set any more: {} packs of what is pressed are read from it",
            packs.packs
        )),
        Some(_) => said.push(
            "--   nothing pressed goes to the second place: no backup was made that has it".to_owned(),
        ),
        None => {}
    }
    if packs.wrong > 0 {
        said.push(format!(
            "--   {} packs of what is pressed are missing in the second place, or not what they were: a backup has them",
            packs.wrong
        ));
    }
    if packs.unknown > 0 {
        said.push(format!(
            "--   {} packs in the second place are not known to this database: it was put back to an earlier day, or they are another's; none is taken away",
            packs.unknown
        ));
    }
    said.extend(told_of_pressing(cx, &db, &set).await?);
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

async fn told_of_pressing(cx: &Context, db: &Reader, set: &Set) -> Result<Vec<String>> {
    if !set.presses {
        return Ok(Vec::new());
    }
    let mut said = Vec::new();
    for one in lacks(set, SPARE, left(cx, db, set.most).await?) {
        said.push(format!("--   nothing is pressed: {}", one.code));
    }
    for one in cx.kinds.cold() {
        if db.setting(one.days, None).await?.is_none() {
            let (kind, days) = (one.kind, one.days.name);
            said.push(format!(
                "--   nothing old of {kind} is pressed: {days} is not set"
            ));
        }
    }
    if said.is_empty() {
        said.push("ok   what is older still is pressed".to_owned());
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
            one.cold.iter().for_each(|it| kinds.add_cold(*it));
            one.pressed.iter().for_each(|it| kinds.add_pressed(*it));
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
    let sql = "SELECT named, why FROM roka.cold_wrong() ORDER BY 1, 2";
    let mut wrong = Vec::new();
    for row in db.query(sql, &[]).await? {
        let (table, why): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        wrong.push(format!("{table} cannot be pressed: {why}"));
    }
    ensure!(wrong.is_empty(), "{}", wrong.join("; "));
    Ok(())
}
