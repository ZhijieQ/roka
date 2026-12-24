//! What was done, by whom and from where. It is written in the transaction of what it tells, so that the one is never there
//! without the other; what was refused or failed has no transaction, and is written by itself.

use jiff::Timestamp;
use roka_database::Batch;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::{Caller, Context, Error, Grant, Id, Result, many::MANY, tx::Touched};

const LONGEST_AGENT: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Refused,
    Failed,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }
}

/// One line of the audit.
#[derive(Clone, Debug)]
pub struct Event<'a> {
    /// `orders.refund`.
    pub action: &'a str,
    pub outcome: Outcome,
    /// Why not.
    pub codes: Vec<String>,
    /// What it was done to.
    pub record: Option<(&'static str, Uuid)>,
    /// Field: what it was before and what it is now.
    pub changes: Option<Json>,
    /// Anything else worth keeping.
    pub detail: Option<Json>,
    /// Whose personal data is in `changes`, and which of them it is.
    pub personal: Option<(Uuid, Vec<String>)>,
    /// What became of the record: `insert`, `update`, `delete`.
    pub op: Option<&'static str>,
    /// The grants that let it be ([`crate::ByRight`]).
    pub grants: Vec<Id<Grant>>,
}

impl<'a> Event<'a> {
    pub fn new(action: &'a str, outcome: Outcome) -> Self {
        Self {
            action,
            outcome,
            codes: Vec::new(),
            record: None,
            changes: None,
            detail: None,
            personal: None,
            op: None,
            grants: Vec::new(),
        }
    }

    /// The same for each record that was touched, with what became of it.
    pub(crate) fn write_each(
        self,
        touched: Vec<Touched>,
        into: &mut Batch,
        caller: &Caller,
        at: Timestamp,
    ) {
        let each = touched.into_iter().map(|one| {
            // Locked past what he sees: why that was right stands beside what became of it.
            let detail = match one.unchecked {
                None => self.detail.clone(),
                Some(why) => {
                    let mut detail = match &self.detail {
                        Some(Json::Object(notes)) => notes.clone(),
                        _ => Map::new(),
                    };
                    detail.insert("roka.unchecked".to_owned(), Json::from(why));
                    Some(Json::Object(detail))
                }
            };
            Event {
                record: Some((one.kind, one.id)),
                changes: one.changes.map(Json::Object),
                personal: one.personal,
                op: one.op,
                detail,
                ..self.clone()
            }
        });
        if each.len() < MANY {
            each.for_each(|one| one.write(into, caller, at));
            return;
        }
        let rows = each.len();
        let mut ids = Vec::with_capacity(rows);
        let (mut kinds, mut records, mut ops) = (Vec::new(), Vec::new(), Vec::new());
        let (mut changes, mut details) = (Vec::new(), Vec::new());
        let (mut owners, mut personal) = (Vec::new(), Vec::new());
        for one in each {
            ids.push(roka_values::made(at));
            let (kind, id) = one.record.unzip();
            kinds.push(kind);
            records.push(id);
            ops.push(one.op);
            changes.push(one.changes);
            details.push(one.detail);
            let (owner, fields) = one.personal.unzip();
            owners.push(owner);
            personal.push(fields.map(Json::from));
        }
        into.change(
            "audit",
            Some(rows as u64),
            "INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, address, agent, trace, acting_id, credential, grants, kind, record_id, op, changes, detail, personal_of, personal)
             SELECT id, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, kind, record_id, op, changes, detail, personal_of, CASE WHEN personal IS NOT NULL THEN ARRAY(SELECT jsonb_array_elements_text(personal)) END
             FROM unnest($15::uuid[], $16::text[], $17::uuid[], $18::text[], $19::jsonb[], $20::jsonb[], $21::uuid[], $22::jsonb[]) AS x (id, kind, record_id, op, changes, detail, personal_of, personal)",
            vec![
                Box::new(at),
                Box::new(self.action.to_owned()),
                Box::new(self.outcome.as_str()),
                Box::new(self.codes),
                Box::new(caller.account),
                Box::new(caller.way.as_str()),
                Box::new(caller.key),
                Box::new(caller.cause.clone()),
                Box::new(caller.origin.address.map(|ip| ip.to_canonical())),
                Box::new(agent(caller)),
                Box::new(caller.origin.trace),
                Box::new(caller.acting),
                Box::new(credential(caller)),
                Box::new(self.grants),
                Box::new(ids),
                Box::new(kinds),
                Box::new(records),
                Box::new(ops),
                Box::new(changes),
                Box::new(details),
                Box::new(owners),
                Box::new(personal),
            ],
        );
    }

