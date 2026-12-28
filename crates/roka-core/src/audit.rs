//! What was done, by whom and from where. It is written in the transaction of what it tells, so that the one is never there
//! without the other; what was refused or failed has no transaction, and is written by itself.

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use roka_database::{Batch, Param};
use serde_json::{Map, Value as Json, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    Action, Caller, Context, Error, Grant, Id, Reader, Result,
    many::MANY,
    proof::{Marked, Proves, Said},
    tx::Touched,
};

const PROVED: &str = "WITH said AS (INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, kind, record_id, changes, detail, address, agent, trace, acting_id, credential, personal_of, personal, op, grants, turn, mark, prints, salt_whence, salt_changes) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, coalesce($23, roka.outside_turn()), $24, $25, $26, $27))
     INSERT INTO roka.audit_waits (id, mark) VALUES ($1, $24)";
const MANY_PROVED: &str = "WITH said AS (INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, address, agent, trace, acting_id, credential, grants, kind, record_id, op, changes, detail, personal_of, personal, turn, mark, prints, salt_whence, salt_changes)
     SELECT id, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, kind, record_id, op, changes, detail, personal_of, CASE WHEN personal IS NOT NULL THEN ARRAY(SELECT jsonb_array_elements_text(personal)) END, coalesce($23, roka.outside_turn()), mark, prints, salt_whence, salt_changes
     FROM unnest($15::uuid[], $16::text[], $17::uuid[], $18::text[], $19::jsonb[], $20::jsonb[], $21::uuid[], $22::jsonb[], $24::bytea[], $25::bytea[], $26::bytea[], $27::bytea[]) AS x (id, kind, record_id, op, changes, detail, personal_of, personal, mark, prints, salt_whence, salt_changes)
     RETURNING id, mark)
     INSERT INTO roka.audit_waits (id, mark) SELECT id, mark FROM said WHERE mark IS NOT NULL";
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
        proves: &Proves,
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
            each.for_each(|one| one.write(into, caller, at, proves));
            return;
        }
        let rows = each.len();
        let mut ids = Vec::with_capacity(rows);
        let (mut kinds, mut records, mut ops) = (Vec::new(), Vec::new(), Vec::new());
        let (mut changes, mut details) = (Vec::new(), Vec::new());
        let (mut owners, mut personal) = (Vec::new(), Vec::new());
        let mut marks = Vec::with_capacity(rows);
        for one in each {
            let id = roka_values::made(at);
            marks.push(one.marked(id, caller, at, proves));
            ids.push(id);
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
        let mut with: Vec<Param> = vec![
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
            Box::new(crate::outside::turn()),
        ];
        if marks.iter().any(Option::is_some) {
            let proved = marks.iter().flatten().count();
            let (mut mark, mut prints) = (Vec::new(), Vec::new());
            let (mut whence, mut own) = (Vec::new(), Vec::new());
            for one in marks {
                let one = one.map(|one| (one.mark, one.prints, one.salt_whence, one.salt_changes));
                let (a, b, c, d) = one.map_or((None, None, None, None), |(a, b, c, d)| {
                    (Some(a), Some(b), Some(c), d)
                });
                mark.push(a);
                prints.push(b);
                whence.push(c);
                own.push(d);
            }
            with.extend([
                Box::new(mark) as Param,
                Box::new(prints),
                Box::new(whence),
                Box::new(own),
            ]);
            into.change("audit", Some(proved as u64), MANY_PROVED, with);
            return;
        }
        into.change(
            "audit",
            Some(rows as u64),
            "INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, address, agent, trace, acting_id, credential, grants, kind, record_id, op, changes, detail, personal_of, personal, turn)
             SELECT id, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, kind, record_id, op, changes, detail, personal_of, CASE WHEN personal IS NOT NULL THEN ARRAY(SELECT jsonb_array_elements_text(personal)) END, coalesce($23, roka.outside_turn())
             FROM unnest($15::uuid[], $16::text[], $17::uuid[], $18::text[], $19::jsonb[], $20::jsonb[], $21::uuid[], $22::jsonb[]) AS x (id, kind, record_id, op, changes, detail, personal_of, personal)",
            with,
        );
    }

    fn marked(&self, id: Uuid, caller: &Caller, at: Timestamp, proves: &Proves) -> Option<Marked> {
        let kind = self.record.map(|(kind, _)| kind);
        let key = proves.key(self.action, kind, at)?;
        let grants: Vec<Uuid> = self.grants.iter().map(|grant| grant.uuid()).collect();
        let said = Said {
            id,
            at,
            action: self.action,
            outcome: self.outcome.as_str(),
            codes: &self.codes,
            account_id: caller.account.map(Id::uuid),
            way: caller.way.as_str(),
            key_id: caller.key,
            cause: &caller.cause,
            kind,
            record_id: self.record.map(|(_, id)| id),
            op: self.op,
            changes: self.changes.as_ref(),
            detail: self.detail.as_ref(),
            address: caller.origin.address,
            agent: &agent(caller),
            trace: caller.origin.trace,
            acting_id: caller.acting.map(Id::uuid),
            credential: credential(caller),
            grants: &grants,
            personal_of: self.personal.as_ref().map(|(of, _)| *of),
            personal: self.personal.as_ref().map(|(_, fields)| fields.as_slice()),
        };
        said.marked(key)
    }

    pub fn write(self, into: &mut Batch, caller: &Caller, at: Timestamp, proves: &Proves) {
        let id = roka_values::made(at);
        let marked = self.marked(id, caller, at, proves);
        let plain = "INSERT INTO roka.audit (id, at, action, outcome, codes, account_id, way, key_id, cause, kind, record_id, changes, detail, address, agent, trace, acting_id, credential, personal_of, personal, op, grants, turn) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, coalesce($23, roka.outside_turn()))";
        let mut with: Vec<Param> = vec![
            Box::new(id),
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
            Box::new(crate::outside::turn()),
        ];
        let sql = match marked {
            None => plain,
            Some(it) => {
                with.extend([
                    Box::new(it.mark) as Param,
                    Box::new(it.prints),
                    Box::new(it.salt_whence),
                    Box::new(it.salt_changes),
                ]);
                PROVED
            }
        };
        into.change("audit", Some(1), sql, with);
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
        event.write(&mut batch, caller, self.now(), &*self.proves().await?);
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
        if let Error::Refused(no) = error
            && let Some((kind, ids)) = no.unseen.as_deref()
            && !no.replayed
        {
            return self.look_for(caller, action, kind, ids).await;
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

    /// Writes down which of these he asked for are there, and out of his sight: of no other is there a line, or anybody could fill
    /// the audit with what he makes up. It is looked at when he has his answer, so that how long that took does not tell it either.
    async fn look_for(&self, caller: &Caller, action: &str, kind: &'static str, ids: &[Uuid]) {
        if caller.account.is_none() {
            return;
        }
        let (cx, caller, action) = (self.clone(), caller.clone(), action.to_owned());
        let ids = ids.to_vec();
        let looks = async move {
            if let Err(error) = cx.unseen_by(&caller, &action, kind, ids).await {
                tracing::error!(%error, action, kind, account = ?caller.account, trace = ?caller.origin.trace, "not in the audit");
            }
        };
        match self.unseen().0.clone().try_acquire_owned() {
            Ok(place) => {
                tokio::spawn(async move {
                    looks.await;
                    drop(place);
                });
            }
            // So much is asked for that is not to be seen that whoever asks waits for it.
            Err(_) => looks.await,
        }
    }

    async fn unseen_by(
        &self,
        caller: &Caller,
        action: &str,
        kind: &'static str,
        ids: Vec<Uuid>,
    ) -> Result<()> {
        let Some(known) = self.kinds.get(kind) else {
            return Ok(());
        };
        let looks = Reader::begin(self, caller.clone(), Action::new(action.to_owned())).await?;
        let mut there = (known.unseen)(looks, ids).await?;
        there.truncate(MOST_UNSEEN);
        if there.is_empty() {
            return Ok(());
        }
        let now = self.now();
        let proves = self.proves().await?;
        let db = self.write.get().await?;
        let lately = now - ONCE_IN;
        let sql = "SELECT record_id FROM roka.audit WHERE kind = $1 AND record_id = ANY ($2) AND id >= $3 AND account_id = $4 AND action = $5 AND outcome = 'refused' AND codes = ARRAY['not_found']";
        let least = roka_values::least(lately);
        let said = db
            .query(sql, &[&kind, &there, &least, &caller.account, &action])
            .await?;
        for row in &said {
            let before: Uuid = row.try_get(0)?;
            there.retain(|id| *id != before);
        }
        let mut batch = Batch::default();
        for id in there {
            Event {
                codes: vec![NOT_FOUND.to_owned()],
                record: Some((kind, id)),
                ..Event::new(action, Outcome::Refused)
            }
            .write(&mut batch, caller, now, &proves);
        }
        batch.alone(&db).await?;
        Ok(())
    }

    /// Waits until all that was asked for and not to be seen is written down: before the program stops, and in a test.
    #[doc(hidden)]
    pub async fn unseen_is_written(&self) {
        let all = self.unseen().0.acquire_many(AT_ONCE).await;
        drop(all);
    }
}

/// So many at once are looked for while nobody waits for it.
const AT_ONCE: u32 = 4;
/// Of what one request named so many at most.
const MOST_UNSEEN: usize = 100;
/// The same asked for again by the same one within so long is one line.
const ONCE_IN: SignedDuration = SignedDuration::from_mins(1);
const NOT_FOUND: &str = "not_found";

#[derive(Debug)]
pub(crate) struct Unseen(Arc<Semaphore>);

impl Default for Unseen {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(AT_ONCE as usize)))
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
