//! Who did which step of a record, and when: for who asks ([`crate::Operation::signed`]), and for two that one person does not both do
//! ([`Resource::apart`]). It is kept beside the record, for as long as there is one: the audit is not asked, for what it knows goes after
//! so many days, and nobody would have done anything then.

use std::collections::{BTreeMap, HashMap};

use jiff::Timestamp;
use roka_database::Batch;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use crate::{
    Account, Id, NotHe, Operation, Params, Reader, Refusal, Resource, Result, Rule, Schema, Tx,
    rule::YES,
};

/// The step of making a record, whichever way it was made: `&[(MADE, "approve")]`.
pub const MADE: &str = "made";
/// With what whoever did the one is refused who comes to do the other (403).
pub const SAME: &str = "done_by_the_same";

/// The steps whoever did does not do this one, by what the kind says.
pub(crate) fn others<T: Resource>(step: &str) -> Vec<&'static str> {
    let both = |(a, b): &(&'static str, &'static str)| [(*a, *b), (*b, *a)];
    let all = T::apart().iter().flat_map(both);
    all.filter(|(one, _)| *one == step)
        .map(|(_, other)| other)
        .collect()
}

/// That neither he nor the one he does it for did any of these.
pub(crate) fn not_by_him<T: Resource>(steps: Vec<&'static str>) -> Rule<T> {
    let did = NotHe::Steps(T::NAME, steps.clone());
    let says = move |asked: &mut crate::Asked<'_>| {
        // Of all who may, those who did are left out by `did`.
        let me = asked.caller.account;
        let Some(me) = me.filter(|_| asked.somebody.is_none()) else {
            return YES.to_owned();
        };
        let whose: Vec<Id<Account>> = std::iter::once(me).chain(asked.as_whom()).collect();
        let (kind, these) = (asked.params.add(T::NAME), asked.params.add(steps.clone()));
        let whose = asked.params.add(whose);
        format!(
            "NOT EXISTS (SELECT FROM roka.step s WHERE s.kind = {kind} AND s.record_id = {}id AND s.step = ANY ({these}) AND s.account_id = ANY ({whose}))",
            asked.prefix
        )
    };
    // It is by the record that it is looked up, by the key of that table.
    Rule::new(Vec::new(), says).looks_at([]).not_letting(did)
}

/// A step of a record that was done: the last time it was, where it was done more than once ([`Operation::signed`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Did {
    /// That of the operation.
    pub name: String,
    /// By whose right.
    pub account_id: Id<Account>,
    /// Who did it, where that is somebody else: one who stood in for him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_id: Option<Id<Account>>,
    pub at: Timestamp,
}

impl Schema for Did {
    fn schema() -> Json {
        json!({"type": "object", "title": "Did", "required": ["name", "account_id", "at"], "properties": {
            "name": {"type": "string", "description": "That of the operation, as in can."},
            "account_id": Id::<Account>::schema(),
            "acting_id": {"type": "string", "format": "uuid", "description": "Who did it, where that is somebody else: one who stood in for the account; left out otherwise."},
            "at": Timestamp::schema()
        }})
    }
}

/// The operations of a kind of which it is told who did them.
fn signed<T: Resource>(operations: &[Operation<T>]) -> Vec<&'static str> {
    let signed = operations.iter().filter(|one| one.signed);
    signed.map(|one| one.name).collect()
}

/// SQL of the steps done of the record that stands there, as JSON, in the order in which they were; none where the kind tells of none.
pub(crate) fn done_of<T: Resource>(
    operations: &[Operation<T>],
    prefix: &str,
    params: &mut Params,
) -> Option<String> {
    let signed = signed(operations);
    if signed.is_empty() {
        return None;
    }
    let (kind, signed) = (params.add(T::NAME), params.add(signed));
    // Who stood in for another has a row of his own, for what he is kept from: what was done is told by that of the other. Of what has no time
    // is only known that it was done.
    Some(format!(
        "(SELECT coalesce(jsonb_agg(d ORDER BY d.at), '[]') FROM (SELECT DISTINCT ON (s.step) s.step AS name, s.account_id, s.acting_id, s.at FROM roka.step s WHERE s.kind = {kind} AND s.record_id = {prefix}id AND s.step = ANY ({signed}) AND s.at IS NOT NULL AND s.acting_id IS DISTINCT FROM s.account_id ORDER BY s.step, s.at DESC) d)"
    ))
}

