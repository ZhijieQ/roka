//! The conditions over what a transaction changes ([`crate::Whenever`]): what held before, what begins to hold, and what goes on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::anyhow;
use roka_database::Batch;
use uuid::Uuid;

use crate::{Params, Resource, Result, Tx, Watched};

/// So often what goes on may make other conditions hold, one after the other: more is a circle.
const ROUNDS: usize = 50;

/// What a transaction knows of the conditions over what it changes.
#[derive(Clone, Default)]
pub(super) struct Watching {
    /// Whether each held before anything was done to the record here: by the place of the condition and the record.
    held: HashMap<(usize, Uuid), bool>,
    /// The records of which that was asked, by kind.
    asked: HashMap<&'static str, HashSet<Uuid>>,
    /// The records something was done to since the conditions were last asked, by kind.
    moved: BTreeMap<&'static str, BTreeSet<Uuid>>,
}

impl Tx {
    /// Before something is done to records of a kind, or as they are made: what holds of them now is what held before, and it is asked
    /// again at the end.
    pub(super) async fn before_moving<T: Resource>(&self, ids: &[Uuid]) -> Result<()> {
        if !self.context().kinds.is_watched(T::NAME) {
            return Ok(());
        }
        self.held_before(T::NAME, T::TABLE, ids, false).await
    }

    /// Before records of a kind come, change or go: the same of those they name, before or after, which are locked first. `named`
    /// gives what is in a column of them.
    pub(super) async fn before_naming<O: Resource>(
        &self,
        named: impl Fn(&str) -> Vec<Uuid>,
    ) -> Result<()> {
        self.before_naming_of(O::NAME, named).await
    }
    pub(super) async fn before_naming_of(
        &self,
        named_by: &str,
        named: impl Fn(&str) -> Vec<Uuid>,
    ) -> Result<()> {
        for (kind, table, column) in self.context().kinds.looked_at_by(named_by) {
            let ids: BTreeSet<Uuid> = named(column).into_iter().collect();
            let ids: Vec<Uuid> = ids.into_iter().collect();
            self.held_before(kind, table, &ids, true).await?;
        }
        Ok(())
    }

    /// The same where only the ids are known of those that go.
    pub(super) async fn before_going<O: Resource>(&self, ids: &[Uuid]) -> Result<()> {
        for (kind, table, column) in self.context().kinds.looked_at_by(O::NAME) {
            let sql = format!(
                "SELECT DISTINCT {column} FROM {} WHERE id = ANY ($1) AND {column} IS NOT NULL ORDER BY 1",
                O::TABLE
            );
            let rows = self.rows_of(&sql, &[&ids]).await?;
            let ids = rows.iter().map(|row| row.try_get(0));
            let ids: Vec<Uuid> = ids.collect::<Result<_, _>>()?;
            self.held_before(kind, table, &ids, true).await?;
        }
        Ok(())
    }

    async fn held_before(
        &self,
        kind: &'static str,
        table: &'static str,
        ids: &[Uuid],
        lock: bool,
    ) -> Result<()> {
        // Of those it is known of, and of those made here, nothing is asked.
        let anew: Vec<Uuid> = {
            let changes = self.changes();
            let known = changes.watching.asked.get(kind);
            let known = |id: &Uuid| {
                known.is_some_and(|known| known.contains(id))
                    || changes.created.contains(&(table, *id))
            };
            ids.iter().filter(|id| !known(id)).copied().collect()
        };
        let mut before = Vec::new();
        if !anew.is_empty() {
            before = self.hold_now(kind, table, &anew, lock).await?;
        }
        let mut changes = self.changes();
        let watching = &mut changes.watching;
        for (at, holds) in before {
            watching.held.entry(at).or_insert(holds);
        }
        watching.asked.entry(kind).or_default().extend(anew);
        watching.moved.entry(kind).or_default().extend(ids);
        Ok(())
    }

    /// Which of the conditions over a kind hold of these records now, in the order they were said.
    async fn hold_now(
        &self,
        kind: &str,
        table: &'static str,
        ids: &[Uuid],
        lock: bool,
    ) -> Result<Vec<((usize, Uuid), bool)>> {
        let kinds = self.context().kinds.clone();
        let nths = kinds.whenever.iter().enumerate();
        let nths: Vec<_> = nths.filter(|(_, one)| one.kind == kind).collect();
        let mut batch = Batch::default();
        if lock {
            // A statement of its own: what it waited for is seen only by the one after it.
            let sql =
                format!("SELECT FROM {table} WHERE id = ANY ($1) ORDER BY id FOR NO KEY UPDATE");
            batch.change(
                "keep what is looked at",
                None,
                sql,
                vec![Box::new(ids.to_vec())],
            );
        }
        for (_, one) in &nths {
            let mut params = Params::default();
            let these = params.add(ids.to_vec());
            let says = one.asked(self.here(), &mut params);
            let sql = format!("SELECT id FROM {table} WHERE id = ANY ({these}) AND {says}");
            batch.read(one.name(), sql, params.into_vec());
        }
        let got = self.send_batch(batch).await?;
        let mut all = Vec::new();
        for ((nth, _), got) in nths
            .into_iter()
            .zip(got.into_iter().skip(usize::from(lock)))
        {
            let holds: BTreeSet<Uuid> = got
                .rows()
                .iter()
                .map(|row| row.try_get(0))
                .collect::<Result<_, _>>()?;
            all.extend(ids.iter().map(|id| ((nth, *id), holds.contains(id))));
        }
        Ok(all)
    }

    /// Goes on with what began to hold of what was changed, and with what that makes hold, until nothing more does.
    pub(crate) async fn go_on(&self) -> Result<()> {
        let kinds = self.context().kinds.clone();
        self.changes().goes_on = true;
        for _ in 0..ROUNDS {
            let moved = std::mem::take(&mut self.changes().watching.moved);
            let mut now = Vec::new();
            for (kind, ids) in moved {
                let Some(table) = kinds.get(kind).map(|kind| kind.table) else {
                    continue;
                };
                let ids: Vec<Uuid> = ids.into_iter().collect();
                if !ids.is_empty() {
                    now.extend(self.hold_now(kind, table, &ids, false).await?);
                }
            }
            if now.is_empty() {
                return Ok(());
            }
            now.sort_unstable();
            let begins: Vec<_> = {
                let held = &mut self.changes().watching.held;
                let begins = now.into_iter().filter(|(at, holds)| {
                    let before = held.insert(*at, *holds).unwrap_or(false);
                    *holds && !before
                });
                begins.map(|(at, _)| at).collect()
            };
            for (nth, id) in begins {
                let Some(one) = kinds.whenever.get(nth) else {
                    continue;
                };
                if !(one.goes_on)(self.clone(), id).await? {
                    // What went on before it has made it not so.
                    self.changes().watching.held.insert((nth, id), false);
                }
            }
        }
        let names: Vec<_> = kinds.whenever.iter().map(Watched::name).collect();
        Err(anyhow!(
            "what goes on whenever something holds makes the next hold for ever, among {}",
            names.join(", ")
        )
        .into())
    }
}
