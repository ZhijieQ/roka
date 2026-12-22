//! Changing records: locked, made, saved and taken away, one or many in the same number of trips, each with its line in the audit.

use std::collections::{BTreeMap, HashMap};

use anyhow::anyhow;
use jiff::Timestamp;
use roka_database::{Batch, Got, Param};
use serde_json::{Map, Value as Json};
use tokio_postgres::{Row, types::Type};
use uuid::Uuid;

use super::{Touched, locked, read::only_one};
use crate::{
    Column, Fault, Field, Operation, Params, Reader, Record, Refusal, Resource, Result, Rule,
    Topic, Tx, Which, audit::difference, field::select, which::Sight,
};

/// Fields that together are of no two records: [`Tx::insert_or_lock`]. A column, or several: `(Stock::store_id, Stock::product_id)`.
pub trait Key<T> {
    fn columns(self) -> Vec<String>;
}
impl<T, V: Field> Key<T> for Column<T, V> {
    fn columns(self) -> Vec<String> {
        Column::columns(self)
    }
}
macro_rules! keys {
    ($($part:ident $at:tt),*) => {
        impl<T, $($part: Key<T>),*> Key<T> for ($($part,)*) {
            fn columns(self) -> Vec<String> {
                [$(self.$at.columns()),*].concat()
            }
        }
    };
}
keys!(A 0, B 1);
keys!(A 0, B 1, C 2);
keys!(A 0, B 1, C 2, D 3);

/// How the rows of a key are told apart: what is sent to the database for each of its columns.
type KeyOf = Vec<Vec<u8>>;

impl Reader {
    /// The types of the columns of a table, in the order of the fields of its rows.
    pub(super) async fn types<R: Record>(&self, table: &str) -> Result<Vec<Type>> {
        let types = self.0.db.types(&insertion::<R>(table, 1)).await;
        types.map_err(|e| self.failed(e))
    }

    /// Why a rule does not let him, over a record he sees.
    pub(crate) fn lacking<T>(&self, rule: &Rule<T>) -> Refusal {
        match rule.permissions().first() {
            Some(permission) => super::missing(*permission, &self.reach(*permission)),
            None => Refusal::not_allowed("not_yours", ""),
        }
    }
}

impl Tx {
    /// Opens one and keeps it as it is until this transaction is over: whoever wants to change it waits, others may keep it so
    /// too. For what has to stay so because of what is done here (a unit stays open while somebody is put in it). Which one, as
    /// [`Reader::find`] is told.
    pub async fn hold<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<T> {
        self.hold_one(which.into(), Sight::His).await
    }
    /// The same for many; 404 where one named by its id is not there to him.
    pub async fn hold_all<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Vec<T>> {
        self.hold_them(which.into(), Sight::His).await
    }
    pub(super) async fn hold_one<T: Resource>(&self, which: Which<T>, sight: Sight) -> Result<T> {
        self.find_one(which, sight, " FOR SHARE")
            .await?
            .ok_or_else(|| Refusal::not_found().into())
    }
    pub(super) async fn hold_them<T: Resource>(
        &self,
        which: Which<T>,
        sight: Sight,
    ) -> Result<Vec<T>> {
        let named = which.named();
        let found = self.find_them(which, sight, " FOR SHARE").await?;
        all_there(found.len(), named)?;
        Ok(found)
    }

    /// Opens one to change it, if the rule lets the caller: 404 for what he does not see, 403 for what he sees and may not change.
    /// Given an [`Operation`], 422 with its code where the record is not as it has to be for it. Whoever else wants to change it waits
    /// until this transaction is over. Which one, as [`Reader::find`] is told.
    pub async fn lock<T: Resource>(
        &self,
        which: impl Into<Which<T>>,
        operation: impl Into<Operation<T>>,
    ) -> Result<T> {
        self.lock_one(which.into(), &operation.into(), Sight::His, None)
            .await
    }
    /// Opens many to change them, in one trip: all that were named by their ids, or none (404); one that he may not change, or that
    /// is not as it has to be, refuses all. They are locked in the order of their ids, whoever locks them, so that no two wait for
    /// each other. Said by a rule, those are locked for which it holds when their turn comes.
    pub async fn lock_all<T: Resource>(
        &self,
        which: impl Into<Which<T>>,
        operation: impl Into<Operation<T>>,
    ) -> Result<Vec<T>> {
        self.lock_them(which.into(), &operation.into(), Sight::His, None)
            .await
    }

