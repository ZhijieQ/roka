use std::marker::PhantomData;

use anyhow::anyhow;
use uuid::Uuid;

use super::{Touched, touched::PARTS};
use crate::{Column, Id, Part, Resource, Result, Topic, Tx};

const MOST: usize = 100;

/// Something of a record that its history tells: one of its fields, or all the rows of a kind that belong to it.
pub struct InHistory<T> {
    field: String,
    of: PhantomData<fn() -> T>,
}

impl<T, V> From<Column<T, V>> for InHistory<T> {
    fn from(column: Column<T, V>) -> Self {
        Self {
            field: column.name.to_owned(),
            of: PhantomData,
        }
    }
}

impl<T: Resource> InHistory<T> {
    /// The rows of this kind, whole: `InHistory::parts::<Line>()`.
    pub fn parts<P: Part<Of = T>>() -> Self {
        Self {
            field: format!("{PARTS}{}", P::TABLE),
            of: PhantomData,
        }
    }
}

impl Tx {
    /// Takes these fields of these records out of all the audit has of them, for good, in this transaction: what they were is told by no
    /// history any more, nor by the bin, from which the records go whole. What is written of this transaction says which fields went, by
    /// whom and when, and has nothing of them, whether they are changed here before or after. Who did what, and every other field, stays;
    /// and what was chosen to be proved agrees as before. What the records say now is the caller's to empty or delete.
    /// Not of a field by which [`Resource::visible`] judges: who is told that one was deleted is known by what the audit has of it.
    pub async fn erase_history<T: Resource>(
        &self,
        ids: &[Id<T>],
        fields: &[InHistory<T>],
    ) -> Result<()> {
        self.known::<T>()?;
        let mut fields: Vec<String> = fields.iter().map(|one| one.field.clone()).collect();
        fields.sort();
        fields.dedup();
        let mut ids: Vec<Uuid> = ids.iter().map(|id| id.uuid()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() || fields.is_empty() {
            return Ok(());
        }
        if ids.len() > MOST {
            let n = ids.len();
            return Err(anyhow!("the history of {n} records at once: at most {MOST}").into());
        }
        if !self.0.action.audited {
            let action = self.action();
            return Err(anyhow!("{action} erases history and is not in the audit itself").into());
        }
        let judged = T::visible();
        if let Some(field) = fields.iter().find(|f| judged.reads().contains(&f.as_str())) {
            let kind = T::NAME;
            return Err(anyhow!("who sees a {kind} is judged by {field}: it stays").into());
        }
        self.nothing_moves().await?;
        let sql = format!(
            "SELECT id FROM {} WHERE id = ANY ($1) ORDER BY id FOR UPDATE",
            T::TABLE
        );
        self.rows_of(&sql, &[&ids]).await?;
        for id in &ids {
            self.erases_in_audit(T::NAME, *id, &fields).await?;
        }
        self.sees_anew();
        self.goes_from_bin::<T>(&ids).await?;
        for id in ids {
            let mut all = self.changes();
            let unchecked = all.unchecked.get(&(T::TABLE, id)).copied();
            let by_right = all.by_right.get(&(T::TABLE, id)).cloned();
            all.touched.push(Touched {
                kind: T::NAME,
                id,
                changes: None,
                personal: None,
                op: None,
                unchecked,
                by_right,
                erased: None,
            });
            let its = all.erased.entry((T::NAME, id)).or_default();
            its.extend(fields.iter().cloned());
            drop(all);
            self.changed(Topic::of(T::NAME, id));
        }
        Ok(())
    }
}