impl Reader {
    /// Who did which step of these records, and when: of those he sees, each with the steps its kind tells of ([`Operation::signed`]), in the order
    /// in which they were done. One that is opened has them with it ([`crate::Opened::done`]).
    pub async fn done<T: Resource>(&self, ids: &[Id<T>]) -> Result<HashMap<Id<T>, Vec<Did>>> {
        self.known::<T>()?;
        self.watch_these::<T>(ids.iter().map(|id| id.uuid()));
        let mut params = Params::default();
        let these = params.add(ids.to_vec());
        let Some(done) = done_of(&T::operations(), &format!("{}.", T::TABLE), &mut params) else {
            let kind = T::NAME;
            return Err(anyhow::anyhow!(
                "it is asked who did what to a {kind}, and none of its operations tells that: Operation::signed"
            )
            .into());
        };
        let visible = self.rule(&T::visible(), &mut params);
        let sql = format!(
            "SELECT id, {done} FROM {} WHERE id = ANY ({these}) AND {visible}",
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let uuids: Vec<_> = ids.iter().map(|id| id.uuid()).collect();
        let rows = self.rows_about(T::TABLE, &uuids, &sql, &with).await?;
        let each = rows.iter().map(|row| {
            let done: Json = row.try_get(1)?;
            Ok((row.try_get(0)?, serde_json::from_value(done)?))
        });
        each.collect()
    }
}

/// What is wrong with the steps a kind keeps apart, or lets come to nothing.
pub(crate) fn wrong<T: Resource>(operations: &[Operation<T>]) -> Option<String> {
    let is_one = |step: &str| step == MADE || operations.iter().any(|one| one.name == step);
    let is_kept = |step: &str| {
        let one = operations.iter().find(|one| one.name == step);
        one.is_some_and(|one| one.signed || !others::<T>(step).is_empty())
    };
    for one in operations {
        if let Some(none) = one.undoes.iter().find(|step| !is_kept(step)) {
            return Some(format!(
                "the operation {} undoes {none}, of which nothing is kept: Operation::signed, or Resource::apart",
                one.name
            ));
        }
    }
    T::apart().iter().find_map(|(a, b)| {
        if a == b {
            return Some(format!("{} keeps {a} apart from itself", T::NAME));
        }
        let none = [a, b].into_iter().find(|step| !is_one(step))?;
        Some(format!(
            "{} keeps apart {none}, which is not among what can be done with it: Resource::operations",
            T::NAME
        ))
    })
}

/// The steps done here, by the table, the record and the name, each with whether it is written already.
pub(super) type Steps = BTreeMap<(&'static str, Uuid), Done>;

#[derive(Clone)]
pub(crate) struct Done {
    pub(super) kind: &'static str,
    pub(super) steps: BTreeMap<&'static str, bool>,
    /// What was done before and came to nothing here, before any of those steps.
    undone: BTreeMap<&'static str, bool>,
    /// To save it does something, though nothing in the record itself is another.
    pub(super) counts: bool,
}

impl Tx {
    /// He made it.
    pub(super) fn has_made<T: Resource>(&self, ids: &[Uuid]) {
        if others::<T>(MADE).is_empty() || self.caller().account.is_none() {
            return;
        }
        for id in ids {
            self.steps_of::<T, _>(*id, |done| done.steps.insert(MADE, false));
        }
    }

    /// He locked it to do this: a step that is done once this transaction has changed something; one that is signed, or undoes others, once
    /// the record is saved. One kept apart from it that was done before is known to the database; one done here, only here.
    pub(super) fn does_step<T: Resource>(&self, id: Uuid, operation: &Operation<T>) -> Result<()> {
        let (step, others) = (operation.name, others::<T>(operation.name));
        if !operation.undoes.is_empty() {
            self.steps_of::<T, _>(id, |done| {
                done.counts = true;
                for step in &operation.undoes {
                    done.steps.remove(step);
                    done.undone.insert(step, false);
                }
            });
        }
        if (others.is_empty() && !operation.signed) || self.caller().account.is_none() {
            return Ok(());
        }
        let not_he = self.steps_of::<T, _>(id, |done| {
            let not_he = others.iter().any(|other| done.steps.contains_key(other));
            if !not_he {
                done.counts |= operation.signed;
                done.steps.entry(step).or_insert(false);
            }
            not_he
        });
        if not_he {
            return Err(Refusal::new(403, SAME).into());
        }
        Ok(())
    }

    /// Whether something is done by saving it as it was: who did it is what there is to keep.
    pub(super) fn counts<T: Resource>(&self, id: Uuid) -> bool {
        let changes = self.changes();
        let done = changes.steps.get(&(T::TABLE, id));
        done.is_some_and(|done| done.counts)
    }

    fn steps_of<T: Resource, O>(&self, id: Uuid, with: impl FnOnce(&mut Done) -> O) -> O {
        let mut changes = self.changes();
        let done = changes.steps.entry((T::TABLE, id)).or_insert_with(|| Done {
            kind: T::NAME,
            steps: BTreeMap::new(),
            undone: BTreeMap::new(),
            counts: false,
        });
        with(done)
    }

    /// Has what was done of these records written with what is sent, so that whatever is read here afterwards goes by it. None: of all.
    /// Each by his account, and by that of whom he did it for.
    pub(super) fn write_steps(&self, of: Option<(&'static str, &[Uuid])>, batch: &mut Batch) {
        let (mut undone, mut written) = (Rows::default(), Rows::default());
        let (mut accounts, mut acting) = (vec![], vec![]);
        let first = self.by_first_right().of;
        let mut changes = self.changes();
        let changes = &mut *changes;
        for ((table, id), done) in &mut changes.steps {
            if of.is_some_and(|(its, these)| its != *table || !these.contains(id)) {
                continue;
            }
            for (step, there) in &mut done.undone {
                if !std::mem::replace(there, true) {
                    undone.add(done.kind, *id, step);
                }
            }
            let Some(me) = self.caller().account else {
                continue;
            };
            let of = changes.by_right.get(&(*table, *id));
            let of = of.map_or(first, |by| by.of);
            for (step, there) in &mut done.steps {
                if std::mem::replace(there, true) {
                    continue;
                }
                for account in std::iter::once(me).chain(of) {
                    written.add(done.kind, *id, step);
                    accounts.push(account);
                    acting.push(of.map(|_| me));
                }
            }
        }
        if !undone.ids.is_empty() {
            batch.change(
                "steps undone",
                None,
                "DELETE FROM roka.step s USING unnest($1::text[], $2::uuid[], $3::text[]) AS t (kind, record_id, step) WHERE (s.kind, s.record_id, s.step) = (t.kind, t.record_id, t.step)",
                vec![
                    Box::new(undone.kinds),
                    Box::new(undone.ids),
                    Box::new(undone.names),
                ],
            );
        }
        if !written.ids.is_empty() {
            batch.change(
                "steps",
                None,
                "INSERT INTO roka.step (kind, record_id, step, account_id, acting_id, at) SELECT *, $6 FROM unnest($1::text[], $2::uuid[], $3::text[], $4::uuid[], $5::uuid[]) ON CONFLICT (kind, record_id, step, account_id) DO UPDATE SET acting_id = excluded.acting_id, at = excluded.at",
                vec![
                    Box::new(written.kinds),
                    Box::new(written.ids),
                    Box::new(written.names),
                    Box::new(accounts),
                    Box::new(acting),
                    Box::new(self.now()),
                ],
            );
        }
    }
}

/// Which steps of which records, column by column.
#[derive(Default)]
struct Rows {
    kinds: Vec<&'static str>,
    ids: Vec<Uuid>,
    names: Vec<&'static str>,
}
impl Rows {
    fn add(&mut self, kind: &'static str, id: Uuid, step: &'static str) {
        self.kinds.push(kind);
        self.ids.push(id);
        self.names.push(step);
    }
}
