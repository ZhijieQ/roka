use std::{
    collections::BTreeMap,
    io::Read as _,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use jiff::{SignedDuration, Timestamp};
use roka_guard::print_of;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    CHOOSES, ChainKey, Period, RESTORES,
    check::{Fault, Wrong},
    key_in_use, keys,
    marks::key_of,
    outside, periods, write_period,
};
use crate::{Action, Caller, Context, Event, Outcome, Reader, Record, Result, Tx};

pub const JOINS: &str = "audit.chain";
const AT_ONCE: i64 = 5000;
const SENT_AT_ONCE: i64 = 100;
const LARGEST: u64 = 256 << 20;
const DAY: SignedDuration = SignedDuration::from_hours(24);
const AT_MOST: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Broken {
    Restored,
    Lost,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct After {
    pub chain: Uuid,
    pub n: i64,
    pub why: Broken,
}

#[derive(Clone, Debug, Record, Serialize, Deserialize)]
pub(super) struct Entry {
    pub id: Uuid,
    #[serde(with = "in_hex")]
    pub mark: Vec<u8>,
    pub action: Option<String>,
    pub kind: Option<String>,
    pub record_id: Option<Uuid>,
    pub account_id: Option<Uuid>,
    pub acting_id: Option<Uuid>,
}

mod in_hex {
    use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&hex::encode(bytes))
    }
    pub(super) fn deserialize<'d, D: Deserializer<'d>>(from: D) -> Result<Vec<u8>, D::Error> {
        hex::decode(String::deserialize(from)?).map_err(D::Error::custom)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Body {
    pub n: i64,
    pub chain: Uuid,
    pub at: Timestamp,
    pub after: Option<After>,
    pub periods: Vec<Period>,
    pub altered: Vec<String>,
    pub rows: Vec<Entry>,
}

#[derive(Clone, Debug, Record)]
pub(super) struct Section {
    pub n: i64,
    pub chain: Uuid,
    pub at: Timestamp,
    pub before: Vec<u8>,
    pub body: Vec<u8>,
    pub digest: Vec<u8>,
    pub signed: Vec<u8>,
    pub sent_at: Option<Timestamp>,
    pub refused: bool,
}

pub(super) const SECTION: &str =
    "SELECT n, chain, at, before, body, digest, signed, sent_at, refused FROM roka.audit_section";

#[derive(Serialize)]
struct Head<'a> {
    n: i64,
    chain: Uuid,
    at: Timestamp,
    before: &'a str,
    digest: &'a str,
    signed: &'a str,
}

impl Section {
    pub(super) fn read(&self) -> anyhow::Result<Body> {
        let mut text = Vec::new();
        zstd::Decoder::new(self.body.as_slice())?
            .take(LARGEST)
            .read_to_end(&mut text)?;
        Ok(serde_json::from_slice(&text)?)
    }
    pub(super) fn is_signed(&self, keys: &BTreeMap<i32, Arc<ChainKey>>) -> bool {
        let digest = print_of([self.before.as_slice(), &self.body]);
        let key = key_of(&self.signed).and_then(|nth| keys.get(&nth));
        self.digest == digest && key.is_some_and(|key| key.sign("section", &digest) == self.signed)
    }
    pub(super) fn name(&self) -> String {
        format!("{}-{:012}", self.chain, self.n)
    }
    pub(super) fn copy(&self) -> anyhow::Result<Vec<u8>> {
        let head = Head {
            n: self.n,
            chain: self.chain,
            at: self.at,
            before: &hex::encode(&self.before),
            digest: &hex::encode(&self.digest),
            signed: &hex::encode(&self.signed),
        };
        let mut all = serde_json::to_vec(&head)?;
        all.push(b'\n');
        all.extend(&self.body);
        Ok(all)
    }
}

fn action() -> Action {
    Action {
        audited: false,
        ..Action::new(JOINS)
    }
}

fn agreed(
    was: &[Period],
    table: &[(Period, Vec<u8>)],
    keys: &BTreeMap<i32, Arc<ChainKey>>,
) -> (Vec<Period>, Vec<String>) {
    let signed = |one: &Period, signed: &[u8]| {
        let key = key_of(signed).and_then(|nth| keys.get(&nth));
        key.is_some_and(|key| key.sign("period", &one.said()) == signed)
    };
    let of = |one: &Period| (one.what.clone(), one.since);
    let mut now: BTreeMap<_, _> = was.iter().map(|one| (of(one), one.clone())).collect();
    let mut altered = Vec::new();
    for (one, by) in table {
        let before = now.get(&of(one));
        if !signed(one, by) || before.is_some_and(|was| was.until.is_some() && was != one) {
            altered.push(one.what.clone());
            continue;
        }
        now.insert(of(one), one.clone());
    }
    let is_there = |one: &Period| table.iter().any(|(there, _)| of(there) == of(one));
    altered.extend(was.iter().filter(|p| !is_there(p)).map(|p| p.what.clone()));
    altered.sort();
    altered.dedup();
    (now.into_values().collect(), altered)
}

