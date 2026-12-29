//! What the people who run the system see and do of it: the sources as they are set, and what waits for a person.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, CallersOf, Choice, Context, Cut, Id, PartAsked, Pass, PassKind, Passes, Reader,
    Record, Refusal, Result, RowsOf, Schema, Tx, changed, check,
};
use roka_tasks::Enqueue as _;
use roka_web::{Json, Path, Query};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{SECRET, Sources, doing::Taking, name_id, opened};
use crate::{MANAGE, STUCK};

/// Why an account can do nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Unfit {
    AccountShut,
    /// No role was given to it.
    HoldsNothing,
    /// It holds something, but not all that what this source sends needs (`lacks`).
    Lacks,
}

#[derive(Serialize, Schema)]
pub(crate) struct SourceSeen {
    name: String,
    /// As whom what it sends is done; none where nothing is set yet, and then nothing of it is let in.
    account_id: Option<Id<Account>>,
    /// Why nothing, or not all of it, can be done in the name of that account.
    unfit: Option<Unfit>,
    /// Who gave the secret, and so has it. None: the system, or nothing is set.
    set_by: Option<Id<Account>>,
    /// Who said later, as the account got more than he held who gave the secret, that it stays.
    vouched_by: Option<Id<Account>>,
    /// The permissions that account has to hold.
    needs: Vec<String>,
    /// Those of them it does not hold.
    lacks: Vec<String>,
    /// How many of what it sent could not be done and wait for a person.
    stuck: i64,
    /// When the first of those came.
    stuck_since: Option<Timestamp>,
}

#[derive(Record)]
struct SourceRow {
    name: String,
    account_id: Option<Id<Account>>,
    set_by: Option<Id<Account>>,
    vouched_by: Option<Id<Account>>,
    stuck: i64,
    stuck_since: Option<Timestamp>,
}

/// The sources the program knows, as they are set.
pub(crate) async fn sources(db: Reader) -> Result<Json<Vec<SourceSeen>>> {
    db.require_everywhere(MANAGE)?;
    let known: Arc<Sources> = db.shared()?;
    let mut names: Vec<&str> = known.all.iter().map(|s| s.name).collect();
    names.sort_unstable();
    let rows: Vec<SourceRow> = db
        .all(
            "SELECT n.name, s.account_id, s.set_by, s.vouched_by, r.stuck, r.stuck_since FROM unnest($1::text[]) WITH ORDINALITY AS n (name, nth) LEFT JOIN roka_hooks.source s ON s.name = n.name, LATERAL (SELECT count(*) AS stuck, min(at) AS stuck_since FROM roka_hooks.received WHERE source = n.name AND state = 'stuck') r ORDER BY n.nth",
            &[&names],
        )
        .await?;
    let cx = db.context().clone();
    let callers: Arc<CallersOf> = db.shared()?;
    drop(db); // whom each is done as is looked up by itself
    let mut seen = Vec::with_capacity(rows.len());
    for row in rows {
        let needs = known
            .get(&row.name)
            .map(|s| &s.needs[..])
            .unwrap_or_default();
        let (unfit, lacks) = match row.account_id {
            None => (None, Vec::new()),
            Some(account) => {
                let caller = callers.0.caller(&cx, account).await?;
                let lacks: Vec<String> = needs
                    .iter()
                    .filter(|p| !caller.held.has(p))
                    .map(|p| (*p).to_owned())
                    .collect();
                let nothing = caller.held.is_nothing().then_some(Unfit::HoldsNothing);
                let some = (!lacks.is_empty()).then_some(Unfit::Lacks);
                let unfit = caller.shut.then_some(Unfit::AccountShut);
                (unfit.or(nothing).or(some), lacks)
            }
        };
        seen.push(SourceSeen {
            needs: needs.iter().map(|p| (*p).to_owned()).collect(),
            lacks,
            name: row.name,
            account_id: row.account_id,
            set_by: row.set_by,
            vouched_by: row.vouched_by,
            unfit,
            stuck: row.stuck,
            stuck_since: row.stuck_since,
        });
    }
    Ok(Json(seen))
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewSource {
    /// As whom what it sends is done: an account that holds no more than who says so, mostly one of a program.
    account_id: Id<Account>,
    /// What it signs with, or the token it shows, as the other system gave it.
    #[check(length = 8..=500)]
    secret: String,
}

/// Says as whom what a source sends is done, and its secret.
pub(crate) async fn set_source(
    tx: Tx,
    Path(name): Path<String>,
    Json(input): Json<NewSource>,
) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let sources: Arc<Sources> = tx.shared()?;
    let source = sources.get(&name).ok_or_else(Refusal::not_found)?;
    if !source.judge.fits(&input.secret) {
        return Err(Refusal::invalid(vec![roka_core::Fault::new("secret", "invalid")]).into());
    }
    tx.shared::<CallersOf>()?
        .may_make_pass(&tx, input.account_id, MANAGE)
        .await?;
    let sealed = tx
        .context()
        .keys
        .seal(&SECRET, name_id(&name), input.secret.as_bytes())?;
    let before: Option<Id<Account>> = tx
        .scalar(
            "SELECT (SELECT account_id FROM roka_hooks.source WHERE name = $1 FOR UPDATE)",
            &[&name],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka_hooks.source (id, name, account_id, secret, set_by) VALUES ($4, $1, $2, $3, $5) ON CONFLICT (name) DO UPDATE SET account_id = $2, secret = $3, set_by = $5, vouched_by = NULL",
        &[&name, &input.account_id, &sealed, &name_id(&name), &tx.caller().account],
    )
    .await?;
    let named = |id: Id<Account>| Value::from(id.to_string());
    let mut changes = changed([(
        "account_id",
        before.map_or(Value::Null, named),
        named(input.account_id),
    )]);
    // As with a secret field of a record: that it is another, never what it is.
    changes["secret"] = Value::Array(vec![Value::Null, Value::Null]);
    tx.note("source", name.as_str());
    tx.note("changes", changes);
    Ok(())
}

