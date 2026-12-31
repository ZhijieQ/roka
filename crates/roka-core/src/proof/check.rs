use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use super::{
    ALWAYS, ChainKey, Period, SUBJECT,
    join::{Asked, Body, Broken, Entry, SECTION, Section, chained, join, joined, lost_before},
    keys, kinds,
    marks::{COLUMNS, Erased, Line, key_of},
    outside,
};
use crate::{Account, Action, Caller, Choice, Context, Id, Reader, Record, Result, Tx};

pub const CHECKS: &str = "audit.check";
const ROWS_AT_ONCE: i64 = 5000;
const SECTIONS_AT_ONCE: usize = 500;
const ADDED_AT_ONCE: i64 = 500;
const KEPT_AT_ONCE: usize = 200;
const OLD_IN: i64 = 30;
const FAULTY_AGAIN: i64 = 50;
const EACH: SignedDuration = SignedDuration::from_hours(24);
const AT_MOST: Duration = Duration::from_mins(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Choice)]
pub enum Wrong {
    Gone,
    Altered,
    Added,
    SectionGone,
    SectionAltered,
    Choice,
}

#[derive(Clone, Debug, Record)]
pub struct Faulty {
    pub id: Uuid,
    pub fault: Wrong,
    pub n: i64,
    pub entry: Option<Uuid>,
    pub at: Option<Timestamp>,
    pub action: Option<String>,
    pub kind: Option<String>,
    pub record_id: Option<Uuid>,
    pub account_id: Option<Id<Account>>,
    pub acting_id: Option<Id<Account>>,
    pub found_at: Timestamp,
    pub seen_at: Option<Timestamp>,
    pub seen_by: Option<Id<Account>>,
    pub seen_why: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Fault {
    fault: Wrong,
    n: i64,
    entry: Option<Uuid>,
    at: Option<Timestamp>,
    action: Option<String>,
    kind: Option<String>,
    record_id: Option<Uuid>,
    account_id: Option<Uuid>,
    acting_id: Option<Uuid>,
}

fn made_at(id: Uuid) -> Option<Timestamp> {
    let millis = i64::try_from(id.as_u128() >> 80).ok()?;
    Timestamp::from_millisecond(millis).ok()
}

impl Fault {
    pub(super) fn section(fault: Wrong, n: i64, at: Timestamp) -> Self {
        Self {
            fault,
            n,
            entry: None,
            at: Some(at),
            action: None,
            kind: None,
            record_id: None,
            account_id: None,
            acting_id: None,
        }
    }
    pub(super) fn choice(body: &Body) -> Self {
        Self {
            kind: Some(body.altered.join(",")),
            ..Self::section(Wrong::Choice, body.n, body.at)
        }
    }
    fn gone(n: i64, entry: &Entry) -> Self {
        Self {
            fault: Wrong::Gone,
            n,
            entry: Some(entry.id),
            at: made_at(entry.id),
            action: entry.action.clone(),
            kind: entry.kind.clone(),
            record_id: entry.record_id,
            account_id: entry.account_id,
            acting_id: entry.acting_id,
        }
    }
    fn line(fault: Wrong, n: i64, line: &Line, entry: Option<&Entry>) -> Self {
        let said = entry.filter(|entry| entry.action.is_some());
        Self {
            fault,
            n,
            entry: Some(line.id),
            at: made_at(line.id),
            action: said.map_or_else(|| Some(line.action.clone()), |e| e.action.clone()),
            kind: said.map_or_else(|| line.kind.clone(), |e| e.kind.clone()),
            record_id: said.map_or(line.record_id, |e| e.record_id),
            account_id: said.map_or(line.account_id, |e| e.account_id),
            acting_id: said.map_or(line.acting_id, |e| e.acting_id),
        }
    }