    pub fn write(self, into: &mut Batch, caller: &Caller, at: Timestamp) {
        into.change(
            "audit",
            Some(1),
            "INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, kind, record_id, changes, detail, address, agent, trace, acting_id, credential, personal_of, personal, op, grants) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22)",
            vec![
                Box::new(roka_values::made(at)),
                Box::new(at),
                Box::new(self.action.to_owned()),
                Box::new(self.outcome.as_str()),
                Box::new(self.codes),
                Box::new(caller.account),
                Box::new(caller.way.as_str()),
                Box::new(caller.key),
                Box::new(caller.cause.clone()),
                Box::new(self.record.map(|(kind, _)| kind)),
                Box::new(self.record.map(|(_, id)| id)),
                Box::new(self.changes),
                Box::new(self.detail),
                Box::new(caller.origin.address.map(|ip| ip.to_canonical())),
                Box::new(agent(caller)),
                Box::new(caller.origin.trace),
                Box::new(caller.acting),
                Box::new(credential(caller)),
                Box::new(self.personal.as_ref().map(|(of, _)| *of)),
                Box::new(self.personal.map(|(_, fields)| fields)),
                Box::new(self.op),
                Box::new(self.grants),
            ],
        );
    }
}

/// What he came with, as far as it can be kept.
fn agent(caller: &Caller) -> String {
    let agent = caller.origin.agent.chars().take(LONGEST_AGENT);
    agent.map(|c| if c == '\0' { '?' } else { c }).collect()
}

/// What he showed that it is he: the cookie of a session, the token of a device, a key; nothing for the system, or for who is not
/// signed in.
fn credential(caller: &Caller) -> Option<&'static str> {
    if caller.way == crate::Way::Assistant {
        return Some("assistant");
    }
    match (caller.key, &caller.session, caller.bearer) {
        (Some(_), _, _) => Some("key"),
        (None, Some(_), true) => Some("token"),
        (None, Some(_), false) => Some("session"),
        (None, None, _) => None,
    }
}

impl Context {
    /// Writes down what has no transaction of its own. When it cannot be written, that is in the log.
    pub async fn record(&self, caller: &Caller, event: Event<'_>) {
        let action = event.action.to_owned();
        if let Err(error) = self.recorded(caller, event).await {
            tracing::error!(%error, action, account = ?caller.account, trace = ?caller.origin.trace, "not in the audit");
        }
    }

    /// Writes down what has no transaction of its own, or says it could not: for what may only be done once it is written.
    pub async fn recorded(&self, caller: &Caller, event: Event<'_>) -> Result<()> {
        let mut batch = Batch::default();
        event.write(&mut batch, caller, self.now());
        let db = self.write.get().await?;
        batch.alone(&db).await?;
        Ok(())
    }

    /// Writes down that something was refused for want of a right, or, of what would have changed something, that the program
    /// failed at it. Other refusals are everyday things.
    pub async fn record_error(&self, caller: &Caller, action: &str, writes: bool, error: &Error) {
        if error.is_noted() {
            return;
        }
        let event = match error {
            Error::Refused(no) if no.status == 403 => {
                let codes = [&no.code, &no.reason, &no.permission];
                let codes = codes.into_iter().filter(|c| !c.is_empty()).cloned();
                Event {
                    codes: codes.collect(),
                    ..Event::new(action, Outcome::Refused)
                }
            }
            Error::Failed(_) if writes => Event::new(action, Outcome::Failed),
            Error::Refused(_) | Error::Failed(_) => return,
        };
        self.record(caller, event).await;
    }
}

/// What a record was before it went, field by field: secrets as nothing.
pub(crate) fn gone(before: &Json, secret: &[&str]) -> Map<String, Json> {
    let Some(before) = before.as_object() else {
        return Map::new();
    };
    let each = before.iter().map(|(name, was)| {
        let was = if secret.contains(&name.as_str()) {
            &Json::Null
        } else {
            was
        };
        (name.clone(), json!([was, null]))
    });
    each.collect()
}

/// The fields that are another now: `{"status": ["placed", "paid"]}`. Of a secret one only that it is.
pub(crate) fn difference(before: &Json, after: &Json, secret: &[&str]) -> Map<String, Json> {
    let (Some(before), Some(after)) = (before.as_object(), after.as_object()) else {
        return Map::new();
    };
    let mut all = Map::new();
    for (name, now) in after {
        let was = before.get(name).unwrap_or(&Json::Null);
        if was != now {
            let said = if secret.contains(&name.as_str()) {
                json!([null, null])
            } else {
                json!([was, now])
            };
            all.insert(name.clone(), said);
        }
    }
    all
}
