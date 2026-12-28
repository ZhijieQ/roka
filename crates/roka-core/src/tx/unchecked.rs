//! What a module does past what the caller may see, with the reason written where it does.

use std::collections::HashMap;

use roka_database::Batch;
use tokio_postgres::types::FromSql;

use super::{Asking, write::Key};
use crate::{
    Account, Id, Part, Reader, Record, Refusal, Resource, Result, Tx, Which, anyone, cold::His,
    which::Sight,
};

/// Everything there is, whoever the caller: [`Reader::unchecked`]. Records are found, counted and locked as ever, but all of
/// them and each whole; and statements of one's own may be over the tables of a [`Resource`].
pub struct Unchecked<'a, D> {
    pub(super) db: &'a D,
    /// In the audit of what becomes of a record locked so; of the rest, said where it is written (a check lists them all).
    pub(super) why: &'static str,
}

impl<D: AsRef<Reader>> Unchecked<'_, D> {
    /// As [`Reader::find`].
    pub async fn find<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<T> {
        self.find_maybe(which)
            .await?
            .ok_or_else(|| Refusal::not_found().into())
    }
    pub async fn find_maybe<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Option<T>> {
        let db = self.db.as_ref();
        db.find_one(which.into(), Sight::Whole).await
    }
    pub async fn find_all<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Vec<T>> {
        let db = self.db.as_ref();
        db.find_them(which.into(), Sight::Whole).await
    }
    pub async fn count<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<i64> {
        self.db
            .as_ref()
            .count_them(which.into(), Sight::Whole)
            .await
    }
    pub async fn exists<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<bool> {
        self.db.as_ref().is_any(which.into(), Sight::Whole).await
    }
    /// 404 only where the record is not there.
    pub async fn parts_of<P: Part>(&self, of: Id<P::Of>) -> Result<Vec<P>> {
        self.db.as_ref().parts_of_one(of, Sight::Whole).await
    }
    pub async fn parts_of_all<P: Part>(
        &self,
        of: &[Id<P::Of>],
    ) -> Result<HashMap<Id<P::Of>, Vec<P>>> {
        self.db.as_ref().parts_of_many(of, Sight::Whole).await
    }

    /// A query of one's own, for what the calls above do not say: sums, several tables.
    pub async fn all<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<T>> {
        let db = self.db.as_ref();
        db.reads_by_itself(sql);
        db.all_of(sql, with).await
    }
    /// The same for what somebody is given of himself: of what is old and what was deleted too. `$1` is his account, and nothing else is asked with.
    pub async fn all_his<T: Record>(
        &self,
        account: Id<Account>,
        table: &str,
        sql: &str,
    ) -> Result<Vec<T>> {
        let mut all = self.all(sql, &[&account]).await?;
        let db = self.db.as_ref();
        for row in db.his_in_blocks(table, None, account, sql).await? {
            all.push(T::read(&row)?);
        }
        Ok(all)
    }
    pub async fn maybe<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Option<T>> {
        let db = self.db.as_ref();
        db.reads_by_itself(sql);
        db.maybe_of(sql, with).await
    }
    pub async fn one<T: Record>(&self, sql: &str, with: Asking<'_>) -> Result<T> {
        self.maybe(sql, with)
            .await?
            .ok_or_else(|| Refusal::not_found().into())
    }
    pub async fn scalar<V: for<'a> FromSql<'a>>(&self, sql: &str, with: Asking<'_>) -> Result<V> {
        let db = self.db.as_ref();
        db.reads_by_itself(sql);
        db.scalar_of(sql, with).await
    }
}

impl Unchecked<'_, Tx> {
    /// Locks one whoever the caller is, to change it as what follows from something he may do (a booking confirmed when the
    /// payment he records for it came in). Written in a function of the module the record belongs to, which another module
    /// calls: that module alone says why its record moves so. It is read whole, past the rules of its fields. Saved or deleted,
    /// it is in the audit as ever, by him, with `why` (`roka.unchecked` in its detail).
    pub async fn lock<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<T> {
        self.db
            .lock_one(which.into(), &anyone().into(), Sight::Whole, Some(self.why))
            .await
    }
    /// The same for many, as [`Tx::lock_all`].
    pub async fn lock_all<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Vec<T>> {
        self.db
            .lock_them(which.into(), &anyone().into(), Sight::Whole, Some(self.why))
            .await
    }
    /// As [`Tx::hold`].
    pub async fn hold<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<T> {
        self.db.hold_one(which.into(), Sight::Whole).await
    }
    pub async fn hold_all<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Vec<T>> {
        self.db.hold_them(which.into(), Sight::Whole).await
    }
    /// As [`Tx::insert_or_lock`].
    pub async fn insert_or_lock<T: Resource>(&self, it: &T, key: impl Key<T>) -> Result<T> {
        self.insert_or_lock_all(std::slice::from_ref(it), key)
            .await?
            .pop()
            .ok_or_else(|| Refusal::not_found().into())
    }
    pub async fn insert_or_lock_all<T: Resource>(
        &self,
        all: &[T],
        key: impl Key<T>,
    ) -> Result<Vec<T>> {
        let (key, operation) = (key.columns(), anyone().into());
        self.db
            .make_or_lock(all, key, &operation, Sight::Whole, Some(self.why))
            .await
    }

    /// Makes something in a place without its having been asked whether the caller may ([`Tx::insert`]): what everybody may, or what
    /// follows from what he did. It is in the audit as ever, with `why`.
    pub async fn insert<T: Resource>(&self, it: &T) -> Result<()> {
        self.insert_all(std::slice::from_ref(it)).await
    }
    pub async fn insert_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        self.db.put_in(all, Some(self.why)).await
    }

    /// Sends one statement and gives how many rows it changed: none of it is in the audit.
    pub async fn execute(&self, sql: &str, with: Asking<'_>) -> Result<u64> {
        self.db.execute_of(sql, with).await
    }
    /// Empties what a table says of somebody who goes, in what is old too, which nothing else changes: `is` says which rows are his, he
    /// being `$1`, and `sets` what stands in each column from then on, an expression over the row as it is.
    pub async fn empties(
        &self,
        account: Id<Account>,
        table: &str,
        is: &str,
        sets: &[(&str, &str)],
    ) -> Result<u64> {
        let sets = sets.iter();
        let his = His {
            table: table.to_owned(),
            is: is.to_owned(),
            sets: Some(
                sets.map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                    .collect(),
            ),
            ..His::default()
        };
        self.db.forgets(&his, account).await
    }
    /// The same, where his rows go altogether.
    pub async fn removes(&self, account: Id<Account>, table: &str, is: &str) -> Result<u64> {
        let his = His {
            table: table.to_owned(),
            is: is.to_owned(),
            ..His::default()
        };
        self.db.forgets(&his, account).await
    }
    /// Statements that are sent with the commit, as [`Tx::with_commit`].
    pub fn with_commit(&self, add: impl FnOnce(&mut Batch)) {
        add(&mut self.db.changes().last);
    }
}
