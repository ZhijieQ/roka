//! Looking up in the audit what was done: for whoever may see all that happens in the system. Each time it is asked, each page too,
//! is in the audit itself before anything is shown. It says which record, what was done and how it came out; not what changed in
//! it: whoever wants to know opens the record, where its own rule says what he sees. Of what is no record one can open (a setting, a
//! role, a hook) the line itself says what was done to it.

use std::sync::Arc;

use jiff::{Timestamp, civil::Date};
use roka_core::{
    __private::{BytesMut, IsNull, SqlError, ToSql, Type},
    Account, Choice, Cut, Event, Fault, Grant, History, Id, InOrder, Outcome, Over, PartAsked,
    Permission, Reader, Reads, Record, Refusal, Result, Schema,
};
use roka_permissions::Permissions;
use roka_web::{Json, Module, Query, SIGNED_IN, get};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_postgres::types::{self, FromSql, to_sql_checked};
use uuid::Uuid;

/// To look up what anybody did: over everything or not at all, for the audit is of the whole system.
pub const READ_AUDIT: Permission =
    Permission::new("audit.read", "Look up what was done, by anybody");

/// The name of it in the audit.
const SEARCH: &str = "audit.search";

pub(crate) fn module() -> Module {
    crate::proof::added_to(Module::new("audit").routes([
        get("/api/audit", READ_AUDIT, search).named("search"),
        get("/api/history", SIGNED_IN, history),
    ]))
}

/// Of which record.
#[derive(Deserialize, Schema)]
struct Which {
    /// `order`.
    #[check(length = 1..=100)]
    kind: String,
    record_id: Uuid,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    around: Option<String>,
}

/// What was done to one record, the newest first, for whom its kind lets see it ([`roka_core::Resource::history`]).
async fn history(db: Reader, Query(which): Query<Which>) -> Result<Json<History>> {
    let kind = db.context().kinds.get(&which.kind);
    let kind = kind.ok_or_else(Refusal::not_found)?;
    let part = PartAsked {
        limit: which.limit,
        cursor: which.cursor,
        around: which.around,
    };
    (kind.history)(db.clone(), which.record_id, part)
        .await
        .map(Json)
}

/// One line of the audit, for its id.
enum Line {}

/// How it came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Came {
    Done,
    Refused,
    Failed,
}

/// How it was done ([`roka_core::Way`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Through {
    Person,
    Program,
    Assistant,
    System,
}

/// What is looked for: all of it has to fit.
#[derive(Serialize, Deserialize, Schema)]
struct Sought {
    /// What this account did, and what was tried to get into it.
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<Id<Account>>,
    /// What was done, any of these: `orders.refund`; `order:refund` is whatever ends so and was done to such a record.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(items = 1..=500)]
    action: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<Came>,
    /// What sort of record it was done to: `order`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = 1..=100)]
    kind: Option<String>,
    /// And which one.
    #[serde(skip_serializing_if = "Option::is_none")]
    record_id: Option<Uuid>,
    /// From this day on, where the system is (`APP_TIME_ZONE`).
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<Date>,
    /// To this day, all of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<Date>,
    /// 50 where nothing is said.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    #[serde(skip_serializing_if = "Option::is_none")]
    around: Option<String>,
}

/// What was done, or was not.
#[derive(Serialize, Schema, Record)]
#[schema(name = "AuditFound")]
struct Found {
    id: Id<Line>,
    at: Timestamp,
    action: String,
    outcome: Came,
    /// Why not.
    codes: Vec<String>,
    /// By whose right it was done.
    account_id: Option<Id<Account>>,
    /// How that account is called now; none once it is closed.
    account: Option<String>,
    /// Who it was in truth, where he looked as that account.
    #[serde(skip_serializing_if = "Option::is_none")]
    acting_id: Option<Id<Account>>,
    way: Through,
    /// The key of the program, or the assistant.
    key_id: Option<Uuid>,
    /// What had the system do it.
    cause: String,
    kind: Option<String>,
    record_id: Option<Uuid>,
    /// What became of the record: `insert`, `update`, `delete`; none where it was only about it.
    op: Option<String>,
    by: InFull,
    /// What was said of it where it was done, and there is no record to open: which setting, from what to what.
    #[serde(skip_serializing_if = "Option::is_none")]
    said: Option<serde_json::Value>,
    /// The same number as in the log.
    trace: Option<Uuid>,
}