#[derive(Record)]
struct There {
    id: Uuid,
    name: String,
    account_id: Id<Account>,
    by: Option<Id<Account>>,
}

/// The sources that are set, for whoever asks in whose hands they are.
pub(crate) async fn there(tx: &Tx, asked: &Passes) -> Result<()> {
    let sql = "SELECT id, name, account_id, coalesce(vouched_by, set_by) AS by FROM roka_hooks.source WHERE $1::uuid IS NULL OR account_id = $1 ORDER BY name";
    let all: Vec<There> = tx.all(sql, &[&asked.of]).await?;
    asked.found(all.into_iter().map(|source| Pass {
        kind: PassKind::Source,
        id: source.id,
        account_id: source.account_id,
        name: source.name,
        by: source.by,
        only: None,
    }));
    Ok(())
}

/// How far it is with what came.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Stands {
    Waiting,
    Done,
    Stuck,
    Dropped,
}

/// Something that came, as whoever looks after it sees it.
#[derive(Serialize, Schema)]
#[schema(name = "ReceivedSeen")]
pub(crate) struct Seen {
    id: Id<Seen>,
    source: String,
    their_id: String,
    /// What it is about, by the number the other system calls it.
    about: Option<String>,
    at: Timestamp,
    /// What it sent, as text where it is; else in base64 (`base64` says so); empty where it is `sealed`.
    body: String,
    base64: bool,
    /// What this source sends is shown to nobody.
    sealed: bool,
    /// waiting: to be done, at once or again later; stuck: it waits for a person; dropped: it is not wanted any more.
    state: Stands,
    /// Why it was not done the last time, in the words of the program.
    error: Option<String>,
    /// What refused it, where that was it: by this a page says it.
    refusal: Option<Refusal>,
    /// Why it is not wanted any more, as whoever dropped it said.
    dropped: Option<String>,
}

#[derive(Record)]
struct Row {
    id: Id<Seen>,
    source: String,
    their_id: String,
    at: Timestamp,
    body: Option<Vec<u8>>,
    sealed: Option<Vec<u8>>,
    state: Stands,
    error: Option<String>,
    refusal: Option<Value>,
    dropped: Option<String>,
}

