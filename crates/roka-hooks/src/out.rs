use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use roka_calls::{Outgoing, Refused};
use roka_core::{
    Account, Action, Caller, CallersOf, Choice, Context, Cut, Due, Fault, Id, PartAsked, Pass,
    PassKind, Passes, Reader, Record, Refusal, Result, RowsOf, Schema, Tx, changed, refuse,
};
use roka_guard::{Place, Purpose};
use roka_tasks::Enqueue as _;
use roka_web::{Json, Path, Query};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    MANAGE,
    changes::{Place as Read, horizon, since},
    send::Send,
    sign,
};

pub(crate) const SECRET: Place = Place {
    purpose: Purpose::Field,
    table: "roka_hooks.hook",
    id: "id",
    column: "secret",
    marked: false,
};
pub(crate) const OLDER: Place = Place {
    column: "older",
    ..SECRET
};

const OVERLAP: SignedDuration = SignedDuration::from_hours(24);
const AT_ONCE: i64 = 500;

/// A hook, for its id.
pub enum Hook {}
/// One change told to one hook.
pub enum Delivery {}

#[derive(Serialize, Schema, Record)]
pub(crate) struct HookSeen {
    id: Id<Hook>,
    url: String,
    kinds: Vec<String>,
    /// As which account it sees what it is told of.
    account_id: Id<Account>,
    /// It is told; else what becomes of records waits for it.
    active: bool,
    /// It has failed since then.
    failing_since: Option<Timestamp>,
    created_at: Timestamp,
    created_by: Id<Account>,
    /// Who stands for it since: he changed it, or said that it stays as the account got more than he held who made it.
    vouched_by: Option<Id<Account>>,
}

const SEEN: &str = "SELECT id, url, kinds, account_id, on_since IS NOT NULL AS active, failing_since, created_at, created_by, vouched_by FROM roka_hooks.hook";

pub(crate) async fn hooks(db: Reader) -> Result<Json<Vec<HookSeen>>> {
    db.require_everywhere(MANAGE)?;
    Ok(Json(
        db.all(&format!("{SEEN} ORDER BY created_at"), &[]).await?,
    ))
}