/// By what right it was done, whatever has become of that since.
#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
#[schema(name = "AuditBy")]
struct InFull {
    /// The grants by which he could, or whom he did it for, the tightest first; none where it took none.
    grants: Vec<ItsGrant>,
    /// Where he stood in for that account: by which stand-in.
    stand_ins: Vec<ItsStandIn>,
    /// What the key is called he came with, or the assistant; none where there was none, or it is no more.
    key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
#[schema(name = "AuditGrant")]
struct ItsGrant {
    id: Id<Grant>,
    account_id: Id<Account>,
    role: String,
    /// What the role is called now.
    title: String,
    /// It was made here, or given another title than the program has for it.
    renamed: bool,
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// In the place and all within it; else in the place alone.
    below: bool,
    until: Option<Timestamp>,
    /// None: the system.
    given_by: Option<Id<Account>>,
    given_at: Timestamp,
    /// When it was taken back, or another took its place.
    ended_at: Option<Timestamp>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
#[schema(name = "AuditStandIn")]
struct ItsStandIn {
    id: Uuid,
    begins_at: Timestamp,
    until: Timestamp,
    /// None: the system.
    given_by: Option<Id<Account>>,
}

/// As the database puts it together, out of a line `h`.
const IN_FULL: &str = "json_build_object(
 'grants', (SELECT coalesce(json_agg(json_build_object('id', g.id, 'account_id', g.account_id, 'role', g.role, 'title', coalesce(r.title, g.role), 'renamed', false, 'scope', g.scope, 'place_kind', g.place_kind, 'place_id', g.place_id, 'below', g.below, 'until', g.until, 'given_by', g.given_by, 'given_at', g.given_at, 'ended_at', g.ended_at) ORDER BY o.nth), '[]')
   FROM unnest(h.grants) WITH ORDINALITY o (id, nth) JOIN roka_permissions.grant g ON g.id = o.id LEFT JOIN roka_permissions.role r ON r.name = g.role),
 'stand_ins', (SELECT coalesce(json_agg(json_build_object('id', s.id, 'begins_at', s.begins_at, 'until', s.until, 'given_by', s.given_by) ORDER BY s.id), '[]')
   FROM roka_permissions.stand_in s WHERE s.by_id = h.acting_id AND s.for_id = h.account_id AND s.begins_at <= h.at AND s.until > h.at AND (s.ended_at IS NULL OR s.ended_at >= h.at)
   AND EXISTS (SELECT FROM roka_permissions.grant g WHERE g.id = ANY (h.grants) AND g.role = ANY (s.roles))),
 'key', (SELECT s.name FROM roka_accounts.session s WHERE s.id = h.key_id))";

impl<'a> FromSql<'a> for InFull {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> std::result::Result<Self, SqlError> {
        types::Json::from_sql(ty, raw).map(|types::Json(it)| it)
    }
    fn accepts(ty: &Type) -> bool {
        <types::Json<Self> as FromSql>::accepts(ty)
    }
}
impl ToSql for InFull {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> std::result::Result<IsNull, SqlError> {
        types::Json(self).to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <types::Json<Self> as ToSql>::accepts(ty)
    }
    to_sql_checked!();
}
impl roka_core::Single for InFull {}

#[derive(Serialize, Schema)]
#[schema(name = "AuditPage")]
struct FoundPage {
    data: Vec<Found>,
    /// Asked around a place: which of these it is, from 0 on; as many as there are where nothing comes after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<usize>,
    /// What comes right before these, in the same order; left out at the beginning.
    #[serde(skip_serializing_if = "Option::is_none")]
    prev_cursor: Option<String>,
    /// Where it goes on; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

/// The names of what was done, each looked for behind the one before: there are a few hundred at most, and any number of lines.
const NAMED: &str = "WITH RECURSIVE each (action) AS (
   SELECT min(action) FROM roka.audit
   UNION ALL SELECT (SELECT h.action FROM roka.audit h WHERE h.action > each.action ORDER BY h.action LIMIT 1) FROM each WHERE each.action IS NOT NULL)
 SELECT coalesce(array_agg(action), '{}') FROM each WHERE action = ANY ($2) OR substring(action FROM '[^.]*$') = ANY (SELECT split_part(one, ':', 2) FROM unnest($2::text[]) one)";

fn right_below(id: Uuid) -> Uuid {
    Uuid::from_u128(id.as_u128().saturating_sub(1))
}

/// The newest first.
async fn search(db: Reader, Query(mut sought): Query<Sought>) -> Result<Json<FoundPage>> {
    db.require_everywhere(READ_AUDIT)?;
    if let (Some(from), Some(to)) = (sought.from, sought.to)
        && from > to
    {
        return Err(Refusal::invalid(vec![Fault::new("from", "invalid")]).into());
    }
    let cx = db.context();
    // The ids are made from the clock: the days are found by them, without another index.
    let his = db.zone_here().await?.zone;
    let least_of = |day: Date| -> Result<Uuid> {
        let at = day
            .to_datetime(jiff::civil::Time::midnight())
            .to_zoned_datetime(his.clone())?
            .timestamp();
        Ok(roka_values::least(at))
    };
    let from = sought.from.map(least_of).transpose()?;
    let until = match sought.to {
        Some(day) => Some(least_of(day.tomorrow()?)?),
        None => None,
    };
    let part = PartAsked {
        limit: sought.limit.take(),
        cursor: sought.cursor.take(),
        around: sought.around.take(),
    };
    let mut detail = serde_json::to_value(&sought)?;
    let list = format!("audit {detail}");
    let begins = db.begins_at(&list, &part)?;
    if let Some((last, newer)) = begins.goes_on() {
        detail[if newer { "before" } else { "after" }] = json!(last);
    }
    if let Some(place) = &part.around {
        detail["around"] = json!(place);
    }
    // Written before anything is shown: what cannot be written is not shown.
    let asked = Event {
        detail: Some(detail),
        ..Event::new(SEARCH, Outcome::Done)
    };
    cx.recorded(db.caller(), asked).await?;
    // What is done to one of these stands in its own history.
    let records: Vec<&str> = cx.kinds.all().map(|kind| kind.name).collect();
    // Of all that was ever done, by their names, those that may be meant: each is found by the index, and not by reading every line.
    let among = match &sought.action {
        Some(_) => format!("AND h.action = ANY (({NAMED})::text[])"),
        None => String::new(),
    };
    let sql_of = |newer: bool, most: usize| {
        let (how, way) = if newer { (">", "") } else { ("<", " DESC") };
        format!(
            "SELECT h.*, {IN_FULL} AS by FROM (SELECT h.id, h.at, h.action, h.outcome, h.codes, h.account_id, (SELECT value FROM roka_accounts.login l WHERE l.account_id = h.account_id ORDER BY l.kind DESC LIMIT 1) AS account, h.acting_id, h.way, h.key_id, h.cause, h.kind, h.record_id, h.op, CASE WHEN h.outcome = 'done' AND (h.kind IS NULL OR h.kind <> ALL ($8)) THEN h.detail END AS said, h.trace, h.grants
             FROM roka.audit h WHERE ($1::uuid IS NULL OR h.account_id = $1 OR h.acting_id = $1) {among} AND ($2::text[] IS NULL OR h.action = ANY ($2) OR h.kind || ':' || substring(h.action FROM '[^.]*$') = ANY ($2)) AND ($3::text IS NULL OR h.outcome = $3) AND ($4::text IS NULL OR h.kind = $4 AND h.record_id IS NOT NULL) AND ($5::uuid IS NULL OR h.record_id = $5)
             AND ($6::uuid IS NULL OR h.id >= $6) AND ($7::uuid IS NULL OR h.id < $7) AND ($9::uuid IS NULL OR h.id {how} $9) ORDER BY h.id{way} LIMIT {most}) h ORDER BY h.id{way}"
        )
    };
    let with: [&(dyn ToSql + Sync); 8] = [
        &sought.account,
        &sought.action,
        &sought.outcome,
        &sought.kind,
        &sought.record_id,
        &from,
        &until,
        &records,
    ];
    if let Some(record) = sought.record_id {
        db.undo_rows("audit", record).await?;
    }
    let mut came = Vec::new();
    for Reads {
        newer,
        from: at,
        most,
    } in begins.reads()
    {
        let sql = sql_of(newer, most);
        // Behind which it goes on.
        let last = if newer { right_below(at) } else { at };
        // All of one lies together.
        if sought.record_id.is_some() {
            let mut all = with.to_vec();
            all.push(&last);
            came.push((db.all::<Found>(&sql, &all).await?, None));
            continue;
        }
        let (way, after, far) = if newer {
            let after = from.map(right_below).max(Some(last));
            (InOrder::OldestFirst, after, until)
        } else {
            let after = until.into_iter().chain([last]).min();
            (InOrder::NewestFirst, after, from)
        };
        let look = roka_core::Sought {
            way,
            until: far.map(|id| (0, id)),
            names: sought.account.map(|id| id.uuid()),
            ..roka_core::Sought::newest("audit", most).after(after)
        };
        let place = |one: &Found| (0, one.id.uuid());
        let (found, stopped) = db.in_order(look, place, (&sql, &with)).await?;
        came.push((found, stopped.map(|(_, id)| id)));
    }
    let id_of = |one: &Found| Ok(one.id.uuid());
    let Cut {
        mut data,
        at,
        prev_cursor,
        next_cursor,
    } = db.cut(&list, begins, came, id_of)?;
    let roles: Arc<Permissions> = db.shared()?;
    for line in &mut data {
        line.said = line.said.take().and_then(roka_core::said);
        for grant in &mut line.by.grants {
            grant.renamed = roles.renamed(&grant.role, &grant.title);
        }
    }
    Ok(Json(FoundPage {
        data,
        at,
        prev_cursor,
        next_cursor,
    }))
}