    pub(super) async fn keep(tx: &Tx, all: &[Self]) -> Result<()> {
        let sql = "INSERT INTO roka.audit_fault (id, fault, n, entry, at, action, kind, record_id, account_id, acting_id, found_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT (fault, n, entry) DO NOTHING";
        for one in all {
            tx.execute_of(
                sql,
                &[
                    &roka_values::made(tx.now()),
                    &one.fault,
                    &one.n,
                    &one.entry,
                    &one.at,
                    &one.action,
                    &one.kind,
                    &one.record_id,
                    &one.account_id,
                    &one.acting_id,
                    &tx.now(),
                ],
            )
            .await?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Looked {
    sections: i64,
    rows: i64,
    faults: Vec<Fault>,
    from: i64,
    to: i64,
    until: Option<Timestamp>,
}

#[derive(Record)]
struct Weight {
    n: i64,
    rows: i32,
}

async fn some_from(db: &Reader, from: i64, to: i64) -> Result<Option<i64>> {
    let sql =
        "SELECT n, rows FROM roka.audit_section WHERE n BETWEEN $1 AND $2 ORDER BY n LIMIT $3";
    let most = i64::try_from(SECTIONS_AT_ONCE).unwrap_or(i64::MAX);
    let all: Vec<Weight> = db.all_of(sql, &[&from, &to, &most]).await?;
    let mut rows = 0;
    let mut last = None;
    for one in all {
        rows += i64::from(one.rows);
        if last.is_some() && rows > ROWS_AT_ONCE {
            break;
        }
        last = Some(one.n);
    }
    Ok(last)
}

async fn look(cx: &Context, from: i64, to: i64) -> Result<Looked> {
    let db = Reader::begin(cx, Caller::system(CHECKS), Action::new(CHECKS)).await?;
    let keys = keys(&db).await?;
    let sql = format!("{SECTION} WHERE n < $1 ORDER BY n DESC LIMIT 1");
    let before: Option<Section> = db.maybe_of(&sql, &[&from]).await?;
    let sql = format!("{SECTION} WHERE n BETWEEN $1 AND $2 ORDER BY n");
    let all: Vec<Section> = db.all_of(&sql, &[&from, &to]).await?;
    let mut looked = Looked {
        sections: i64::try_from(all.len()).unwrap_or(i64::MAX),
        from: before.as_ref().map_or(1, |one| one.n + 1),
        to,
        until: all.last().map(|one| one.at),
        ..Looked::default()
    };
    let mut bodies = Vec::new();
    let mut last = before.as_ref();
    for one in &all {
        let expected = last.map_or(1, |last| last.n + 1);
        let follows = one.n == expected;
        if !follows {
            looked
                .faults
                .push(Fault::section(Wrong::SectionGone, expected, one.at));
        }
        let read = one.read().and_then(|body| {
            chained(last.filter(|_| follows), one, &body)?;
            Ok(body)
        });
        match read {
            Ok(body) if one.is_signed(&keys) => {
                if body.after.as_ref().is_some_and(|a| a.why == Broken::Lost) {
                    let lost = Fault::section(Wrong::SectionGone, one.n, one.at);
                    looked.faults.push(lost);
                }
                if !body.altered.is_empty() {
                    looked.faults.push(Fault::choice(&body));
                }
                bodies.push(body);
            }
            _ => looked
                .faults
                .push(Fault::section(Wrong::SectionAltered, one.n, one.at)),
        }
        last = Some(one);
    }
    let whole = (before.as_ref().map(|one| one.at), looked.until);
    look_at_rows(&db, &keys, &bodies, &all, whole, &mut looked).await?;
    drop(db);
    if let Some(n) = differs_outside(cx, &all).await? {
        let one = all.iter().find(|one| one.n == n).map(|one| one.at);
        let is_known = |f: &Fault| f.fault == Wrong::SectionAltered && f.n == n;
        if let Some(at) = one.filter(|_| !looked.faults.iter().any(is_known)) {
            looked
                .faults
                .push(Fault::section(Wrong::SectionAltered, n, at));
        }
    }
    Ok(looked)
}

async fn look_at_rows(
    db: &Reader,
    keys: &BTreeMap<i32, Arc<ChainKey>>,
    bodies: &[Body],
    all: &[Section],
    (since, until): (Option<Timestamp>, Option<Timestamp>),
    looked: &mut Looked,
) -> Result<()> {
    let ids: Vec<Uuid> = bodies
        .iter()
        .flat_map(|one| one.rows.iter().map(|row| row.id))
        .collect();
    looked.rows += i64::try_from(ids.len()).unwrap_or(i64::MAX);
    let Some(until) = until else { return Ok(()) };
    let periods: &[Period] = bodies.last().map_or(&[], |one| &one.periods);
    let first = periods.iter().map(|one| one.since).min();
    let low = since.or(first).unwrap_or(until);
    let (low, high) = (roka_values::least(low), roka_values::least(until));
    let least = ids.iter().min().map_or(low, |id| low.min(*id));
    let most = ids.iter().max().map_or(high, |id| high.max(*id));
    db.undo_between("audit", least, most).await?;

    let sql = format!("SELECT {COLUMNS} FROM roka.audit a WHERE a.id = ANY ($1)");
    let lines: Vec<Line> = db.all_of(&sql, &[&ids]).await?;
    let known = Known::of(db, &lines).await?;
    let right = |line: &Line| known.is_right(line, keys);
    let by_id: HashMap<Uuid, &Line> = lines.iter().map(|line| (line.id, line)).collect();
    for one in bodies {
        for entry in &one.rows {
            match by_id.get(&entry.id) {
                None => looked.faults.push(Fault::gone(one.n, entry)),
                Some(line) => {
                    if line.mark.as_ref() != Some(&entry.mark) || !right(line) {
                        let fault = Fault::line(Wrong::Altered, one.n, line, Some(entry));
                        looked.faults.push(fault);
                    }
                }
            }
        }
    }

    let (whats, froms, tos): (Vec<&str>, Vec<Uuid>, Vec<Uuid>) = periods
        .iter()
        .map(|one| {
            let to = one.until.map_or_else(Uuid::max, roka_values::least);
            (one.what.as_str(), roka_values::least(one.since), to)
        })
        .collect();
    let kinds: Vec<&str> = kinds(&db.context().kinds).collect();
    let always = first.map_or_else(Uuid::max, roka_values::least);
    let sql = format!(
        "SELECT {COLUMNS} FROM roka.audit a WHERE a.id >= $1 AND a.id < $2 AND a.id <> ALL ($3) AND (a.mark IS NOT NULL OR (a.action = ANY ($4) AND a.id >= $5)
           OR EXISTS (SELECT FROM unnest($6::text[], $7::uuid[], $8::uuid[]) AS p (what, since, until) WHERE p.what = {SUBJECT} AND a.id >= p.since AND a.id < p.until))
         AND a.id > $9 ORDER BY a.id LIMIT $10"
    );
    let mut after = Uuid::nil();
    loop {
        let some: Vec<Line> = db
            .all_of(
                &sql,
                &[
                    &low,
                    &high,
                    &ids,
                    &ALWAYS.as_slice(),
                    &always,
                    &whats,
                    &froms,
                    &tos,
                    &after,
                    &ADDED_AT_ONCE,
                    &kinds,
                ],
            )
            .await?;
        let known = Known::of(db, &some).await?;
        for line in &some {
            if known.is_right(line, keys) {
                continue;
            }
            let of = all.iter().find(|one| roka_values::least(one.at) > line.id);
            let n = of.map_or(looked.to, |one| one.n);
            looked.faults.push(Fault::line(Wrong::Added, n, line, None));
        }
        match some.last() {
            Some(last) if some.len() as i64 == ADDED_AT_ONCE => after = last.id,
            _ => return Ok(()),
        }
    }
}

pub(super) struct Known {
    gone: HashSet<Uuid>,
    erased: HashMap<Uuid, Erased>,
}

impl Known {
    pub(super) async fn of(db: &Reader, lines: &[Line]) -> Result<Self> {
        Ok(Self {
            gone: gone_of(db, lines).await?,
            erased: erased_of(db, lines).await?,
        })
    }
    pub(super) fn erased(&self, id: Uuid) -> Option<&Erased> {
        self.erased.get(&id)
    }
    pub(super) fn is_right(&self, line: &Line, keys: &BTreeMap<i32, Arc<ChainKey>>) -> bool {
        let key_of = |mark: &[u8]| keys.get(&key_of(mark)?);
        let Some((mark, key)) = line.mark.as_deref().and_then(|it| Some((it, key_of(it)?))) else {
            return false;
        };
        let left = self.erased(line.id);
        left.is_none_or(|it| key_of(&it.signed).is_some_and(|key| it.is_signed(key, mark)))
            && line.is_as_written(key, |id| self.gone.contains(&id), left)
    }
}

async fn erased_of(db: &Reader, lines: &[Line]) -> Result<HashMap<Uuid, Erased>> {
    let bare = lines.iter().filter(|line| line.salt_rest.is_none());
    let ids: Vec<Uuid> = bare.map(|line| line.id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "SELECT {} FROM roka.audit_erased WHERE id = ANY ($1)",
        Erased::COLUMNS
    );
    let all: Vec<Erased> = db.all_of(&sql, &[&ids]).await?;
    Ok(all.into_iter().map(|one| (one.id, one)).collect())
}

async fn gone_of(db: &Reader, lines: &[Line]) -> Result<HashSet<Uuid>> {
    let bare = lines.iter().filter(|line| line.salt_whence.is_none());
    let whose: BTreeSet<Uuid> = bare.filter_map(|line| line.account_id).collect();
    if whose.is_empty() {
        return Ok(HashSet::new());
    }
    let whose: Vec<Uuid> = whose.into_iter().collect();
    let sql = "SELECT DISTINCT account_id FROM roka.removal WHERE what = 'account' AND account_id = ANY ($1)";
    let rows = db.rows_of(sql, &[&whose]).await?;
    rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
}

async fn differs_outside(cx: &Context, all: &[Section]) -> Result<Option<i64>> {
    let Some(place) = outside::place(cx) else {
        return Ok(None);
    };
    let sent = all.iter().rev().filter(|one| one.sent_at.is_some());
    let mut first = None;
    for one in sent {
        let Some(there) = place.0.read(cx, &one.name()).await? else {
            continue;
        };
        if there == one.copy()? {
            break;
        }
        first = Some(one.n);
    }
    Ok(first)
}

async fn keep(cx: &Context, looked: &Looked) -> Result<()> {
    let caller = Caller::system(CHECKS);
    let action = Action {
        audited: false,
        ..Action::new(CHECKS)
    };
    let faults: Vec<Fault> = looked.faults.iter().take(KEPT_AT_ONCE).cloned().collect();
    let (from, to) = (looked.from, looked.to);
    cx.transaction(&caller, &action, move |tx| {
        let faults = faults.clone();
        async move {
            let names: Vec<Wrong> = faults.iter().map(|one| one.fault).collect();
            let ns: Vec<i64> = faults.iter().map(|one| one.n).collect();
            let entries: Vec<Option<Uuid>> = faults.iter().map(|one| one.entry).collect();
            let sql = "DELETE FROM roka.audit_fault f WHERE f.n BETWEEN $1 AND $2 AND f.seen_at IS NULL
                 AND NOT EXISTS (SELECT FROM unnest($3::text[], $4::bigint[], $5::uuid[]) AS x (fault, n, entry) WHERE x.fault = f.fault AND x.n = f.n AND x.entry IS NOT DISTINCT FROM f.entry)";
            tx.execute_of(sql, &[&from, &to, &names, &ns, &entries]).await?;
            Fault::keep(&tx, &faults).await
        }
    })
    .await?;
    Ok(())
}

#[derive(Clone, Debug, Default, Record)]
struct At {
    upto: i64,
    aim: i64,
    turn: i64,
    turn_left: i64,
    digest: Option<Vec<u8>>,
    begun_at: Option<Timestamp>,
    ended_at: Option<Timestamp>,
}

impl At {
    async fn keep(&self, cx: &Context) -> Result<()> {
        let sql = "INSERT INTO roka.audit_checked (upto, aim, turn, turn_left, begun_at, ended_at, digest) VALUES ($1, $2, $3, $4, $5, $6, (SELECT digest FROM roka.audit_section WHERE n = $1))
             ON CONFLICT (one) DO UPDATE SET upto = excluded.upto, aim = excluded.aim, turn = excluded.turn, turn_left = excluded.turn_left, begun_at = excluded.begun_at, ended_at = excluded.ended_at, digest = excluded.digest";
        let db = cx.write.get().await?;
        let (begun, ended) = (&self.begun_at, &self.ended_at);
        db.execute(
            sql,
            &[
                &self.upto,
                &self.aim,
                &self.turn,
                &self.turn_left,
                begun,
                ended,
            ],
        )
        .await?;
        Ok(())
    }
    fn goes_on(&self) -> bool {
        self.begun_at.is_some()
            && self
                .ended_at
                .is_none_or(|ended| Some(ended) < self.begun_at)
    }
}

async fn reader(cx: &Context) -> Result<Reader> {
    Reader::begin(cx, Caller::system(CHECKS), Action::new(CHECKS)).await
}

async fn begin(cx: &Context, mut at: At) -> Result<At> {
    let db = reader(cx).await?;
    let sql = "SELECT EXISTS (SELECT FROM roka.audit_section WHERE n = $1 AND digest = $2)";
    let is_there: bool = db.scalar_of(sql, &[&at.upto, &at.digest]).await?;
    drop(db);
    if at.digest.is_some() && !is_there {
        let asked = Asked {
            even_empty: true,
            lost: true,
            ..Asked::default()
        };
        joined(cx, asked).await?;
    }
    join(cx).await?;
    let db = reader(cx).await?;
    let last: Option<i64> = db
        .scalar_of("SELECT max(n) FROM roka.audit_section", &[])
        .await?;
    let sql = "SELECT DISTINCT n FROM roka.audit_fault WHERE seen_at IS NULL ORDER BY n LIMIT $1";
    let rows = db.rows_of(sql, &[&FAULTY_AGAIN]).await?;
    drop(db);
    for row in &rows {
        let n: i64 = row.try_get(0)?;
        let looked = look(cx, n, n).await?;
        if looked.sections > 0 {
            keep(cx, &looked).await?;
        }
    }
    at.aim = last.unwrap_or_default();
    at.upto = at.upto.min(at.aim);
    at.turn = if at.turn < at.upto { at.turn } else { 0 };
    at.turn_left = (at.upto + OLD_IN - 1) / OLD_IN;
    at.begun_at = Some(cx.now());
    at.keep(cx).await?;
    Ok(at)
}

async fn all_gone(cx: &Context) -> Result<()> {
    if cx.keys.first().is_empty() || cx.proving().is_sought_lately() {
        return Ok(());
    }
    let is_lost = lost_before(cx).await?;
    cx.proving().sought_now();
    if !is_lost {
        return Ok(());
    }
    let asked = Asked {
        even_empty: true,
        lost: true,
        ..Asked::default()
    };
    joined(cx, asked).await.map(drop)
}

pub async fn check_round(cx: &Context) -> Result<()> {
    let began = Instant::now();
    let db = reader(cx).await?;
    let sql = "SELECT coalesce(c.upto, 0) AS upto, coalesce(c.aim, 0) AS aim, coalesce(c.turn, 0) AS turn, coalesce(c.turn_left, 0) AS turn_left, c.digest, c.begun_at, c.ended_at FROM (SELECT WHERE EXISTS (SELECT FROM roka.audit_key)) k LEFT JOIN roka.audit_checked c ON true";
    let at: Option<At> = db.maybe_of(sql, &[]).await?;
    drop(db);
    let Some(mut at) = at else {
        return all_gone(cx).await;
    };
    if !at.goes_on() {
        let lately = |begun| cx.now().duration_since(begun) < EACH;
        if at.begun_at.is_some_and(lately) {
            return Ok(());
        }
        at = begin(cx, at).await?;
    }
    while began.elapsed() < AT_MOST {
        let new = at.upto < at.aim;
        if !new && at.turn_left <= 0 {
            at.ended_at = Some(cx.now());
            return at.keep(cx).await;
        }
        let from = if new { at.upto + 1 } else { at.turn + 1 };
        let to = if new {
            at.aim
        } else {
            (at.turn + at.turn_left).min(at.upto)
        };
        let db = reader(cx).await?;
        let end = some_from(&db, from, to).await?.unwrap_or(to);
        drop(db);
        let looked = look(cx, from, end).await?;
        keep(cx, &looked).await?;
        if new {
            at.upto = end;
        } else {
            at.turn_left -= end - at.turn;
            at.turn = if end >= at.upto { 0 } else { end };
        }
        at.keep(cx).await?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Agrees {
    pub sections: i64,
    pub rows: i64,
    pub until: Option<Timestamp>,
    pub wrong: i64,
}

pub async fn check_all(cx: &Context, since: Option<Timestamp>) -> Result<Agrees> {
    join(cx).await?;
    let db = reader(cx).await?;
    let sql = "SELECT min(n) FILTER (WHERE at >= $1), max(n) FROM roka.audit_section";
    let rows = db
        .rows_of(sql, &[&since.unwrap_or(Timestamp::UNIX_EPOCH)])
        .await?;
    let row = rows
        .first()
        .ok_or_else(|| anyhow::anyhow!("nothing was answered"))?;
    let (from, last): (Option<i64>, Option<i64>) = (row.try_get(0)?, row.try_get(1)?);
    drop(db);
    let mut agrees = Agrees::default();
    let (Some(mut from), Some(last)) = (from, last) else {
        return Ok(agrees);
    };
    while from <= last {
        let db = reader(cx).await?;
        let end = some_from(&db, from, last).await?.unwrap_or(last);
        drop(db);
        let looked = look(cx, from, end).await?;
        keep(cx, &looked).await?;
        agrees.sections += looked.sections;
        agrees.rows += looked.rows;
        if agrees.wrong == 0 {
            let first = looked.faults.iter().filter_map(|one| one.at).min();
            agrees.until = first.or(looked.until);
        }
        agrees.wrong += i64::try_from(looked.faults.len()).unwrap_or(i64::MAX);
        from = end + 1;
    }
    Ok(agrees)
}