pub(super) async fn lost_before(cx: &Context) -> Result<bool> {
    if cx.system.is_develop() {
        return Ok(false);
    }
    if let Some(place) = outside::place(cx)
        && place.0.has_any(cx).await?
    {
        return Ok(true);
    }
    let db = Reader::begin(cx, Caller::system(JOINS), Action::new(JOINS)).await?;
    let least = roka_values::least(cx.now() - SignedDuration::from_mins(10));
    let sql = "SELECT EXISTS (SELECT FROM roka.audit a WHERE a.action = $1 AND a.id < $2 AND a.mark IS NOT NULL AND NOT EXISTS (SELECT FROM roka.audit_waits w WHERE w.id = a.id))";
    db.scalar_of(sql, &[&CHOOSES, &least]).await
}

#[derive(Default)]
pub(super) struct Asked {
    pub even_empty: bool,
    pub restored: bool,
    pub lost: bool,
}

async fn join_some(tx: Tx, asked: Arc<Asked>) -> Result<Option<bool>> {
    tx.one_at_a_time("the sections of the audit").await?;
    let last = format!("{SECTION} ORDER BY n DESC LIMIT 1");
    let last: Option<Section> = tx.maybe_of(&last, &[]).await?;
    let known = keys(&tx).await?;
    let was = match &last {
        Some(last) if last.is_signed(&known) => last.read()?.periods,
        _ => Vec::new(),
    };
    let table = periods(&tx).await?;
    let (now, altered) = agreed(&was, &table, &known);
    let sql = "SELECT w.id, w.mark, a.action, a.kind, a.record_id, a.account_id, a.acting_id FROM roka.audit_waits w LEFT JOIN roka.audit a ON a.id = w.id ORDER BY w.id LIMIT $1";
    let rows: Vec<Entry> = tx.all_of(sql, &[&AT_ONCE]).await?;
    if rows.is_empty() && !asked.even_empty && altered.is_empty() && now == was {
        return Ok(None);
    }
    let key = key_in_use(&tx).await?;
    if !altered.is_empty() {
        let sql = "DELETE FROM roka.audit_proved WHERE what = ANY ($1)";
        tx.execute_of(sql, &[&altered]).await?;
        for one in now.iter().filter(|one| altered.contains(&one.what)) {
            write_period(&tx, &key, one).await?;
        }
    }
    let why = match &last {
        _ if asked.restored => Some(Broken::Restored),
        Some(last) if last.refused => Some(Broken::Lost),
        _ if asked.lost => Some(Broken::Lost),
        _ => None,
    };
    let after = why.map(|why| After {
        chain: last.as_ref().map_or_else(Uuid::nil, |last| last.chain),
        n: last.as_ref().map_or(0, |last| last.n),
        why,
    });
    let begins_anew = || roka_values::made(tx.now());
    let body = Body {
        n: last.as_ref().map_or(1, |last| last.n + 1),
        chain: match &last {
            Some(last) if after.is_none() => last.chain,
            _ => begins_anew(),
        },
        at: last.as_ref().map_or(tx.now(), |last| last.at.max(tx.now())),
        after,
        periods: now,
        altered,
        rows,
    };
    write_section(&tx, &key, last.as_ref(), &body).await?;
    let ids: Vec<Uuid> = body.rows.iter().map(|row| row.id).collect();
    let sql = "DELETE FROM roka.audit_waits WHERE id = ANY ($1)";
    tx.execute_of(sql, &[&ids]).await?;
    let mut faults: Vec<Fault> = Vec::new();
    if why == Some(Broken::Lost) {
        faults.push(Fault::section(Wrong::SectionGone, body.n, body.at));
    }
    if !body.altered.is_empty() {
        faults.push(Fault::choice(&body));
    }
    Fault::keep(&tx, &faults).await?;
    Ok(Some(
        i64::try_from(ids.len()).unwrap_or_default() == AT_ONCE,
    ))
}