    pub(super) async fn lock_one<T: Resource>(
        &self,
        which: Which<T>,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<T> {
        const { is_written::<T>() };
        let mut found = self
            .lock_them(which.only_one(), operation, sight, why)
            .await?;
        only_one(&found)?;
        found.pop().ok_or_else(|| Refusal::not_found().into())
    }

    pub(super) async fn lock_them<T: Resource>(
        &self,
        which: Which<T>,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<Vec<T>> {
        const { is_written::<T>() };
        let mut params = Params::default();
        let meant = self.meant(&which, sight, &mut params)?;
        let columns = self.asked_of(operation, sight, &mut params)?;
        let table = T::TABLE;
        let sql = if which.is_sorted() {
            // Locked in the order of their ids all the same.
            let first = if which.is_limited() {
                format!(
                    " AND id IN (SELECT id FROM {table} WHERE {meant}{})",
                    which.tail()
                )
            } else {
                String::new()
            };
            format!(
                "WITH locked AS MATERIALIZED (SELECT {columns} FROM {table} WHERE {meant}{first} ORDER BY id FOR NO KEY UPDATE) SELECT * FROM locked ORDER BY {}",
                which.order()
            )
        } else {
            format!(
                "SELECT {columns} FROM {table} WHERE {meant}{} FOR NO KEY UPDATE",
                which.tail()
            )
        };
        let rows = self
            .rows_of(&sql, &params.refs().collect::<Vec<_>>())
            .await?;
        all_there(rows.len(), which.named())?;
        rows.iter()
            .map(|row| self.locked(row, operation, sight, why))
            .collect()
    }

    /// The columns of a record to be locked, and behind them whether each thing the operation asks of it holds.
    fn asked_of<T: Resource>(
        &self,
        operation: &Operation<T>,
        sight: Sight,
        params: &mut Params,
    ) -> Result<String> {
        let mut all = vec![select::<T>(self, params, true, sight == Sight::Whole)];
        all.push(format!(
            "({}) IS TRUE AS allowed",
            self.rule(&operation.who, "", params)
        ));
        for (nth, when) in operation.when.iter().enumerate() {
            let holds = self.rule(&when.holds, "", params);
            all.push(format!("({holds}) IS TRUE AS \"when {nth}\""));
        }
        for field in &operation.given {
            // One it does not name as only for some is a mistake of the code: refused, not let through.
            let only = operation.only.iter().find(|(name, _)| name == field);
            let (_, who) =
                only.ok_or_else(|| anyhow!("{} asks nobody apart for {field}", operation.name))?;
            let who = self.rule(who, "", params);
            all.push(format!("({who}) IS TRUE AS \"only {field}\""));
        }
        Ok(all.join(", "))
    }

    /// A row read by [`Tx::asked_of`] is this transaction's to change, if the operation lets him.
    fn locked<T: Resource>(
        &self,
        row: &Row,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<T> {
        let holds = |name: String| row.try_get::<_, bool>(name.as_str());
        if !holds("allowed".to_owned())? {
            return Err(self.lacking(&operation.who).into());
        }
        let mut not_for_him = Vec::new();
        for field in &operation.given {
            if !holds(format!("only {field}"))? {
                not_for_him.push(*field);
            }
        }
        if !not_for_him.is_empty() {
            return Err(not_his_fields(not_for_him));
        }
        let it = T::read(row)?;
        let id = identified(&it)?;
        let mut before = serde_json::to_value(&it)?;
        if let Some(version) = T::version() {
            let was: i64 = row.try_get("roka version")?;
            if let Some(expected) = &self.0.action.if_match
                && expected.ids.contains(&id)
                && self.changes().matched.insert(id)
                && expected.version != was
            {
                return Err(Refusal::conflict("changed_meanwhile").into());
            }
            if let Some(field) = before.get_mut(version.name) {
                *field = Json::from(was);
            }
        }
        for (nth, when) in operation.when.iter().enumerate() {
            if !holds(format!("when {nth}"))? {
                return Err(crate::refuse(when.code));
            }
        }
        let mut not_his = Vec::new();
        for rule in T::fields_seen().into_iter().filter(|_| sight == Sight::His) {
            if !holds(format!("may {}", rule.name()))? {
                not_his.push(rule.name());
            }
        }
        self.mine(T::TABLE, id);
        let mut changes = self.changes();
        changes.before.insert((T::TABLE, id), before);
        changes.not_his.insert((T::TABLE, id), not_his);
        if let Some(why) = why {
            changes.unchecked.insert((T::TABLE, id), why);
        }
        Ok(it)
    }

    /// Puts something new into its table. It is in the audit, and told to whoever looks.
    pub async fn insert<T: Resource>(&self, it: &T) -> Result<()> {
        self.insert_all(std::slice::from_ref(it)).await
    }
    /// The same for many, in one trip.
    pub async fn insert_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        const { is_written::<T>() };
        self.known::<T>()?;
        let ids = all.iter().map(identified).collect::<Result<Vec<_>>>()?;
        // Made in this transaction, they are this transaction's to change: nobody else sees them before the commit. Known before
        // they are sent, for their parts may go with them; where they come to nothing, so does the whole transaction.
        for id in &ids {
            self.changes().created.insert((T::TABLE, *id));
            self.mine(T::TABLE, *id);
        }
        self.send_changes(rows_into(T::TABLE, all, "")).await?;
        for id in ids {
            self.touched::<T>(id, None, None, "insert");
        }
        Ok(())
    }

    /// Makes a record, or opens the one that is there already with the same `key` to change it: `insert_or_lock(&empty,
    /// (Stock::store_id, Stock::product_id), may(COUNT))`. The key needs an index that lets no two have it. One made here is given
    /// back as it was given, the operation is not asked of it; of one that is there it is, as [`Tx::lock`] does.
    /// Of two who come at once one makes it, and the other waits for him and gets his.
    pub async fn insert_or_lock<T: Resource>(
        &self,
        it: &T,
        key: impl Key<T>,
        operation: impl Into<Operation<T>>,
    ) -> Result<T> {
        self.make_or_lock(
            std::slice::from_ref(it),
            key.columns(),
            &operation.into(),
            Sight::His,
            None,
        )
        .await?
        .pop()
        .ok_or_else(|| Refusal::not_found().into())
    }
    /// The same for many, in one trip, given back in the order they were given. Two of them with the same key are a mistake of
    /// the code.
    pub async fn insert_or_lock_all<T: Resource>(
        &self,
        all: &[T],
        key: impl Key<T>,
        operation: impl Into<Operation<T>>,
    ) -> Result<Vec<T>> {
        self.make_or_lock(all, key.columns(), &operation.into(), Sight::His, None)
            .await
    }

    pub(super) async fn make_or_lock<T: Resource>(
        &self,
        all: &[T],
        key: Vec<String>,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<Vec<T>> {
        const { is_written::<T>() };
        self.known::<T>()?;
        self.watch_these::<T>(
            all.iter()
                .map(identified)
                .collect::<Result<Vec<_>>>()?
                .into_iter(),
        );
        let types = self.types::<T>(T::TABLE).await?;
        let at: Vec<usize> = (0..types.len())
            .filter(|nth| key.contains(&T::columns()[*nth]))
            .collect();
        let key_of = |it: &T| -> Result<KeyOf> {
            let columns = at.iter().map(|nth| types[*nth].clone());
            let key: Option<KeyOf> =
                written(keyed(it, &at), columns).and_then(|values| values.into_iter().collect());
            key.ok_or_else(|| {
                anyhow!(
                    "a {} without all of its key ({})",
                    T::NAME,
                    key_names::<T>(&at)
                )
                .into()
            })
        };
        let keys = all.iter().map(key_of).collect::<Result<Vec<_>>>()?;
        // In the order of their keys, whoever makes them, so that no two wait for each other.
        let mut wanted: BTreeMap<&KeyOf, &T> = keys.iter().zip(all).collect();
        if wanted.len() != all.len() {
            return Err(anyhow!(
                "two {} to be made have the same {}",
                T::NAME,
                key_names::<T>(&at)
            )
            .into());
        }
        let mut have: HashMap<KeyOf, T> = HashMap::new();
        while !wanted.is_empty() {
            let rows: Vec<&T> = wanted.values().copied().collect();
            let made = format!(
                " ON CONFLICT ({}) DO NOTHING RETURNING {}",
                key_names::<T>(&at),
                T::columns().join(", ")
            );
            let mut batch = rows_into::<T, _>(T::TABLE, &rows, &made);
            let makes = batch.statements().count();
            for some in in_pieces(&rows, at.len()) {
                batch.append(self.lock_by_key(some, &at, operation, sight)?);
            }
            let mut answers = self.send_changes(batch).await?.into_iter();
            for row in answers.by_ref().take(makes).flat_map(Got::rows) {
                let it = T::read(&row)?;
                let id = identified(&it)?;
                self.changes().created.insert((T::TABLE, id));
                self.mine(T::TABLE, id);
                self.touched::<T>(id, None, None, "insert");
                have.insert(key_of(&it)?, it);
            }
            for row in answers.flat_map(Got::rows) {
                let key = key_of(&T::read(&row)?)?;
                if have.contains_key(&key) {
                    continue;
                }
                if !row.try_get::<_, bool>("roka seen")? {
                    return Err(Refusal::not_found().into());
                }
                have.insert(key, self.locked(&row, operation, sight, why)?);
            }
            // One neither made nor found was there when it was to be made, and is gone now: it is made in the next round.
            wanted.retain(|key, _| !have.contains_key(*key));
        }
        let given = keys.iter().filter_map(|key| have.remove(key));
        Ok(given.collect())
    }

    /// Locks those with the keys of these, seen or not: whether he sees each is said beside it.
    fn lock_by_key<T: Resource>(
        &self,
        some: &[&T],
        at: &[usize],
        operation: &Operation<T>,
        sight: Sight,
    ) -> Result<Batch> {
        let mut params = Params::default();
        let columns = self.asked_of(operation, sight, &mut params)?;
        let seen = match sight {
            Sight::His => self.rule(&T::visible(), "", &mut params),
            Sight::Whole => "true".to_owned(),
        };
        let keys: Vec<String> = some
            .iter()
            .map(|it| {
                let values = keyed(*it, at).into_iter().map(|value| params.push(value));
                format!("({})", values.collect::<Vec<_>>().join(", "))
            })
            .collect();
        let sql = format!(
            "SELECT {columns}, ({seen}) IS TRUE AS \"roka seen\" FROM {} WHERE ({}) IN ({}) ORDER BY id FOR NO KEY UPDATE",
            T::TABLE,
            key_names::<T>(at),
            keys.join(", ")
        );
        let mut batch = Batch::default();
        batch.read(format!("lock {}", T::NAME), sql, params.into_vec());
        Ok(batch)
    }

    /// Puts rows into a table of one's own, in one trip: none of them is in the audit by itself. Those of a [`Resource`] go in by
    /// [`Tx::insert_all`], those of a [`crate::Part`] by [`Tx::insert_parts`].
    pub async fn insert_rows<R: Record>(&self, table: &str, rows: &[R]) -> Result<()> {
        self.over_none(table, None)?;
        self.send_changes(rows_into(table, rows, "")).await?;
        Ok(())
    }
    /// The same, but one that is there already, by whatever lets no two be there, stays as it is. How many were put in.
    pub async fn insert_missing<R: Record>(&self, table: &str, rows: &[R]) -> Result<u64> {
        self.over_none(table, None)?;
        let batch = rows_into(table, rows, " ON CONFLICT DO NOTHING");
        let got = self.send_changes(batch).await?;
        Ok(got.iter().map(changed).sum())
    }

    /// Writes back what was locked and then changed. What is another now is in the audit, and told to whoever looks.
    pub async fn save<T: Resource>(&self, it: &T) -> Result<()> {
        self.save_all(std::slice::from_ref(it)).await
    }
    /// The same for many, in one trip: each has its own line in the audit, and one that is as it was is not written.
    pub async fn save_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        let (mut batch, mut touched) = (Batch::default(), Vec::new());
        for it in all {
            let id = identified(it)?;
            if self.changes().created.contains(&(T::TABLE, id)) {
                // Made in this transaction: written whole, and in the audit once, as made.
                update(&mut batch, it, id, |_| true);
                continue;
            }
            let changed = self.changed_of(it, id)?;
            // What is kept sealed cannot be compared from outside: it is written every time.
            if !changed.is_empty() || !T::SEALED.is_empty() {
                update(&mut batch, it, id, |field| {
                    changed.contains_key(field) || T::SEALED.contains(&field)
                });
            }
            if !changed.is_empty() {
                touched.push((id, changed, owner_of(it)));
            }
        }
        self.send_changes(batch).await?;
        for (id, changed, owner) in touched {
            self.touched::<T>(id, Some(changed), owner, "update");
        }
        Ok(())
    }

    /// What of a locked record is another now. What he does not see whole he does not change: what he was given of it is not what
    /// is there.
    fn changed_of<T: Resource>(&self, it: &T, id: Uuid) -> Result<Map<String, Json>> {
        let now = serde_json::to_value(it)?;
        let mut changes = self.changes();
        let before = changes.before.insert((T::TABLE, id), now.clone());
        let before = before
            .ok_or_else(|| anyhow!("{} {id} is saved without having been locked", T::NAME))?;
        let changed = difference(&before, &now, T::SECRET);
        let not_his: Vec<&'static str> = changes
            .not_his
            .get(&(T::TABLE, id))
            .into_iter()
            .flatten()
            .copied()
            .filter(|field| changed.contains_key(*field))
            .collect();
        if !not_his.is_empty() {
            return Err(not_his_fields(not_his));
        }
        Ok(changed)
    }

    /// Takes away what was locked.
    pub async fn delete<T: Resource>(&self, it: &T) -> Result<()> {
        self.delete_all(std::slice::from_ref(it)).await
    }
    /// The same for many, in one trip.
    pub async fn delete_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
        let (mut ids, mut touched) = (Vec::with_capacity(all.len()), Vec::new());
        for it in all {
            let id = identified(it)?;
            let at = (T::TABLE, id);
            let mut changes = self.changes();
            // what it was to be numbered with goes with it
            changes
                .numbered
                .retain(|n| !(n.table == T::TABLE && n.id == id));
            let before = changes.before.remove(&at);
            if before.is_none() && !changes.created.remove(&at) {
                return Err(
                    anyhow!("{} {id} is deleted without having been locked", T::NAME).into(),
                );
            }
            // What it was is in the audit, as what changed would be: secrets as nothing, his personal data his. Of what this
            // transaction made, nobody saw anything.
            let was = before.map(|before| crate::audit::gone(&before, T::SECRET));
            touched.push((was, owner_of(it)));
            ids.push(id);
        }
        let mut batch = Batch::default();
        batch.change(
            format!("delete {}", T::NAME),
            Some(ids.len() as u64),
            format!("DELETE FROM {} WHERE id = ANY ($1)", T::TABLE),
            vec![Box::new(ids.clone())],
        );
        self.send_changes(batch).await?;
        for (id, (was, owner)) in ids.iter().zip(touched) {
            self.touched::<T>(*id, was, owner, "delete");
        }
        self.go_along::<T>(ids);
        Ok(())
    }

    /// Those of a kind that have been kept long enough, in one statement: only those that still are, and may still go. Of what
    /// they were only that is kept by which it is known who saw them, for they are told that it is gone: nothing personal and
    /// nothing secret, that is why they go.
    pub(crate) async fn expire<T: Resource>(
        &self,
        ids: &[Uuid],
        column: &'static str,
        before: Timestamp,
        may_go: &Rule<T>,
    ) -> Result<()> {
        #[derive(crate::Record)]
        struct Gone {
            id: Uuid,
            was: Json,
        }
        let mut params = Params::default();
        let (these, at) = (params.add(ids.to_vec()), params.add(before));
        let rule = self.rule(may_go, "", &mut params);
        let visible = T::visible();
        let kept: Vec<String> = visible
            .reads()
            .iter()
            .filter(|name| !T::PERSONAL.contains(name) && !T::SECRET.contains(name))
            .map(|name| format!("'{name}', {name}"))
            .collect();
        let sql = format!(
            "DELETE FROM {} WHERE id = ANY ({these}) AND {column} < {at} AND {rule} RETURNING id, jsonb_build_object({}) AS was",
            T::TABLE,
            kept.join(", ")
        );
        let with: Vec<_> = params.refs().collect();
        let gone: Vec<Gone> = self.all_of(&sql, &with).await?;
        self.note("why", "kept long enough");
        for one in &gone {
            let was = crate::audit::gone(&one.was, &[]);
            self.touched_with::<T>(one.id, Some(was), None, "delete");
        }
        self.go_along::<T>(gone.into_iter().map(|one| one.id).collect());
        Ok(())
    }

    /// What points to them by their kind and id goes with them.
    fn go_along<T: Resource>(&self, ids: Vec<Uuid>) {
        if ids.is_empty() {
            return;
        }
        let kinds = self.context().kinds.clone();
        self.with_commit(|last| {
            for along in kinds.along() {
                let with: Vec<Param> = vec![Box::new(T::NAME), Box::new(ids.clone())];
                last.change(along.name, None, along.sql, with);
            }
        });
    }

    fn touched<T: Resource>(
        &self,
        id: Uuid,
        changes: Option<Map<String, Json>>,
        owner: Option<Uuid>,
        op: &'static str,
    ) {
        // The personal data of whose the record is, among what changed: it goes from here when his account goes.
        let personal = owner.zip(changes.as_ref()).and_then(|(of, changed)| {
            let fields: Vec<String> = changed
                .keys()
                .filter(|f| T::PERSONAL.contains(&f.as_str()))
                .cloned()
                .collect();
            (!fields.is_empty()).then_some((of, fields))
        });
        self.touched_with::<T>(id, changes, personal, op);
    }

    /// The same, where what of the changes is personal data, and whose, is said by the caller.
    pub(super) fn touched_with<T: Resource>(
        &self,
        id: Uuid,
        changes: Option<Map<String, Json>>,
        personal: Option<(Uuid, Vec<String>)>,
        op: &'static str,
    ) {
        let mut all = self.changes();
        let unchecked = all.unchecked.get(&(T::TABLE, id)).copied();
        all.touched.push(Touched {
            kind: T::NAME,
            id,
            changes,
            personal,
            op: Some(op),
            unchecked,
        });
        drop(all);
        self.changed(Topic::new(T::NAME));
        self.changed(Topic::of(T::NAME, id));
    }

    /// Sends what changes something, all of it in one trip.
    pub(super) async fn send_changes(&self, batch: Batch) -> Result<Vec<Got>> {
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        let got = self.send_batch(batch).await?;
        self.changes().changed |= got.iter().any(|one| changed(one) > 0);
        Ok(got)
    }

    /// This transaction locked or made it: what it may save, it may read the parts of.
    fn mine(&self, table: &'static str, id: Uuid) {
        locked(&self.reader.0.held).insert((table, id));
    }
}

/// How many rows a statement that changes something changed; of one that gives them back, those.
fn changed(got: &Got) -> u64 {
    match got {
        Got::Changed(n) => *n,
        Got::Rows(rows) => rows.len() as u64,
    }
}

fn all_there(found: usize, named: Option<usize>) -> Result<()> {
    if named.is_some_and(|named| found < named) {
        return Err(Refusal::not_found().into());
    }
    Ok(())
}

fn not_his_fields(fields: Vec<&'static str>) -> crate::Error {
    Refusal {
        faults: fields
            .into_iter()
            .map(|field| Fault::new(field, "locked"))
            .collect(),
        ..Refusal::not_allowed("field_not_yours", "")
    }
    .into()
}

fn identified<T: Resource>(it: &T) -> Result<Uuid> {
    it.id()
        .ok_or_else(|| anyhow!("{} has no field `id` that is an Id", T::NAME).into())
}

/// Whom a record is about, by its subject column, as it is serialized: whose personal data the audit keeps of it.
fn owner_of<T: Resource>(it: &T) -> Option<Uuid> {
    it.uuid_in(T::subject()?.name)
}

/// The change of one record, of those of its fields that are to be written.
fn update<T: Resource>(batch: &mut Batch, it: &T, id: Uuid, writes: impl Fn(&str) -> bool) {
    let mut all: Vec<Param> = Vec::new();
    it.write(&mut all);
    let fields = T::fields().iter();
    let fields = fields.flat_map(|(field, count)| std::iter::repeat_n(*field, *count));
    let (mut sets, mut with) = (Vec::new(), Vec::new());
    for ((field, column), value) in fields.zip(T::columns()).zip(all) {
        if writes(field) {
            with.push(value);
            sets.push(format!("{column} = ${}", with.len()));
        }
    }
    with.push(Box::new(id));
    batch.change(
        format!("save {} {id}", T::NAME),
        Some(1),
        format!(
            "UPDATE {} SET {} WHERE id = ${}",
            T::TABLE,
            sets.join(", "),
            with.len()
        ),
        with,
    );
}

/// `INSERT INTO … VALUES …` of so many rows.
fn insertion<R: Record>(table: &str, rows: usize) -> String {
    let width = R::columns().len();
    let row = |nth: usize| {
        let marks: Vec<_> = (1..=width)
            .map(|n| format!("${}", nth * width + n))
            .collect();
        format!("({})", marks.join(", "))
    };
    format!(
        "INSERT INTO {table} ({}) VALUES {}",
        R::columns().join(", "),
        (0..rows).map(row).collect::<Vec<_>>().join(", ")
    )
}

/// Rows put into a table, with what is said behind: all in one batch.
pub(super) fn rows_into<R: Record, B: std::borrow::Borrow<R>>(
    table: &str,
    rows: &[B],
    behind: &str,
) -> Batch {
    let mut batch = Batch::default();
    for some in in_pieces(rows, R::columns().len()) {
        let mut with: Vec<Param> = Vec::with_capacity(some.len() * R::columns().len());
        some.iter().for_each(|row| row.borrow().write(&mut with));
        let sql = format!("{}{behind}", insertion::<R>(table, some.len()));
        let what = format!("insert into {table}");
        if behind.contains("RETURNING") {
            batch.read(what, sql, with);
        } else {
            batch.change(what, None, sql, with);
        }
    }
    batch
}

/// In pieces of 1, 2, 4, 8 … rows, each of so many values: the database keeps the plan of each, and there are few of them.
fn in_pieces<B>(rows: &[B], width: usize) -> impl Iterator<Item = &[B]> {
    // Less than half of what a statement may be given: it may have more to be given than the rows.
    let most = (usize::from(u16::MAX / 2) / width.max(1)).clamp(1, 1024);
    let largest = 1 << most.ilog2();
    let mut rest = rows;
    std::iter::from_fn(move || {
        let size = largest.min(1 << rest.len().checked_ilog2()?);
        let (now, later) = rest.split_at(size);
        rest = later;
        Some(now)
    })
}

/// The values of these columns of a row.
fn keyed<R: Record>(row: &R, at: &[usize]) -> Vec<Param> {
    let mut all: Vec<Param> = Vec::new();
    row.write(&mut all);
    let all = all.into_iter().enumerate();
    all.filter(|(nth, _)| at.contains(nth))
        .map(|(_, value)| value)
        .collect()
}

fn key_names<R: Record>(at: &[usize]) -> String {
    let names: Vec<&str> = at.iter().map(|nth| R::columns()[*nth].as_str()).collect();
    names.join(", ")
}

/// Values as the database is sent them, by the type of the column of each: nothing for an empty one, and none at all where one
/// cannot be told so.
pub(super) fn written(
    values: Vec<Param>,
    types: impl Iterator<Item = Type>,
) -> Option<Vec<Option<Vec<u8>>>> {
    let each = values.iter().zip(types).map(|(value, ty)| {
        let mut out = crate::record::BytesMut::new();
        match value.to_sql_checked(&ty, &mut out).ok()? {
            crate::record::IsNull::Yes => Some(None),
            crate::record::IsNull::No => Some(Some(out.to_vec())),
        }
    });
    each.collect()
}

/// Only what is no other's look at the same rows is written ([`Resource::SHOWN_ONLY`]).
const fn is_written<T: Resource>() {
    assert!(
        !T::SHOWN_ONLY,
        "this kind is only shown (SHOWN_ONLY): change the kind whose rows they are"
    );
}
