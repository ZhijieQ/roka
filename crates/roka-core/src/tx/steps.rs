//! Two steps of one record that one person does not both do ([`Resource::apart`]). Who did which is kept beside the record, for as long
//! as there is one: the audit is not asked, for what it knows goes after so many days, and nobody would have done anything then.

use std::collections::BTreeMap;

use roka_database::Batch;
use uuid::Uuid;

use crate::{Account, Id, Refusal, Resource, Result, Rule, Tx, rule::YES};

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
    let says = move |asked: &mut crate::Asked<'_>| {
        let Some(me) = asked.caller.account else {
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
    Rule::new(Vec::new(), says).looks_at([])
}

/// What is wrong with the steps a kind keeps apart.
pub(crate) fn wrong<T: Resource>(operations: &[crate::Operation<T>]) -> Option<String> {
    let is_one = |step: &str| step == MADE || operations.iter().any(|one| one.name == step);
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
}

impl Tx {
    /// He made it.
    pub(super) fn has_made<T: Resource>(&self, ids: &[Uuid]) {
        if others::<T>(MADE).is_empty() || self.caller().account.is_none() {
            return;
        }
        for id in ids {
            self.steps_of::<T, _>(*id, |steps| steps.insert(MADE, false));
        }
    }

    /// He locked it to do this: a step that is done once this transaction has changed something. One kept apart from it that was done
    /// before is known to the database; one done here, only here.
    pub(super) fn does_step<T: Resource>(&self, id: Uuid, step: &'static str) -> Result<()> {
        let others = others::<T>(step);
        if others.is_empty() || self.caller().account.is_none() {
            return Ok(());
        }
        let done = self.steps_of::<T, _>(id, |steps| {
            let done = others.iter().any(|other| steps.contains_key(other));
            if !done {
                steps.entry(step).or_insert(false);
            }
            done
        });
        if done {
            return Err(Refusal::new(403, SAME).into());
        }
        Ok(())
    }

    fn steps_of<T: Resource, O>(
        &self,
        id: Uuid,
        with: impl FnOnce(&mut BTreeMap<&'static str, bool>) -> O,
    ) -> O {
        let mut changes = self.changes();
        let done = changes.steps.entry((T::TABLE, id)).or_insert_with(|| Done {
            kind: T::NAME,
            steps: BTreeMap::new(),
        });
        with(&mut done.steps)
    }

    /// Has what was done of these records written with what is sent, so that whatever is read here afterwards goes by it. None: of all.
    /// Each by his account, and by that of whom he did it for.
    pub(super) fn write_steps(&self, of: Option<(&'static str, &[Uuid])>, batch: &mut Batch) {
        let Some(me) = self.caller().account else {
            return;
        };
        let (mut kinds, mut ids, mut names, mut accounts) = (vec![], vec![], vec![], vec![]);
        let first = self.by_first_right().of;
        let mut changes = self.changes();
        let changes = &mut *changes;
        for ((table, id), done) in &mut changes.steps {
            if of.is_some_and(|(its, these)| its != *table || !these.contains(id)) {
                continue;
            }
            let of = changes
                .by_right
                .get(&(*table, *id))
                .map_or(first, |by| by.of);
            for (step, written) in &mut done.steps {
                if std::mem::replace(written, true) {
                    continue;
                }
                for account in std::iter::once(me).chain(of) {
                    kinds.push(done.kind);
                    ids.push(*id);
                    names.push(*step);
                    accounts.push(account);
                }
            }
        }
        if ids.is_empty() {
            return;
        }
        batch.change(
            "steps",
            None,
            "INSERT INTO roka.step (kind, record_id, step, account_id) SELECT * FROM unnest($1::text[], $2::uuid[], $3::text[], $4::uuid[]) ON CONFLICT DO NOTHING",
            vec![
                Box::new(kinds),
                Box::new(ids),
                Box::new(names),
                Box::new(accounts),
            ],
        );
    }
}