impl Seen {
    fn new(cx: &Context, row: Row, sources: &Sources) -> Result<Self> {
        let sealed = row.sealed.is_some();
        let came = opened(cx, row.id.uuid(), row.body, row.sealed)?;
        let about = sources.get(&row.source).and_then(|s| s.said_of(&came));
        let shown = if sealed { Vec::new() } else { came };
        let (body, base64) = match String::from_utf8(shown) {
            Ok(text) => (text, false),
            Err(not) => (
                base64::Engine::encode(&base64::prelude::BASE64_STANDARD, not.into_bytes()),
                true,
            ),
        };
        Ok(Self {
            sealed,
            id: row.id,
            source: row.source,
            their_id: row.their_id,
            about,
            at: row.at,
            body,
            base64,
            state: row.state,
            error: row.error,
            refusal: row.refusal.and_then(|no| serde_json::from_value(no).ok()),
            dropped: row.dropped,
        })
    }
}

/// What could not be done and waits for a person, the newest first.
pub(crate) async fn stuck(db: Reader, Query(part): Query<PartAsked>) -> Result<Json<Cut<Seen>>> {
    db.require_everywhere(MANAGE)?;
    db.watch(STUCK);
    let rows = RowsOf {
        list: "stuck",
        kind: "",
        of: None,
        sql: "SELECT id, source, their_id, at, body, sealed, state, error, refusal, dropped FROM roka_hooks.received WHERE state = 'stuck'",
        with: &[],
    };
    let Cut {
        data,
        at,
        prev_cursor,
        next_cursor,
    } = db.part_of(rows, &part, |one: &Row| one.id.uuid()).await?;
    let known: Arc<Sources> = db.shared()?;
    let seen = |row| Seen::new(db.context(), row, &known);
    Ok(Json(Cut {
        data: data.into_iter().map(seen).collect::<Result<_>>()?,
        at,
        prev_cursor,
        next_cursor,
    }))
}

/// One that came, and how it stands: whoever has it done again looks here what came of that.
pub(crate) async fn received(db: Reader, Path(id): Path<Id<Seen>>) -> Result<Json<Seen>> {
    db.require_everywhere(MANAGE)?;
    let sql = "SELECT id, source, their_id, at, body, sealed, state, error, refusal, dropped FROM roka_hooks.received WHERE id = $1";
    db.undo_lines("hooks.received", &[id.uuid()]).await?;
    let row: Option<Row> = db.maybe(sql, &[&id]).await?;
    let known: Arc<Sources> = db.shared()?;
    let row = row.ok_or_else(Refusal::not_found)?;
    Ok(Json(Seen::new(db.context(), row, &known)?))
}

/// Does it again, once what was wrong is mended.
pub(crate) async fn again(tx: Tx, Path(id): Path<Id<Seen>>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let changed = tx
        .execute(
            "UPDATE roka_hooks.received SET state = 'waiting', error = NULL, refusal = NULL WHERE id = $1 AND state = 'stuck'",
            &[&id],
        )
        .await?;
    check(changed == 1, "not_stuck")?;
    tx.changed(STUCK);
    tx.enqueue(Taking {
        received: id.uuid(),
    })?;
    tx.about("received", id);
    Ok(())
}

#[derive(Deserialize, Schema)]
#[schema(name = "ReceivedWhy")]
pub(crate) struct Why {
    /// For the audit, and for who looks at it later.
    #[check(length = 1..=1000)]
    why: String,
}

/// It is not wanted any more: it waits for nobody, and is not done where the same comes again.
pub(crate) async fn let_go(tx: Tx, Path(id): Path<Id<Seen>>, Json(input): Json<Why>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let source: Option<String> = tx
        .scalar(
            "WITH gone AS (UPDATE roka_hooks.received SET state = 'dropped', dropped = $2 WHERE id = $1 AND state = 'stuck' RETURNING source) SELECT (SELECT source FROM gone)",
            &[&id, &input.why],
        )
        .await?;
    let source = source.ok_or_else(|| roka_core::refuse("not_stuck"))?;
    tx.changed(STUCK);
    tx.note("source", source.as_str());
    tx.note("why", input.why.as_str());
    tx.about("received", id);
    Ok(())
}