pub(crate) async fn kinds(db: Reader) -> Result<Json<Vec<String>>> {
    db.require_everywhere(MANAGE)?;
    let mut names: Vec<String> = db
        .context()
        .kinds
        .all()
        .filter(|k| !k.shown_only)
        .map(|k| k.name.to_owned())
        .collect();
    names.sort();
    Ok(Json(names))
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewHook {
    /// Where it is sent: https, port 443, or a host of APP_OUTGOING_ALLOW.
    #[check(length = 1..=2000)]
    url: String,
    /// The kinds of records it is told of: `order`.
    #[check(items = 1..=100)]
    kinds: Vec<String>,
    /// As whom it sees what it is told of: an account that holds no more than who makes it.
    account_id: Id<Account>,
}

#[derive(Serialize, Schema)]
#[schema(name = "HookMade")]
pub(crate) struct Made {
    hook: HookSeen,
    /// What it is signed with, shown this once.
    secret: String,
}

async fn fits(tx: &Tx, url: &str, kinds: &[String], account: Id<Account>) -> Result<()> {
    let out: Arc<Outgoing> = tx.shared()?;
    if let Err(why) = out.check(url) {
        let code = if matches!(why, Refused::Inward(_)) {
            "inward"
        } else {
            "invalid"
        };
        return Err(Refusal::invalid(vec![Fault::new("url", code)]).into());
    }
    if let Some(nth) = kinds
        .iter()
        .position(|k| tx.context().kinds.get(k).is_none_or(|k| k.shown_only))
    {
        return Err(Refusal::invalid(vec![Fault::new(format!("kinds.{nth}"), "unknown")]).into());
    }
    tx.shared::<CallersOf>()?
        .may_make_pass(tx, account, MANAGE)
        .await
}

pub(crate) async fn add(tx: Tx, Json(input): Json<NewHook>) -> Result<roka_web::Created<Made>> {
    tx.require_everywhere(MANAGE)?;
    fits(&tx, &input.url, &input.kinds, input.account_id).await?;
    start_reading(&tx).await?;
    let id = tx.new_id::<Hook>();
    let secret = sign::new_secret();
    let sealed = tx
        .context()
        .keys
        .seal(&SECRET, id.uuid(), secret.as_bytes())?;
    let hook: HookSeen = tx
        .one(
            &format!(
                "WITH made AS (INSERT INTO roka_hooks.hook (id, url, kinds, account_id, secret, on_since, created_by, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $6) RETURNING *) {}",
                SEEN.replace("roka_hooks.hook", "made")
            ),
            &[&id, &input.url, &input.kinds, &input.account_id, &sealed, &tx.now(), &tx.account()?],
        )
        .await?;
    tx.about("hook", id);
    noted(&tx, &hook.url, None, Some(&hook));
    Ok(roka_web::Created(Made { hook, secret }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "HookInput")]
pub(crate) struct Change {
    #[check(length = 1..=2000)]
    url: String,
    #[check(items = 1..=100)]
    kinds: Vec<String>,
    account_id: Id<Account>,
    /// Off: what becomes of records waits for it. On again: what waited is sent.
    active: bool,
}

pub(crate) async fn change(
    tx: Tx,
    Path(id): Path<Id<Hook>>,
    Json(input): Json<Change>,
) -> Result<Json<HookSeen>> {
    tx.require_everywhere(MANAGE)?;
    fits(&tx, &input.url, &input.kinds, input.account_id).await?;
    let was: HookSeen = tx
        .one(&format!("{SEEN} WHERE id = $1 FOR UPDATE"), &[&id])
        .await?;
    tx.execute(
        "UPDATE roka_hooks.hook SET rests_until = NULL, url = $2, kinds = $3, account_id = $4, vouched_by = $7, on_since = CASE WHEN $5 THEN coalesce(on_since, $6) END, failing_since = CASE WHEN $5 AND on_since IS NOT NULL THEN failing_since END, failures = CASE WHEN $5 AND on_since IS NOT NULL THEN failures ELSE 0 END WHERE id = $1",
        &[&id, &input.url, &input.kinds, &input.account_id, &input.active, &tx.now(), &tx.account()?],
    )
    .await?;
    if input.active && !was.active {
        tx.execute(
            "UPDATE roka_hooks.delivery SET state = 'waiting', tries = 0, next_at = $2 WHERE hook_id = $1 AND state = 'held'",
            &[&id, &tx.now()],
        )
        .await?;
    }
    if input.active {
        tx.enqueue(Send { hook: id })?;
    }
    let now: HookSeen = tx.one(&format!("{SEEN} WHERE id = $1"), &[&id]).await?;
    tx.about("hook", id);
    noted(&tx, &was.url, Some(&was), Some(&now));
    Ok(Json(now))
}

#[derive(Record)]
struct There {
    id: Uuid,
    url: String,
    account_id: Id<Account>,
    by: Id<Account>,
}

pub(crate) async fn there(tx: &Tx, asked: &Passes) -> Result<()> {
    let sql = "SELECT id, url, account_id, coalesce(vouched_by, created_by) AS by FROM roka_hooks.hook WHERE on_since IS NOT NULL AND ($1::uuid IS NULL OR account_id = $1) ORDER BY id";
    let all: Vec<There> = tx.all(sql, &[&asked.of]).await?;
    asked.found(all.into_iter().map(|hook| Pass {
        kind: PassKind::Hook,
        id: hook.id,
        account_id: hook.account_id,
        name: hook.url,
        by: Some(hook.by),
        only: None,
    }));
    Ok(())
}

fn noted(tx: &Tx, url: &str, before: Option<&HookSeen>, now: Option<&HookSeen>) {
    let of =
        |hook: Option<&HookSeen>, field: fn(&HookSeen) -> Value| hook.map_or(Value::Null, field);
    let both = |field| (of(before, field), of(now, field));
    let [address, kinds, account, active] = [
        both(|h| h.url.clone().into()),
        both(|h| h.kinds.clone().into()),
        both(|h| h.account_id.to_string().into()),
        both(|h| h.active.into()),
    ];
    tx.note("hook", url);
    tx.note(
        "changes",
        changed([
            ("url", address.0, address.1),
            ("kinds", kinds.0, kinds.1),
            ("account_id", account.0, account.1),
            ("active", active.0, active.1),
        ]),
    );
}

pub(crate) async fn remove(tx: Tx, Path(id): Path<Id<Hook>>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let gone: Vec<HookSeen> = tx
        .all(
            &format!(
                "WITH gone AS (DELETE FROM roka_hooks.hook WHERE id = $1 RETURNING *) {}",
                SEEN.replace("roka_hooks.hook", "gone")
            ),
            &[&id],
        )
        .await?;
    let [gone] = &gone[..] else {
        return Err(Refusal::not_found().into());
    };
    tx.about("hook", id);
    noted(&tx, &gone.url, Some(gone), None);
    Ok(())
}

#[derive(Serialize, Schema)]
#[schema(name = "HookSecret")]
pub(crate) struct NewSecret {
    /// Shown this once. The one before signs too for a day, so that the other side has time to take this one.
    secret: String,
}

pub(crate) async fn new_secret(tx: Tx, Path(id): Path<Id<Hook>>) -> Result<Json<NewSecret>> {
    tx.require_everywhere(MANAGE)?;
    let now: Vec<Sealed> = tx
        .all(
            "SELECT url, secret FROM roka_hooks.hook WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?;
    let Some(now) = now.into_iter().next() else {
        return Err(Refusal::not_found().into());
    };
    let keys = &tx.context().keys;
    let before = keys.open(&SECRET, id.uuid(), &now.secret)?;
    let older = keys.seal(&OLDER, id.uuid(), &before)?;
    let secret = sign::new_secret();
    let sealed = keys.seal(&SECRET, id.uuid(), secret.as_bytes())?;
    tx.execute(
        "UPDATE roka_hooks.hook SET secret = $2, older = $3, older_until = $4 WHERE id = $1",
        &[&id, &sealed, &older, &(tx.now() + OVERLAP)],
    )
    .await?;
    tx.about("hook", id);
    tx.note("hook", now.url);
    Ok(Json(NewSecret { secret }))
}

#[derive(Record)]
struct Sealed {
    url: String,
    secret: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Stands {
    Waiting,
    Held,
    Sent,
    Failed,
    NotSeen,
}

#[derive(Serialize, Schema, Record)]
#[schema(name = "HookDelivery")]
pub(crate) struct DeliverySeen {
    id: Id<Delivery>,
    kind: String,
    record_id: Uuid,
    op: String,
    version: Option<i64>,
    at: Timestamp,
    /// held: the hook is off; failed: given up, it can be sent again; not_seen: its account does not see it, or is shut (`error` says
    /// `account_shut`).
    state: Stands,
    tries: i32,
    status: Option<i32>,
    error: Option<String>,
    sent_at: Option<Timestamp>,
}

pub(crate) async fn deliveries(
    db: Reader,
    Path(id): Path<Id<Hook>>,
    Query(part): Query<PartAsked>,
) -> Result<Json<Cut<DeliverySeen>>> {
    db.require_everywhere(MANAGE)?;
    let rows = RowsOf {
        list: &format!("deliveries {id}"),
        kind: crate::DELIVERED,
        of: Some(id.uuid()),
        sql: "SELECT id, kind, record_id, op, version, at, state, tries, status, error, sent_at FROM roka_hooks.delivery WHERE hook_id = $1",
        with: &[&id],
    };
    db.part_of(rows, &part, |one: &DeliverySeen| one.id.uuid())
        .await
        .map(Json)
}

pub(crate) async fn again(tx: Tx, Path(id): Path<Id<Delivery>>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    tx.bring_back(crate::DELIVERED, vec![id.into()], true)
        .await?;
    let hook: Option<Of> = tx
        .maybe(
            "UPDATE roka_hooks.delivery d SET state = CASE WHEN h.on_since IS NULL THEN 'held' ELSE 'waiting' END, tries = 0, next_at = $2 FROM roka_hooks.hook h WHERE d.id = $1 AND h.id = d.hook_id AND d.state <> 'waiting' RETURNING d.hook_id",
            &[&id, &tx.now()],
        )
        .await?;
    let hook = hook.ok_or_else(|| refuse("delivery_waiting"))?.hook_id;
    let sql = "UPDATE roka_hooks.hook SET rests_until = NULL WHERE id = $1";
    tx.execute(sql, &[&hook]).await?;
    tx.enqueue(Send { hook })?;
    tx.about("delivery", id);
    Ok(())
}

#[derive(Record)]
struct Of {
    hook_id: Id<Hook>,
}

#[derive(Record)]
struct Active {
    id: Id<Hook>,
    kinds: Vec<String>,
    active: bool,
    rests_until: Option<Timestamp>,
    created_at: Timestamp,
}

pub(crate) async fn tail(due: Due) -> Result<()> {
    for _ in 0..20 {
        if !read_round(due.context(), None).await? {
            break;
        }
    }
    Ok(())
}

pub(crate) async fn read_round(cx: &Context, up_to: Option<String>) -> Result<bool> {
    let (caller, action) = (
        Caller::system("hooks"),
        Action {
            audited: false,
            ..Action::new("hooks.tail")
        },
    );
    cx.transaction(&caller, &action, |tx| {
        let up_to = up_to.clone();
        async move {
            let xmin = match up_to {
                Some(at) => at,
                None => horizon(&tx).await?,
            };
            let more = tail_some(&tx, &xmin).await?;
            held_back(&tx).await?;
            Ok(more)
        }
    })
    .await
}

async fn held_back(tx: &Tx) -> Result<()> {
    static GAUGE: std::sync::LazyLock<opentelemetry::metrics::Gauge<f64>> =
        std::sync::LazyLock::new(|| {
            opentelemetry::global::meter("app")
            .f64_gauge("app.hooks.held_back")
            .with_unit("s")
            .with_description("how long the oldest transaction still open has been, which what is told waits for")
            .build()
        });
    let seconds: f64 = tx
        .scalar(
            "SELECT coalesce(extract(epoch FROM clock_timestamp() - min(xact_start)), 0)::float8 FROM pg_stat_activity
             WHERE datname = current_database() AND pid <> pg_backend_pid() AND state <> 'idle' AND (backend_xid IS NOT NULL OR backend_xmin IS NOT NULL)",
            &[],
        )
        .await?;
    GAUGE.record(seconds, &[]);
    Ok(())
}

async fn start_reading(tx: &Tx) -> Result<()> {
    tx.execute(
        "INSERT INTO roka_hooks.cursor AS c (name, xid, change_id) VALUES ('out', roka_hooks.horizon(), '00000000-0000-0000-0000-000000000000') ON CONFLICT (name) DO UPDATE SET xid = excluded.xid, change_id = excluded.change_id WHERE NOT EXISTS (SELECT FROM roka_hooks.hook)",
        &[],
    )
    .await?;
    Ok(())
}

async fn tail_some(tx: &Tx, xmin: &str) -> Result<bool> {
    let hooks: Vec<Active> = tx
        .all(
            "SELECT id, kinds, on_since IS NOT NULL AS active, rests_until, created_at FROM roka_hooks.hook",
            &[],
        )
        .await?;
    if hooks.is_empty() {
        return Ok(false);
    }
    let cursor: Read = tx
        .one(
            "SELECT xid::text, change_id AS id FROM roka_hooks.cursor WHERE name = 'out' FOR UPDATE",
            &[],
        )
        .await?;
    let kinds: Vec<String> = hooks.iter().flat_map(|h| h.kinds.clone()).collect();
    let (changed, next, more) = since(tx, &cursor, xmin, &kinds, AT_ONCE).await?;
    if (&next.xid, next.id) != (&cursor.xid, cursor.id) {
        tx.execute(
            "UPDATE roka_hooks.cursor SET xid = $1::text::xid8, change_id = $2 WHERE name = 'out'",
            &[&next.xid, &next.id],
        )
        .await?;
    }
    let mut told = Told::default();
    for one in &changed {
        let column = tx.context().kinds.get(&one.kind).and_then(|k| k.version);
        let version = version_of(column, one.op.as_str(), one.changes.as_ref());
        let wanting = hooks
            .iter()
            .filter(|h| h.kinds.contains(&one.kind) && one.at >= h.created_at);
        for hook in wanting {
            told.id.push(tx.new_id::<Delivery>().uuid());
            told.hook.push(hook.id.uuid());
            told.change.push(one.id);
            told.version.push(version);
            told.kind.push(one.kind.clone());
            told.record.push(one.record_id);
            told.op.push(one.op.clone());
            told.at.push(one.at);
            told.turn.push(one.turn);
        }
    }
    if !told.id.is_empty() {
        tx.execute(
            "INSERT INTO roka_hooks.delivery (id, hook_id, change_id, kind, record_id, op, version, at, turn, state, next_at)
             SELECT t.id, h.id, t.change_id, t.kind, t.record_id, t.op, t.version, t.at, coalesce(t.turn, 0), CASE WHEN h.on_since IS NULL THEN 'held' ELSE 'waiting' END, $5
             FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::bigint[], $6::text[], $7::uuid[], $8::text[], $9::timestamptz[], $10::bigint[]) AS t (id, hook_id, change_id, version, kind, record_id, op, at, turn)
             JOIN roka_hooks.hook h ON h.id = t.hook_id ON CONFLICT DO NOTHING",
            &[&told.id, &told.hook, &told.change, &told.version, &tx.now(), &told.kind, &told.record, &told.op, &told.at, &told.turn],
        )
        .await?;
    }
    for hook in hooks.iter().filter(|h| h.active) {
        if told.hook.contains(&hook.id.uuid()) {
            let at = hook.rests_until.unwrap_or(tx.now()).max(tx.now());
            tx.enqueue_at(Send { hook: hook.id }, at)?;
        }
    }
    Ok(more)
}

/// Where the database was put back from a copy into another cluster, which counts its transactions anew from below the numbers the
/// copy brought along, how far was read is said by what was read last, before the lines of the audit are all put to moment 0
/// (`roka.rebase_xids`): nothing that was not told yet is passed by, and what was told long ago is not told again.
pub async fn after_a_copy(cx: &Context) -> Result<()> {
    let action = Action {
        audited: false,
        ..Action::new("hooks.tail")
    };
    cx.transaction(&Caller::system("hooks"), &action, |tx| async move {
        tx.execute(
            "WITH c AS (SELECT xid, change_id FROM roka_hooks.cursor WHERE name = 'out' AND xid > '0'::xid8 FOR UPDATE),
             here AS (SELECT pg_snapshot_xmax(pg_current_snapshot()) AS xid),
             last AS (SELECT xid, id FROM roka.audit WHERE op IS NOT NULL ORDER BY xid DESC, id DESC LIMIT 1),
             rest AS MATERIALIZED (SELECT a.id FROM c JOIN roka.audit a ON a.op IS NOT NULL AND (a.xid, a.id) > (c.xid, c.change_id)),
             first AS (SELECT id FROM rest ORDER BY id LIMIT 1),
             done AS (SELECT id FROM (
               (SELECT a.id FROM roka.audit a WHERE NOT EXISTS (SELECT FROM first) OR a.id < (SELECT id FROM first) ORDER BY a.id DESC LIMIT 1)
               UNION ALL (SELECT high FROM roka_cold.block WHERE kind = 'audit' AND (NOT EXISTS (SELECT FROM first) OR high < (SELECT id FROM first)) ORDER BY high DESC LIMIT 1)) d (id) ORDER BY id DESC LIMIT 1)
             UPDATE roka_hooks.cursor SET
               xid = CASE WHEN last.xid < here.xid THEN last.xid ELSE '0' END,
               change_id = coalesce(CASE WHEN last.xid < here.xid THEN last.id ELSE (SELECT id FROM done) END, '00000000-0000-0000-0000-000000000000')
             FROM c, here LEFT JOIN last ON true WHERE name = 'out' AND (c.xid > here.xid OR last.xid >= here.xid)",
            &[],
        )
        .await?;
        Ok(())
    })
    .await
}

#[derive(Default)]
struct Told {
    id: Vec<Uuid>,
    hook: Vec<Uuid>,
    change: Vec<Uuid>,
    version: Vec<Option<i64>>,
    kind: Vec<String>,
    record: Vec<Uuid>,
    op: Vec<String>,
    at: Vec<Timestamp>,
    turn: Vec<Option<i64>>,
}

pub(crate) fn version_of(column: Option<&str>, op: &str, changes: Option<&Value>) -> Option<i64> {
    let pair = changes?.get(column?)?;
    let at = usize::from(op != "delete");
    pair.get(at)?.as_i64()
}
