//! Changing records: locked, made, saved and taken away, one or many in the same number of trips, each with its line in the audit.

use std::collections::{BTreeMap, HashMap, HashSet, hash_map::Entry};

use anyhow::anyhow;
use roka_database::{Batch, Got, Param};
use serde_json::{Map, Value as Json};
use tokio_postgres::{
    Row,
    types::{Kind, Type},
};
use uuid::Uuid;

use super::{
    Before, Locked, Touched,
    grants::Grants,
    its_own, locked,
    read::{not_there, only_one},
};
use crate::{
    Account, Caller, Column, Fault, Field, Grant, Id, Moves, Operation, Params, Reader, Record,
    Refusal, Resource, Result, Rule, StandsFor, Topic, Tx, Which, WhyNot,
    audit::difference,
    field::select,
    many::{MANY, Many},
    record::{BytesMut, IsNull},
    rule::Here,
    told::whys,
    warm::{is_old, record_is_old},
    which::Sight,
};

/// So often it is tried to make or to lock what somebody else takes away meanwhile.
const ROUNDS: usize = 5;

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

impl Reader {
    /// The types of the columns of a table, in the order of the fields of its rows.
    pub(super) async fn types<R: Record>(&self, table: &str) -> Result<Vec<Type>> {
        let types = self.0.db.types(&insertion::<R>(table, 1)).await;
        self.went(types).await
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
        let mut found = self.hold_them(which.only_one(), sight).await?;
        only_one(&found)?;
        // One named by its id was missed there already.
        found.pop().ok_or_else(|| Refusal::not_found().into())
    }
    pub(super) async fn hold_them<T: Resource>(
        &self,
        which: Which<T>,
        sight: Sight,
    ) -> Result<Vec<T>> {
        let columns = |params: &mut Params| {
            let all = select::<T>(self, params, false, sight == Sight::Whole);
            Ok(self.with_old::<T>(all))
        };
        let rows = self.kept(&which, sight, "FOR SHARE", columns).await?;
        if !rows.is_empty() {
            self.takes(T::NAME, false);
        }
        all_there(rows.len(), &which)?;
        for row in &rows {
            self.not_old(row)?;
        }
        self.nothing_first(T::NAME, ids_of(&rows)?).await?;
        Ok(rows.iter().map(T::read).collect::<Result<_, _>>()?)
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

    pub(crate) async fn lock_them<T: Resource>(
        &self,
        which: Which<T>,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<Vec<T>> {
        let all = self.lock_as_they_are(which, operation, sight, why).await?;
        Ok(all.into_iter().map(|(his, _)| his).collect())
    }
    /// One as he sees it, and as it is where that is more.
    pub(crate) async fn lock_whole<T: Resource>(
        &self,
        id: crate::Id<T>,
        operation: &Operation<T>,
    ) -> Result<(T, Option<T>)> {
        let mut found = self
            .lock_as_they_are(id.into(), operation, Sight::His, None)
            .await?;
        found.pop().ok_or_else(|| Refusal::not_found().into())
    }
    async fn lock_as_they_are<T: Resource>(
        &self,
        which: Which<T>,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<Vec<(T, Option<T>)>> {
        const { is_written::<T>() };
        self.is_told(operation)?;
        let columns = |params: &mut Params| self.asked_of(operation, sight, params);
        let rows = self
            .kept(&which, sight, "FOR NO KEY UPDATE", columns)
            .await?;
        all_there(rows.len(), &which)?;
        self.nothing_first(T::NAME, ids_of(&rows)?).await?;
        rows.iter()
            .map(|row| self.locked(row, operation, sight, why))
            .collect()
    }

    /// Beside its columns whether a row is one that was put aside, where some of its kind are.
    fn with_old<T: Resource>(&self, columns: String) -> String {
        match self.context().kinds.may_be_old(T::TABLE) {
            true => format!("{columns}, {} AS \"is old\"", is_old(T::TABLE)),
            false => columns,
        }
    }
    /// What is old is only looked at.
    fn not_old(&self, row: &Row) -> Result<()> {
        let told = row.columns().iter().any(|column| column.name() == "is old");
        if told && row.try_get("is old")? {
            return Err(record_is_old().into());
        }
        Ok(())
    }

    /// While it is made: an operation with a name is among those of its kind, or no page would ever hear that it can be done.
    fn is_told<T: Resource>(&self, operation: &Operation<T>) -> Result<()> {
        let name = operation.name;
        if !self.context().strict
            || name.is_empty()
            || T::operations().iter().any(|one| one.name == name)
        {
            return Ok(());
        }
        let kind = T::NAME;
        Err(anyhow!("a {kind} is locked for the operation {name}, which is not among those it says can be done with it: Resource::operations").into())
    }

    /// Keeps the rows that are meant (`lock`: FOR SHARE, FOR NO KEY UPDATE) and gives these columns of them, in their order.
    ///
    /// Whoever waits for a row goes on with the row as it is by then, but a statement sees all other rows as they were when it
    /// began, before the wait. So what is asked of other rows too (its parts, a record it points to) is asked by a second
    /// statement, once the rows are kept: in the same trip where they were named by their ids.
    ///
    /// Of those named by their ids one may have been put aside while it was waited for: then it is found there in a second look.
    async fn kept<T: Resource>(
        &self,
        which: &Which<T>,
        sight: Sight,
        lock: &str,
        columns: impl Fn(&mut Params) -> Result<String>,
    ) -> Result<Vec<Row>> {
        let rows = self.kept_once(which, sight, lock, &columns).await?;
        let named = which.named().unwrap_or_default();
        if !self.context().kinds.may_be_old(T::TABLE) || !rows.is_empty() && rows.len() >= named {
            return Ok(rows);
        }
        let rows = match named {
            0 => rows,
            _ => self.kept_once(which, sight, lock, &columns).await?,
        };
        // What lies in a block nobody locks: whoever sees it is told that it is old.
        let lie = match which.ids() {
            Some(ids) if rows.len() < named => self.reader.undo(T::TABLE, &ids).await?,
            Some(_) => false,
            None => self.undo_those(which).await?,
        };
        if lie {
            let mut params = Params::default();
            let meant = self.meant(which, sight, &mut params)?;
            let sql = format!("SELECT count(*) FROM {} WHERE {meant}", T::TABLE);
            let there: i64 = self
                .scalar_of(&sql, &params.refs().collect::<Vec<_>>())
                .await?;
            if usize::try_from(there).unwrap_or_default() > rows.len() {
                return Err(record_is_old().into());
            }
        }
        Ok(rows)
    }
    async fn kept_once<T: Resource>(
        &self,
        which: &Which<T>,
        sight: Sight,
        lock: &str,
        columns: impl Fn(&mut Params) -> Result<String>,
    ) -> Result<Vec<Row>> {
        let table = T::TABLE;
        let mut params = Params::default();
        let meant = self.meant(which, sight, &mut params)?;
        // Kept in the order of their ids, whatever order they are given in.
        let first = if which.is_sorted() && which.is_limited() {
            format!(
                " AND id IN (SELECT id FROM {table} WHERE {meant}{})",
                which.tail()
            )
        } else {
            String::new()
        };
        let asked = columns(&mut params)?;
        if !looks_elsewhere(&meant) && !looks_elsewhere(&asked) {
            let sql = if which.is_sorted() {
                format!(
                    "WITH kept AS MATERIALIZED (SELECT {asked} FROM {table} WHERE {meant}{first} ORDER BY id {lock}) SELECT * FROM kept ORDER BY {}",
                    which.order()
                )
            } else {
                format!(
                    "SELECT {asked} FROM {table} WHERE {meant}{} {lock}",
                    which.tail()
                )
            };
            let with: Vec<_> = params.refs().collect();
            return match which.ids() {
                // Of those it named, once it has them ([`Tx::nothing_first`]).
                Some(_) => self.rows_of(&sql, &with).await,
                None => self.rows_due(&[T::NAME], None, &sql, &with).await,
            };
        }
        let read = |ids: Vec<Uuid>| -> Result<(String, Vec<Param>)> {
            let mut params = Params::default();
            let these = params.add(ids);
            let meant = self.meant(which, sight, &mut params)?;
            let asked = columns(&mut params)?;
            let sql = format!(
                "SELECT {asked} FROM {table} WHERE id = ANY ({these}) AND {meant} ORDER BY {}",
                which.order()
            );
            Ok((sql, params.into_vec()))
        };
        let mut batch = Batch::default();
        let ids = if let Some(ids) = which.ids() {
            let sql = format!("SELECT FROM {table} WHERE id = ANY ($1) ORDER BY id {lock}");
            batch.read("keep", sql, vec![Box::new(ids.clone())]);
            ids
        } else {
            let mut params = Params::default();
            let meant = self.meant(which, sight, &mut params)?;
            let tail = if which.is_sorted() {
                format!("{first} ORDER BY id")
            } else {
                which.tail()
            };
            let sql = format!("SELECT id FROM {table} WHERE {meant}{tail} {lock}");
            let with: Vec<_> = params.refs().collect();
            let rows = self.rows_due(&[T::NAME], None, &sql, &with).await?;
            rows.iter()
                .map(|row| row.try_get(0))
                .collect::<Result<_, _>>()?
        };
        let (sql, with) = read(ids)?;
        batch.read("read what is kept", sql, with);
        let mut got = self.send_batch(batch).await?;
        Ok(got.pop().map(Got::rows).unwrap_or_default())
    }

    /// The columns of a record to be locked, and behind them whether each thing the operation asks of it holds.
    fn asked_of<T: Resource>(
        &self,
        operation: &Operation<T>,
        sight: Sight,
        params: &mut Params,
    ) -> Result<String> {
        let asked = self.asked_at(operation, sight, &its_own::<T>(), params)?;
        Ok(self.with_old::<T>(asked))
    }
    /// The same of a row that has something else before its columns.
    fn asked_at<T: Resource>(
        &self,
        operation: &Operation<T>,
        sight: Sight,
        prefix: &str,
        params: &mut Params,
    ) -> Result<String> {
        let mut all = vec![select::<T>(self, params, true, sight == Sight::Whole)];
        let whole = sees_not_all::<T>(sight).then(|| {
            let each = T::columns().iter();
            each.map(|column| format!("{column} AS \"whole {column}\""))
        });
        for (by, turn) in operation.turns(self.caller()).enumerate() {
            let giving = self.giving(turn, &operation.who);
            // By which of his grants: by none of them, where he may without; else, of several, by each that lets him alone.
            if !giving.is_empty() {
                let free = self.by_one(turn, None, &operation.who, (prefix, params));
                all.push(format!("({free}) IS TRUE AS \"free {by}\""));
            }
            if giving.len() > 1 {
                for (nth, grant) in giving.into_iter().enumerate() {
                    let alone = self.by_one(turn, Some(grant), &operation.who, (prefix, params));
                    all.push(format!("({alone}) IS TRUE AS \"grant {by} {nth}\""));
                }
            }
            let mut says = |rule: &Rule<T>| self.rule_in_at(turn, rule, prefix, params);
            all.push(format!(
                "({}) IS TRUE AS \"allowed {by}\"",
                says(&operation.who)
            ));
            for (nth, when) in operation.whens().enumerate() {
                let holds = says(&when.holds);
                all.push(format!("({holds}) IS TRUE AS \"when {by} {nth}\""));
            }
            for (nth, when) in operation.whens().enumerate() {
                all.extend(when.columns(self, (turn, prefix), &format!("{by} {nth}"), params));
            }
            let mut says = |rule: &Rule<T>| self.rule_in_at(turn, rule, prefix, params);
            for field in &operation.given {
                // One it does not name as only for some is a mistake of the code: refused, not let through.
                let only = operation.only.iter().find(|(name, _)| name == field);
                let (_, who) = only
                    .ok_or_else(|| anyhow!("{} asks nobody apart for {field}", operation.name))?;
                let who = says(who);
                all.push(format!("({who}) IS TRUE AS \"only {by} {field}\""));
            }
        }
        all.extend(whole.into_iter().flatten());
        Ok(all.join(", "))
    }

    /// The grants of his, or of whom he stands in for, by which a rule may let him: in the order the statement asks them.
    fn giving<'a, T>(&'a self, turn: Option<&'a StandsFor>, rule: &Rule<T>) -> Vec<&'a Grant> {
        let held = turn.map_or(&self.caller().held, |one| &one.held);
        let asks: Vec<_> = rule
            .permissions()
            .iter()
            .chain(rule.via())
            .copied()
            .collect();
        held.giving(&asks)
    }
    /// The rule by one of them alone, or by none.
    fn by_one<T: Resource>(
        &self,
        turn: Option<&StandsFor>,
        grant: Option<&Grant>,
        rule: &Rule<T>,
        (prefix, params): (&str, &mut Params),
    ) -> String {
        let here = self.here();
        match turn {
            Some(one) => {
                let one = StandsFor {
                    account: one.account,
                    held: one.held.by(grant),
                };
                rule.said_in(Some(&one), here, prefix, params)
            }
            None => {
                let he = Caller {
                    held: here.caller.held.by(grant),
                    ..here.caller.clone()
                };
                rule.said_in(
                    None,
                    Here {
                        caller: &he,
                        ..here
                    },
                    prefix,
                    params,
                )
            }
        }
    }

    /// A row read by [`Tx::asked_of`] is this transaction's to change, if the operation lets him.
    fn locked<T: Resource>(
        &self,
        row: &Row,
        operation: &Operation<T>,
        sight: Sight,
        why: Option<&'static str>,
    ) -> Result<(T, Option<T>)> {
        let holds = |name: String| row.try_get::<_, bool>(name.as_str());
        // By his own right, or as one he stands in for who may, of several by the tightest; where nobody may, it is told what the one
        // who comes furthest lacks.
        let mut furthest: Option<Weighed> = None;
        let mut others = Vec::new();
        for (by, turn) in operation.turns(self.caller()).enumerate() {
            let mut one = Weighed {
                of: turn.map(|other| other.account),
                ..Weighed::default()
            };
            if holds(format!("allowed {by}"))? {
                one.may = true;
                let mut giving = self.giving(turn, &operation.who);
                if !giving.is_empty() && holds(format!("free {by}"))? {
                    giving.clear();
                }
                let held = turn.map_or(&self.caller().held, |other| &other.held);
                let mut alone = Vec::new();
                if giving.len() > 1 {
                    for (nth, grant) in giving.iter().enumerate() {
                        if holds(format!("grant {by} {nth}"))? {
                            alone.push(grant.id);
                        }
                    }
                }
                one.by = Grants::enough(held, giving, |one| alone.contains(&one.id));
                for field in &operation.given {
                    if !holds(format!("only {by} {field}"))? {
                        one.not_for_him.push(*field);
                    }
                }
                for (nth, when) in operation.whens().enumerate() {
                    if !holds(format!("when {by} {nth}"))? {
                        one.fails = Some((nth, when.why(row, &format!("{by} {nth}"))?));
                        break;
                    }
                }
            }
            if furthest.as_ref().is_none_or(|before| one.beats(before)) {
                others.extend(furthest.replace(one));
            } else {
                others.push(one);
            }
        }
        let weighed = furthest.unwrap_or_default();
        others.sort_by_key(|one| std::cmp::Reverse(one.far()));
        if !weighed.may {
            return Err(self.lacking(&operation.who).into());
        }
        self.not_old(row)?;
        if !weighed.not_for_him.is_empty() {
            return Err(not_his_fields(weighed.not_for_him));
        }
        let it = T::read(row)?;
        let id = identified(&it)?;
        let seen = serde_json::to_value(&it)?;
        if let Some(version) = T::version()
            && let Some(expected) = &self.0.action.if_match
            && expected.ids.contains(&id)
            && self.changes().matched.insert(id)
            && Some(expected.version) != seen.get(version.name).and_then(Json::as_i64)
        {
            return Err(Refusal::conflict("changed_meanwhile").into());
        }
        let whole = if sees_not_all::<T>(sight) {
            Some(T::read_whole(row)?)
        } else {
            None
        };
        let as_kept = whole.as_ref().map(serde_json::to_value).transpose()?;
        let sees_all = as_kept.as_ref().is_none_or(|kept| *kept == seen);
        let sealed = T::SEALED.iter().map(|(field, _)| row.try_get(*field));
        let before = Before {
            seen,
            whole: as_kept,
            sealed: sealed.collect::<Result<_, _>>()?,
        };
        if weighed.fails.is_some() {
            // Why not by the rights of the others too, where the fields that were sent are his by them.
            let others = others.into_iter().filter(|one| one.not_for_him.is_empty());
            let fails = std::iter::once(weighed.fails).chain(others.map(|one| one.fails));
            if let Some(no) = whys(fails.flatten().map(|(_, why)| why)) {
                return Err(Refusal::because(operation.status_of(&no.0.code), no).into());
            }
        }
        self.does_step::<T>(id, operation)?;
        let mut not_his = Vec::new();
        for rule in T::fields_seen().into_iter().filter(|_| sight == Sight::His) {
            if !holds(format!("may {}", rule.name()))? {
                not_his.push(rule.name());
            }
        }
        self.mine(T::TABLE, id);
        self.takes(T::NAME, true);
        let mut changes = self.changes();
        changes.before.insert((T::TABLE, id), before);
        self.opened(&it, id, operation.who.asks(), &mut changes);
        changes.not_his.insert((T::TABLE, id), not_his);
        let locked = if operation.name.is_empty() {
            let asks = operation.who.permissions().iter().map(|one| one.name);
            Locked {
                asks: asks.collect(),
                own: !operation.who.own().is_empty(),
                ..Locked::default()
            }
        } else {
            Locked {
                name: operation.name,
                files: operation.files,
                ..Locked::default()
            }
        };
        match changes.takes.entry((T::TABLE, id)) {
            Entry::Occupied(_) if locked.name.is_empty() => {}
            Entry::Occupied(mut before) => drop(before.insert(locked)),
            Entry::Vacant(none) => drop(none.insert(locked)),
        }
        // One that asks for no right says of nobody by whose it is done.
        if !operation.who.is_open() {
            let right = weighed.by.by(weighed.of);
            self.first_by(|| right.clone());
            // Locked twice for two things: it stays with the first, but for one that he could do only for somebody else.
            match changes.by_right.entry((T::TABLE, id)) {
                Entry::Vacant(none) => drop(none.insert(right)),
                Entry::Occupied(mut first) if first.get().of.is_none() && right.of.is_some() => {
                    first.insert(right);
                }
                Entry::Occupied(_) => {}
            }
        }
        if let Some(why) = why {
            changes.unchecked.insert((T::TABLE, id), why);
        }
        Ok((it, whole.filter(|_| !sees_all)))
    }

    /// Puts something new into its table. It is in the audit, and told to whoever looks.
    pub async fn insert<T: Resource>(&self, it: &T) -> Result<()> {
        self.insert_all(std::slice::from_ref(it)).await
    }
    /// The same for many, in one trip.
    pub async fn insert_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        self.may_be_made(all)?;
        self.put_in(all, None).await
    }

    /// Puts something new into its table, if the operation lets the caller: `tx.insert_by(&order, placing())`. Asked as [`Tx::lock`] asks
    /// it, of what he wants to make as it would stand there, and before it does: 403 where it is not for him, with its codes where what
    /// has to hold does not, and it is in the audit by which of his grants he did it.
    ///
    /// It is none of the [`Resource::operations`], which are what can be done with one that is there: the route says it, `.does(placing())`.
    /// Rows that belong to it go in after it.
    pub async fn insert_by<T: Resource>(
        &self,
        it: &T,
        operation: impl Into<Operation<T>>,
    ) -> Result<()> {
        const { is_written::<T>() };
        let operation = operation.into();
        self.known::<T>()?;
        let id = identified(it)?;
        let types = self.types::<T>(T::TABLE).await?;
        let mut params = Params::default();
        let mut values = Vec::with_capacity(types.len());
        it.write(&mut values);
        let each = values.into_iter().zip(&types).zip(T::columns());
        let each: Vec<_> = each
            .map(|((value, ty), column)| {
                format!("{}::{} AS {column}", params.push(value), named(ty))
            })
            .collect();
        let asked = self.asked_at(&operation, Sight::Whole, "to_be_made.", &mut params)?;
        let sql = format!(
            "SELECT {asked} FROM (SELECT {}) AS to_be_made",
            each.join(", ")
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        self.locked(row, &operation, Sight::Whole, None)?;
        // It was not there before: there is nothing it was, and nothing to be done with it but to put it in.
        {
            let mut changes = self.changes();
            let at = (T::TABLE, id);
            changes.before.remove(&at);
            changes.not_his.remove(&at);
            changes.open.remove(&at);
        }
        self.insert(it).await
    }

    pub(super) async fn put_in<T: Resource>(
        &self,
        all: &[T],
        why: Option<&'static str>,
    ) -> Result<()> {
        const { is_written::<T>() };
        self.known::<T>()?;
        let ids = all.iter().map(identified).collect::<Result<Vec<_>>>()?;
        if let Some((column, word)) = T::AMONG {
            for it in all {
                let said = serde_json::to_value(it)?;
                if said.get(column).and_then(Json::as_str) != Some(word) {
                    return Err(anyhow!(
                        "a {} says of its {column} something else than {word}",
                        T::NAME
                    )
                    .into());
                }
            }
        }
        self.before_naming::<T>(|column| all.iter().filter_map(|it| it.uuid_in(column)).collect())
            .await?;
        self.not_put_under_old(all).await?;
        // Made in this transaction, they are this transaction's to change: nobody else sees them before the commit. Known before
        // they are sent, for their parts may go with them; where they come to nothing, so does the whole transaction.
        for id in &ids {
            let mut changes = self.changes();
            changes.created.insert((T::TABLE, *id));
            if let Some(why) = why {
                changes.unchecked.insert((T::TABLE, *id), why);
            }
            drop(changes);
            self.mine(T::TABLE, *id);
        }
        self.before_moving::<T>(&ids).await?;
        self.has_made::<T>(&ids);
        let mut batch = rows_into(T::TABLE, all, "");
        self.write_steps(Some((T::TABLE, &ids)), &mut batch);
        self.send_changes(batch).await?;
        let mut moves = Moves::of::<T>();
        for (id, it) in ids.into_iter().zip(all) {
            self.touched::<T>(id, None, None, "insert");
            self.names_first(&mut moves, id, it);
        }
        self.have_moved(moves).await
    }

    async fn not_put_under_old<T: Resource>(&self, all: &[T]) -> Result<()> {
        let kinds = self.context().kinds.clone();
        for one in kinds.all_with().filter(|one| one.kind == T::NAME) {
            let Some(of) = kinds.get(one.of) else {
                continue;
            };
            let mut ids: Vec<Uuid> = all.iter().filter_map(|it| it.uuid_in(one.by)).collect();
            ids.sort_unstable();
            ids.dedup();
            self.not_under_old(of.table, ids).await?;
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
        self.is_told(operation)?;
        self.known::<T>()?;
        self.watch_these::<T>(
            all.iter()
                .map(identified)
                .collect::<Result<Vec<_>>>()?
                .into_iter(),
        );
        self.before_naming::<T>(|column| all.iter().filter_map(|it| it.uuid_in(column)).collect())
            .await?;
        let types = self.types::<T>(T::TABLE).await?;
        let at: Vec<usize> = (0..types.len())
            .filter(|nth| key.contains(&T::columns()[*nth]))
            .collect();
        let of_key: Vec<Type> = at.iter().map(|nth| types[*nth].clone()).collect();
        let mut wanted = Vec::with_capacity(all.len());
        for (nth, it) in all.iter().enumerate() {
            let key = written(keyed(it, &at), of_key.iter().cloned());
            let Some(key) = key.and_then(|key| key.into_iter().collect::<Option<Vec<_>>>()) else {
                let key = key_names::<T>(&at);
                return Err(anyhow!("a {} without all of its key ({key})", T::NAME).into());
            };
            wanted.push((key, nth));
        }
        // In the order of their keys, whoever makes them, so that no two wait for each other.
        wanted.sort_unstable();
        let mut wanted: Vec<usize> = wanted.into_iter().map(|(_, nth)| nth).collect();
        let mut have: Vec<Option<T>> = all.iter().map(|_| None).collect();
        let mut ids = HashSet::new();
        // One neither made nor found was there when it was to be made, and is gone now: it is made in the next round.
        for _ in 0..ROUNDS {
            if wanted.is_empty() {
                break;
            }
            let rows: Vec<&T> = wanted.iter().map(|nth| &all[*nth]).collect();
            let behind = format!(
                " ON CONFLICT ({}) DO NOTHING RETURNING {}",
                key_names::<T>(&at),
                T::columns().join(", ")
            );
            let mut batch = rows_into::<T, _>(T::TABLE, &rows, &behind);
            let makes = batch.statements().count();
            batch.append(self.lock_by_key(&rows, &at, &of_key, operation, sight)?);
            let mut answers = self.send_changes(batch).await?.into_iter();
            let (mut made, mut moves) = (HashMap::new(), Moves::of::<T>());
            for row in answers.by_ref().take(makes).flat_map(Got::rows) {
                let it = T::read(&row)?;
                let id = identified(&it)?;
                self.changes().created.insert((T::TABLE, id));
                self.mine(T::TABLE, id);
                self.has_made::<T>(&[id]);
                self.touched::<T>(id, None, None, "insert");
                self.names_first(&mut moves, id, &it);
                if why.is_none() {
                    self.may_be_made(std::slice::from_ref(&it))?;
                }
                made.insert(id, it);
            }
            self.have_moved(moves).await?;
            self.before_moving::<T>(&made.keys().copied().collect::<Vec<_>>())
                .await?;
            let there: Vec<Row> = answers.flat_map(Got::rows).collect();
            let mut others = ids_of(&there)?;
            others.retain(|id| !made.contains_key(id));
            self.nothing_first(T::NAME, others).await?;
            for row in there {
                // Which of them it is says the database: it alone knows which two keys are the same (1.5 and 1.50).
                let nth: i64 = row.try_get("roka nth")?;
                let nth = usize::try_from(nth - 1).ok().and_then(|n| wanted.get(n));
                let nth = *nth.ok_or_else(|| anyhow!("a {} nobody asked for", T::NAME))?;
                let id: Uuid = row.try_get("id")?;
                if !ids.insert(id) {
                    let key = key_names::<T>(&at);
                    return Err(anyhow!("two {} to be made have the same {key}", T::NAME).into());
                }
                have[nth] = Some(match made.remove(&id) {
                    Some(made) => made,
                    None if !row.try_get::<_, bool>("roka seen")? => {
                        return Err(Refusal::unseen(T::NAME, [id]).into());
                    }
                    None => self.locked(&row, operation, sight, why)?.0,
                });
            }
            wanted.retain(|nth| have[*nth].is_none());
        }
        let given: Option<Vec<T>> = have.into_iter().collect();
        given.ok_or_else(|| anyhow!("a {} goes each time before it can be locked", T::NAME).into())
    }

    /// Locks those with the keys of these, seen or not, all in the order of their ids: which of these each is, and whether he sees
    /// it, is said beside it.
    fn lock_by_key<T: Resource>(
        &self,
        rows: &[&T],
        at: &[usize],
        types: &[Type],
        operation: &Operation<T>,
        sight: Sight,
    ) -> Result<Batch> {
        let these = |params: &mut Params| {
            let by_column = columns_of_rows(rows, at);
            let (mut given, mut names, mut same) = (Vec::new(), Vec::new(), Vec::new());
            for (nth, (column, ty)) in by_column.into_iter().zip(types).enumerate() {
                let mark = params.push(column);
                given.push(format!("{mark}::{}", array_of(ty)));
                names.push(format!("\"roka key {nth}\""));
                same.push(format!("{} = \"roka key {nth}\"", T::columns()[at[nth]]));
            }
            format!(
                "FROM {} JOIN unnest({}) WITH ORDINALITY AS \"roka these\" ({}, \"roka nth\") ON {} ORDER BY id",
                T::TABLE,
                given.join(", "),
                names.join(", "),
                same.join(" AND ")
            )
        };
        let mut params = Params::default();
        let columns = self.asked_of(operation, sight, &mut params)?;
        let seen = match sight {
            Sight::His => self.rule(&T::visible(), &mut params),
            Sight::Whole => "true".to_owned(),
        };
        // Beside them, and before the columns that are read from behind.
        let read = format!(
            "SELECT \"roka nth\", ({seen}) IS TRUE AS \"roka seen\", {columns} {}",
            these(&mut params)
        );
        let mut batch = Batch::default();
        if looks_elsewhere(&read) {
            // As in [`Tx::kept`]: kept first, and then asked.
            let mut only = Params::default();
            let sql = format!("SELECT {} FOR NO KEY UPDATE", these(&mut only));
            batch.change(format!("keep {}", T::NAME), None, sql, only.into_vec());
            batch.read(format!("read {}", T::NAME), read, params.into_vec());
        } else {
            let sql = format!("{read} FOR NO KEY UPDATE");
            batch.read(format!("lock {}", T::NAME), sql, params.into_vec());
        }
        Ok(batch)
    }

    /// Puts rows into a table of one's own, in one trip: none of them is in the audit by itself. Those of a [`Resource`] go in by
    /// [`Tx::insert_all`], those of a [`crate::Part`] by [`Tx::insert_parts`].
    pub async fn insert_rows<R: Record>(&self, table: &str, rows: &[R]) -> Result<()> {
        self.over_none(table, &[])?;
        self.send_changes(rows_into(table, rows, "")).await?;
        Ok(())
    }
    /// The same, but one that is there already, by whatever lets no two be there, stays as it is. How many were put in.
    pub async fn insert_missing<R: Record>(&self, table: &str, rows: &[R]) -> Result<u64> {
        self.over_none(table, &[])?;
        let batch = rows_into(table, rows, " ON CONFLICT DO NOTHING");
        let got = self.send_changes(batch).await?;
        Ok(got.iter().map(changed).sum())
    }

    /// Writes back what was locked and then changed. What is another now is in the audit, and told to whoever looks; one that is as it
    /// was is not written. Its version ([`Resource::version`]) is one more then, in `it` too.
    pub async fn save<T: Resource>(&self, it: &mut T) -> Result<()> {
        self.save_all(std::slice::from_mut(it)).await
    }
    /// The same for many, in one trip: each has its own line in the audit.
    pub async fn save_all<T: Resource>(&self, all: &mut [T]) -> Result<()> {
        // Those of which the same fields are others are written together.
        let (mut alike, mut touched) = (BTreeMap::<Vec<usize>, Vec<&T>>::new(), Vec::new());
        let mut moves = Moves::of::<T>();
        for it in all {
            let id = identified(it)?;
            self.changes().open.remove(&(T::TABLE, id));
            let writes = if self.changes().created.contains(&(T::TABLE, id)) {
                // Made in this transaction: written whole, and in the audit once, as made.
                self.names_first(&mut moves, id, it);
                columns_of::<T>(|_| true)
            } else {
                let (changed, named) = self.changed_of(it, id)?;
                let writes = columns_of::<T>(|field| changed.contains_key(field));
                if !changed.is_empty() {
                    let mut now = self.own(it);
                    // One he does not see is not among them, and stays.
                    now.retain(|one| changed.contains_key(one.field) || named.contains(&one.id));
                    Self::owns(&mut moves, id, named, now);
                    touched.push((id, changed, owner_of(it)));
                } else if self.counts::<T>(id) {
                    touched.push((id, changed, None));
                }
                writes
            };
            if !writes.is_empty() {
                alike.entry(writes).or_default().push(it);
            }
        }
        let written = || alike.values().flatten();
        let ids: Vec<Uuid> = written().filter_map(|it| it.id()).collect();
        self.before_moving::<T>(&ids).await?;
        self.before_naming::<T>(|column| {
            let first = |changed: &Map<String, Json>| changed.get(column)?.get(0).cloned();
            let was = touched.iter().filter_map(|(_, changed, _)| first(changed));
            let was = was.filter_map(|id| id.as_str()?.parse().ok());
            was.chain(written().filter_map(|it| it.uuid_in(column)))
                .collect()
        })
        .await?;
        let mut batch = Batch::default();
        for (writes, rows) in alike {
            let types = if rows.len() < MANY {
                None
            } else {
                Some(self.types::<T>(T::TABLE).await?)
            };
            match types {
                // An array of arrays the database would take apart.
                Some(types) if !writes.iter().any(|nth| is_array(&types[*nth])) => {
                    update_all(&mut batch, &rows, &writes, &types)?;
                }
                _ => rows
                    .iter()
                    .for_each(|row| update(&mut batch, *row, &writes)),
            }
        }
        self.write_steps(Some((T::TABLE, &ids)), &mut batch);
        self.send_changes(batch).await?;
        for (id, changed, owner) in touched {
            self.touched::<T>(id, Some(changed), owner, "update");
        }
        self.have_moved(moves).await
    }

    /// What a record made in this transaction names that is then its own, beside what it named when it was last written here.
    fn names_first<T: Resource>(&self, moves: &mut Moves, id: Uuid, it: &T) {
        let now = self.own(it);
        let mut changes = self.changes();
        let ids: Vec<Uuid> = now.iter().map(|one| one.id).collect();
        let before = if ids.is_empty() {
            changes.named.remove(&(T::TABLE, id))
        } else {
            changes.named.insert((T::TABLE, id), ids)
        };
        drop(changes);
        Self::owns(moves, id, before.unwrap_or_default(), now);
    }

    /// What of a locked record is another now, its version with it. What he does not see whole he does not change: what he was given
    /// of it is not what is there. Beside it what the fields that are others now named before, of what was its own.
    fn changed_of<T: Resource>(
        &self,
        it: &mut T,
        id: Uuid,
    ) -> Result<(Map<String, Json>, Vec<Uuid>)> {
        let mut changes = self.changes();
        let not_his = changes.not_his.get(&(T::TABLE, id)).cloned();
        let before = changes
            .before
            .get_mut(&(T::TABLE, id))
            .ok_or_else(|| anyhow!("{} {id} is saved without having been locked", T::NAME))?;
        // The version is Roka's to count, whatever the code put there.
        let version = T::version().and_then(|v| Some((v.name, before.seen.get(v.name)?.as_i64()?)));
        let set_version = |it: &mut T, to: i64| {
            if let Some((name, _)) = version
                && let Some(at) = it.number_in(name)
            {
                *at = to;
            }
        };
        if let Some((_, was)) = version {
            set_version(it, was);
        }
        let mut now = serde_json::to_value(&*it)?;
        let mut changed = difference(&before.seen, &now, T::SECRET);
        let sealed = sealed_in(it);
        for (nth, (field, _)) in T::SEALED.iter().enumerate() {
            if before.sealed.get(nth) != sealed.get(nth) {
                // That it is another, as with a secret one: never what it is.
                let said = |it: Option<&Json>| it.cloned().unwrap_or(Json::Null);
                let both = vec![said(before.seen.get(*field)), said(now.get(*field))];
                changed.insert((*field).to_owned(), Json::Array(both));
            }
        }
        let not_his: Vec<&'static str> = not_his
            .into_iter()
            .flatten()
            .filter(|field| changed.contains_key(*field))
            .collect();
        if !not_his.is_empty() {
            return Err(not_his_fields(not_his));
        }
        if let (Some((name, was)), false) = (version, changed.is_empty()) {
            set_version(it, was + 1);
            changed.insert(name.to_owned(), serde_json::json!([was, was + 1]));
            if let Some(at) = now.get_mut(name) {
                *at = Json::from(was + 1);
            }
        }
        let own = self.context().kinds.owning(T::points());
        let named = own
            .filter(|p| changed.contains_key(p.field))
            .filter_map(|p| before.seen.get(p.field)?.as_str()?.parse().ok())
            .collect();
        before.seen = now;
        before.sealed = sealed;
        Ok((changed, named))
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
        self.before_naming::<T>(|column| {
            let changes = self.changes();
            let was = |it: &T| {
                let before = changes.before.get(&(T::TABLE, it.id()?))?;
                before.seen.get(column)?.as_str()?.parse().ok()
            };
            let each = all.iter().flat_map(|it| [was(it), it.uuid_in(column)]);
            each.flatten().collect()
        })
        .await?;
        let (mut ids, mut touched) = (Vec::with_capacity(all.len()), Vec::new());
        let mut into_bin = Vec::new();
        for it in all {
            let id = identified(it)?;
            let at = (T::TABLE, id);
            let mut changes = self.changes();
            // what it was to be numbered with goes with it
            changes
                .numbered
                .retain(|n| !(n.table == T::TABLE && n.id == id));
            changes.open.remove(&at);
            let before = changes.before.remove(&at);
            if before.is_none() && !changes.created.remove(&at) {
                return Err(
                    anyhow!("{} {id} is deleted without having been locked", T::NAME).into(),
                );
            }
            // What it was is in the audit, as what changed would be, whole, whatever he sees of it: secrets as nothing, his
            // personal data his. Of what this transaction made, nobody saw anything.
            if before.is_some() {
                into_bin.push((id, changes.takes.remove(&at).unwrap_or_default()));
            }
            let was = before.map(|before| {
                let whole = before.whole.unwrap_or(before.seen);
                crate::audit::gone(&whole, T::SECRET)
            });
            touched.push((was, owner_of(it)));
            ids.push(id);
        }
        self.put_in_bin::<T>(into_bin).await?;
        self.go_with::<T>(&ids).await?;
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

    async fn ids_of(&self, sql: &str, params: &Params) -> Result<Vec<Uuid>> {
        let rows = self
            .rows_of(sql, &params.refs().collect::<Vec<_>>())
            .await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// What goes with these records of a kind, which are about to go ([`crate::GoesWith`]): before them, for a foreign key may say so too.
    async fn go_with<T: Resource>(&self, ids: &[Uuid]) -> Result<()> {
        let kinds = self.context().kinds.clone();
        for one in kinds.with(T::NAME) {
            (one.go)(self.clone(), one.by, ids.to_vec()).await?;
        }
        Ok(())
    }

    /// Those of this kind that go with records by this field.
    pub(crate) async fn gone_with<T: Resource>(
        &self,
        by: &'static str,
        of: Vec<Uuid>,
    ) -> Result<()> {
        let mut params = Params::default();
        let mut which = format!("{by} = ANY ({})", params.add(of));
        if let Some((column, word)) = T::AMONG {
            which = format!("{which} AND {column} = {}", params.add(word));
        }
        let sql = format!("SELECT id FROM {} WHERE {which} FOR UPDATE", T::TABLE);
        let ids = self.ids_of(&sql, &params).await?;
        if ids.is_empty() {
            return Ok(());
        }
        self.takes(T::NAME, true);
        self.go_with::<T>(&ids).await?;
        let mut params = Params::default();
        let which = format!("id = ANY ({})", params.add(ids.clone()));
        self.gone::<T>(&ids, &which, &params).await
    }

    /// Takes away those of a kind that a condition says, of these. Of what they were only that is kept by which it is known who saw them,
    /// for they are told that it is gone: nothing personal and nothing secret.
    async fn gone<T: Resource>(&self, ids: &[Uuid], which: &str, params: &Params) -> Result<()> {
        #[derive(crate::Record)]
        struct Gone {
            id: Uuid,
            was: Json,
        }
        self.before_going::<T>(ids).await?;
        let visible = T::visible();
        let kept: Vec<String> = visible
            .reads()
            .iter()
            .filter(|name| !T::PERSONAL.contains(name) && !T::SECRET.contains(name))
            .map(|name| format!("'{name}', {name}"))
            .collect();
        let sql = format!(
            "DELETE FROM {} WHERE {which} RETURNING id, jsonb_build_object({}) AS was",
            T::TABLE,
            kept.join(", ")
        );
        let with: Vec<_> = params.refs().collect();
        let gone: Vec<Gone> = self.all_of(&sql, &with).await?;
        for one in &gone {
            let was = crate::audit::gone(&one.was, &[]);
            self.touched_with::<T>(one.id, Some(was), None, "delete");
        }
        self.go_along::<T>(gone.into_iter().map(|one| one.id).collect());
        Ok(())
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
        let by_right = all.by_right.get(&(T::TABLE, id)).cloned();
        all.touched.push(Touched {
            kind: T::NAME,
            id,
            changes,
            personal,
            op: Some(op),
            unchecked,
            by_right,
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

/// How an operation comes out for a record by the rights of one.
#[derive(Default)]
struct Weighed {
    /// Of whom, where it is one he stands in for.
    of: Option<Id<Account>>,
    by: Grants,
    may: bool,
    not_for_him: Vec<&'static str>,
    /// The first that does not hold, and its code.
    fails: Option<(usize, WhyNot)>,
}
impl Weighed {
    /// The furthest is where nothing is in the way.
    fn far(&self) -> (bool, bool, usize) {
        let held = self.fails.as_ref().map_or(usize::MAX, |(nth, _)| *nth);
        (self.may, self.may && self.not_for_him.is_empty(), held)
    }
    /// It comes further than another, or as far by a tighter grant. What he may do himself he does himself.
    fn beats(&self, other: &Self) -> bool {
        let as_far = || self.far() == other.far() && other.of.is_some();
        self.far() > other.far() || as_far() && self.by.tight < other.by.tight
    }
}

fn ids_of(rows: &[Row]) -> Result<Vec<Uuid>> {
    let ids = rows.iter().map(|row| row.try_get("id"));
    Ok(ids.collect::<Result<_, _>>()?)
}

/// How many rows a statement that changes something changed; of one that gives them back, those.
fn changed(got: &Got) -> u64 {
    match got {
        Got::Changed(n) => *n,
        Got::Rows(rows) => rows.len() as u64,
    }
}

/// Whether what is asked of a row is asked of other rows too.
fn looks_elsewhere(sql: &str) -> bool {
    sql.as_bytes()
        .windows(6)
        .any(|word| word.eq_ignore_ascii_case(b"select"))
}

fn all_there<T: Resource>(found: usize, which: &Which<T>) -> Result<()> {
    if which.named().is_some_and(|named| found < named) {
        return Err(not_there::<T>(which.ids()).into());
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

/// Whether he may not see all fields of each of a kind: what is there is read beside what he sees.
fn sees_not_all<T: Resource>(sight: Sight) -> bool {
    sight == Sight::His && !T::fields_seen().is_empty()
}

/// What it keeps sealed, by the names in [`Record::SEALED`].
pub(super) fn sealed_in<T: Resource>(it: &T) -> Vec<Option<Vec<u8>>> {
    if T::SEALED.is_empty() {
        return Vec::new();
    }
    let mut all: Vec<Param> = Vec::new();
    it.write(&mut all);
    let of = |(field, _): &(&'static str, bool)| {
        let at = T::columns().iter().position(|column| column == field)?;
        let mut out = BytesMut::new();
        match all.get(at)?.to_sql_checked(&Type::BYTEA, &mut out).ok()? {
            IsNull::Yes => None,
            IsNull::No => Some(out.to_vec()),
        }
    };
    T::SEALED.iter().map(of).collect()
}

/// The columns of the fields that are to be written.
pub(super) fn columns_of<R: Record>(writes: impl Fn(&str) -> bool) -> Vec<usize> {
    let fields = R::fields().iter();
    let fields = fields.flat_map(|(field, count)| std::iter::repeat_n(*field, *count));
    let each = fields.enumerate().filter(|(_, field)| writes(field));
    each.map(|(nth, _)| nth).collect()
}

/// The change of one record, of these of its columns.
fn update<T: Resource>(batch: &mut Batch, it: &T, writes: &[usize]) {
    let mut with = keyed(it, writes);
    let sets: Vec<String> = writes
        .iter()
        .zip(1..)
        .map(|(nth, mark)| format!("{} = ${mark}", T::columns()[*nth]))
        .collect();
    with.push(Box::new(it.id()));
    let sql = format!(
        "UPDATE {} SET {} WHERE id = ${}",
        T::TABLE,
        sets.join(", "),
        with.len()
    );
    batch.change(format!("save {}", T::NAME), Some(1), sql, with);
}

/// The same of many, in one statement.
fn update_all<T: Resource>(
    batch: &mut Batch,
    rows: &[&T],
    writes: &[usize],
    types: &[Type],
) -> Result<()> {
    let ids = rows.iter().map(|row| identified(*row));
    let ids: Vec<Uuid> = ids.collect::<Result<_>>()?;
    let mut by_column = columns_of_rows(rows, writes);
    let names: Vec<&str> = writes
        .iter()
        .map(|nth| T::columns()[*nth].as_str())
        .collect();
    let sets = names
        .iter()
        .map(|name| format!("{name} = \"roka new\".{name}"));
    let arrays = writes.iter().zip(1..);
    let arrays = arrays.map(|(nth, mark)| format!("${mark}::{}", array_of(&types[*nth])));
    let sql = format!(
        "UPDATE {table} SET {} FROM unnest({}, ${}::uuid[]) AS \"roka new\" ({}, \"roka id\") WHERE {table}.id = \"roka id\"",
        sets.collect::<Vec<_>>().join(", "),
        arrays.collect::<Vec<_>>().join(", "),
        writes.len() + 1,
        names.join(", "),
        table = T::TABLE,
    );
    by_column.push(Box::new(ids));
    let what = format!("save {}", T::NAME);
    batch.change(what, Some(rows.len() as u64), sql, by_column);
    Ok(())
}

/// The values of these columns of rows, by column.
fn columns_of_rows<T: Record>(rows: &[&T], at: &[usize]) -> Vec<Param> {
    let mut all: Vec<Vec<Param>> = at.iter().map(|_| Vec::with_capacity(rows.len())).collect();
    for row in rows {
        for (column, value) in all.iter_mut().zip(keyed(*row, at)) {
            column.push(value);
        }
    }
    all.into_iter()
        .map(|column| Box::new(Many(column)) as Param)
        .collect()
}

fn is_array(ty: &Type) -> bool {
    matches!(ty.kind(), Kind::Array(_))
}
/// The type of an array of these, as SQL has it.
fn array_of(ty: &Type) -> String {
    format!("{}[]", named(ty))
}
/// A type, as SQL has it.
fn named(ty: &Type) -> String {
    format!("\"{}\".\"{}\"", ty.schema(), ty.name())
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
pub(super) fn keyed<R: Record>(row: &R, at: &[usize]) -> Vec<Param> {
    let mut all: Vec<Param> = Vec::new();
    row.write(&mut all);
    let all = all.into_iter().enumerate();
    all.filter(|(nth, _)| at.contains(nth))
        .map(|(_, value)| value)
        .collect()
}

pub(super) fn key_names<R: Record>(at: &[usize]) -> String {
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
        let mut out = BytesMut::new();
        match value.to_sql_checked(&ty, &mut out).ok()? {
            IsNull::Yes => Some(None),
            IsNull::No => Some(Some(out.to_vec())),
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