async fn write_section(tx: &Tx, key: &ChainKey, last: Option<&Section>, body: &Body) -> Result<()> {
    let text = serde_json::to_vec(body)?;
    let pressed = zstd::encode_all(text.as_slice(), 3).map_err(anyhow::Error::from)?;
    let before = last.map_or_else(|| vec![0; 32], |last| last.digest.clone());
    let digest = print_of([before.as_slice(), &pressed]);
    let signed = key.sign("section", &digest);
    let rows = i32::try_from(body.rows.len()).unwrap_or(i32::MAX);
    let sql = "INSERT INTO roka.audit_section (n, chain, at, rows, before, body, digest, signed) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
    tx.execute_of(
        sql,
        &[
            &body.n,
            &body.chain,
            &body.at,
            &rows,
            &before,
            &pressed,
            &digest.to_vec(),
            &signed,
        ],
    )
    .await?;
    Ok(())
}

async fn send(cx: &Context) -> Result<bool> {
    let Some(place) = outside::place(cx) else {
        return Ok(false);
    };
    let sql = format!("{SECTION} WHERE sent_at IS NULL AND NOT refused ORDER BY n LIMIT $1");
    let db = cx.write.get().await?;
    let rows = roka_database::rows(&db, &sql, &[&SENT_AT_ONCE]).await?;
    drop(db);
    for row in &rows {
        let one = <Section as Record>::read(row)?;
        let (name, copy) = (one.name(), one.copy()?);
        let is_there = place.0.read(cx, &name).await?;
        let is_another = is_there.as_ref().is_some_and(|there| *there != copy);
        if is_there.is_none() {
            place.0.write(cx, &name, copy).await?;
        }
        let db = cx.write.get().await?;
        if is_another {
            let sql = "UPDATE roka.audit_section SET refused = true WHERE chain = $1 AND n >= $2";
            db.execute(sql, &[&one.chain, &one.n]).await?;
            return Ok(true);
        }
        let sql = "UPDATE roka.audit_section SET sent_at = $2 WHERE n = $1";
        db.execute(sql, &[&one.n, &cx.now()]).await?;
    }
    Ok(false)
}

pub(super) async fn joined(cx: &Context, asked: Asked) -> Result<bool> {
    let asked = Arc::new(asked);
    let done = cx
        .transaction(&Caller::system(JOINS), &action(), |tx| {
            join_some(tx, asked.clone())
        })
        .await?;
    Ok(done.unwrap_or_default())
}

pub async fn join(cx: &Context) -> Result<()> {
    let began = Instant::now();
    let sql =
        "SELECT EXISTS (SELECT FROM roka.audit_key), (SELECT max(at) FROM roka.audit_section)";
    let db = cx.write.get().await?;
    let rows = roka_database::rows(&db, sql, &[]).await?;
    drop(db);
    let row = rows.first().context("nothing was answered")?;
    let (begun, last): (bool, Option<Timestamp>) = (row.try_get(0)?, row.try_get(1)?);
    if !begun {
        return Ok(());
    }
    let mut even_empty = last.is_none_or(|last| cx.now().duration_since(last) >= DAY);
    let mut lost = last.is_none() && lost_before(cx).await?;
    loop {
        let more = joined(
            cx,
            Asked {
                even_empty,
                lost,
                ..Asked::default()
            },
        );
        let more = more.await?;
        (even_empty, lost) = (false, false);
        let refused = match send(cx).await {
            Ok(refused) => refused,
            Err(error) => {
                tracing::warn!(%error, "what proves the audit is not sent outside");
                false
            }
        };
        even_empty |= refused;
        if (!more && !refused) || began.elapsed() > AT_MOST {
            return Ok(());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    Nothing,
    Said,
}

pub async fn restored(cx: &Context) -> Result<Restored> {
    let sql = "SELECT EXISTS (SELECT FROM roka.audit_section)";
    let db = cx.write.get().await?;
    let rows = roka_database::rows(&db, sql, &[]).await?;
    drop(db);
    if !rows.first().context("nothing was answered")?.try_get(0)? {
        return Ok(Restored::Nothing);
    }
    let event = Event::new(RESTORES, Outcome::Done);
    cx.recorded(&Caller::system(RESTORES), event).await?;
    joined(
        cx,
        Asked {
            even_empty: true,
            restored: true,
            ..Asked::default()
        },
    )
    .await?;
    let refused = send(cx).await?;
    if refused {
        return Err(anyhow::anyhow!("a section of this chain is there outside already").into());
    }
    Ok(Restored::Said)
}

pub(super) fn chained(before: Option<&Section>, one: &Section, body: &Body) -> anyhow::Result<()> {
    let same = (body.n, body.chain, body.at) == (one.n, one.chain, one.at);
    ensure!(same, "what is beside it says something else");
    if let Some(before) = before {
        ensure!(
            one.before == before.digest,
            "it does not follow the one before"
        );
        ensure!(
            one.chain == before.chain || body.after.is_some(),
            "another chain begins unsaid"
        );
    }
    Ok(())
}
