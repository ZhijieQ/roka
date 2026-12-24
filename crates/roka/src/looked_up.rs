//! Looking up in the audit what was done: for whoever may see all that happens in the system. Each time it is asked, each page too,
//! is in the audit itself before anything is shown. It says which record, what was done and how it came out; not what changed in
//! it: whoever wants to know opens the record, where its own rule says what he sees. Of what is no record one can open (a setting, a
//! role, a hook) the line itself says what was done to it.

use jiff::{Timestamp, civil::Date};
use roka_core::{
    Account, Choice, Event, Fault, History, Id, Outcome, Permission, Reader, Record, Refusal,
    Result, Schema,
};
use roka_web::{Json, Module, Query, SIGNED_IN, get};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// To look up what anybody did: over everything or not at all, for the audit is of the whole system.
pub const READ_AUDIT: Permission =
    Permission::new("audit.read", "Look up what was done, by anybody");

const PAGE: usize = 100;
/// The name of it in the audit.
const SEARCH: &str = "audit.search";

pub(crate) fn module() -> Module {
    Module::new("audit").routes([
        get("/api/audit", READ_AUDIT, search).named("search"),
        get("/api/history", SIGNED_IN, history),
    ])
}

/// Of which record.
#[derive(Deserialize, Schema)]
struct Which {
    /// `order`.
    #[check(length = 1..=100)]
    kind: String,
    record_id: Uuid,
    /// The `next` of the page before.
    after: Option<Uuid>,
}

/// What was done to one record, the newest first, for whom its kind lets see it ([`roka_core::Resource::history`]).
async fn history(db: Reader, Query(which): Query<Which>) -> Result<Json<History>> {
    let kind = db.context().kinds.get(&which.kind);
    let kind = kind.ok_or_else(Refusal::not_found)?;
    (kind.history)(db.clone(), which.record_id, which.after)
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
enum By {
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
    /// The `next` of the page before.
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Id<Line>>,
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
    way: By,
    /// The key of the program, or the assistant.
    key_id: Option<Uuid>,
    /// What had the system do it.
    cause: String,
    kind: Option<String>,
    record_id: Option<Uuid>,
    /// What became of the record: `insert`, `update`, `delete`; none where it was only about it.
    op: Option<String>,
    /// The grants by which he could, or whom he did it for (`GET /api/grants/{id}`, those that are over too); none where by no grant.
    grants: Vec<Id<roka_core::Grant>>,
    /// What was said of it where it was done, and there is no record to open: which setting, from what to what.
    #[serde(skip_serializing_if = "Option::is_none")]
    said: Option<serde_json::Value>,
    /// The same number as in the log.
    trace: Option<Uuid>,
}

#[derive(Serialize, Schema)]
#[schema(name = "AuditPage")]
struct FoundPage {
    data: Vec<Found>,
    /// The `after` of the next page; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Id<Line>>,
}

/// The newest first, a hundred at a time.
async fn search(db: Reader, Query(sought): Query<Sought>) -> Result<Json<FoundPage>> {
    db.require_everywhere(READ_AUDIT)?;
    if let (Some(from), Some(to)) = (sought.from, sought.to)
        && from > to
    {
        return Err(Refusal::invalid(vec![Fault::new("from", "invalid")]).into());
    }
    let cx = db.context();
    // The ids are made from the clock: the days are found by them, without another index.
    let his = db.zone_here().await?.zone;
    let begins = |day: Date| -> Result<Uuid> {
        let at = day
            .to_datetime(jiff::civil::Time::midnight())
            .to_zoned_datetime(his.clone())?
            .timestamp();
        Ok(roka_values::least(at))
    };
    let from = sought.from.map(begins).transpose()?;
    let until = match sought.to {
        Some(day) => Some(begins(day.tomorrow()?)?),
        None => None,
    };
    // Written before anything is shown: what cannot be written is not shown.
    let asked = Event {
        detail: Some(serde_json::to_value(&sought)?),
        ..Event::new(SEARCH, Outcome::Done)
    };
    cx.recorded(db.caller(), asked).await?;
    // What is done to one of these stands in its own history.
    let records: Vec<&str> = cx.kinds.all().map(|kind| kind.name).collect();
    let sql = format!(
        "SELECT h.id, h.at, h.action, h.outcome, h.codes, h.account_id, (SELECT value FROM roka_accounts.login l WHERE l.account_id = h.account_id ORDER BY l.kind DESC LIMIT 1) AS account, h.acting_id, h.way, h.key_id, h.cause, h.kind, h.record_id, h.op, CASE WHEN h.outcome = 'done' AND (h.kind IS NULL OR h.kind <> ALL ($9)) THEN h.detail END AS said, h.trace, h.grants
         FROM roka.audit h WHERE ($1::uuid IS NULL OR h.account_id = $1 OR h.acting_id = $1) AND ($2::text[] IS NULL OR h.action = ANY ($2) OR h.kind || ':' || substring(h.action FROM '[^.]*$') = ANY ($2)) AND ($3::text IS NULL OR h.outcome = $3) AND ($4::text IS NULL OR h.kind = $4) AND ($5::uuid IS NULL OR h.record_id = $5)
         AND ($6::uuid IS NULL OR h.id >= $6) AND ($7::uuid IS NULL OR h.id < $7) AND ($8::uuid IS NULL OR h.id < $8) ORDER BY h.id DESC LIMIT {}",
        PAGE + 1
    );
    let mut data: Vec<Found> = db
        .all(
            &sql,
            &[
                &sought.account,
                &sought.action,
                &sought.outcome,
                &sought.kind,
                &sought.record_id,
                &from,
                &until,
                &sought.after,
                &records,
            ],
        )
        .await?;
    let more = data.len() > PAGE;
    data.truncate(PAGE);
    for line in &mut data {
        line.said = line.said.take().and_then(roka_core::said);
    }
    let next = data.last().filter(|_| more).map(|l| l.id);
    Ok(Json(FoundPage { data, next }))
}
