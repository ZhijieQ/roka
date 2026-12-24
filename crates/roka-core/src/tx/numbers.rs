//! Numbers of a record, as people read them: with gaps from a sequence, or without any. Without gaps, at once and without waiting
//! for anybody cannot be had together: whoever comes while a number may still come to nothing gets the next, which leaves a gap where
//! it does, or waits. So there are three, and each goes without one of these.

use anyhow::anyhow;
use roka_database::Batch;
use uuid::Uuid;

use crate::{Id, Resource, Result, Tx};

/// The next number of a numbering ($1) in a segment ($2). Its row is locked until the transaction ends.
const NEXT: &str = "INSERT INTO roka.numbering (name, segment, last) VALUES ($1, $2, 1) ON CONFLICT (name, segment) DO UPDATE SET last = roka.numbering.last + 1 RETURNING last";

/// A gapless number to be written into a column of a record this transaction made.
pub(super) struct Numbered {
    pub(super) table: &'static str,
    pub(super) id: Uuid,
    column: &'static str,
    numbering: &'static str,
    segment: String,
}

impl Numbered {
    /// What they are counted by: of the same, each stays behind the one asked for before it.
    pub(super) fn order(&self) -> (&'static str, &str) {
        (self.numbering, &self.segment)
    }

    /// Its statement with the commit: the number is taken and written in one, and a record that is not there exactly once fails
    /// it there, before the commit, so no number is used for nothing.
    pub(super) fn into_batch(self, last: &mut Batch) {
        let sql = format!(
            "WITH n AS ({NEXT}), written AS (UPDATE {} SET {} = n.last FROM n WHERE id = $3 RETURNING 1) SELECT 1 / (count(*) = 1)::int FROM written",
            self.table, self.column
        );
        last.change(
            "numbering",
            None,
            sql,
            vec![
                Box::new(self.numbering),
                Box::new(self.segment),
                Box::new(self.id),
            ],
        );
    }
}

impl Tx {
    /// The next number of a sequence the module made in its migrations (`CREATE SEQUENCE orders.number`): the numbering to take
    /// unless the law or a reconciliation needs every number. It never waits for anybody, and a number whose transaction is not
    /// kept is gone: there are gaps.
    pub async fn sequence_number(&self, sequence: &'static str) -> Result<i64> {
        self.scalar_of("SELECT nextval($1::text::regclass)", &[&sequence])
            .await
    }

    /// A number without gaps, had at once: the next of `numbering` in `segment`, the same that [`gapless_number`](Self::gapless_number)
    /// counts. Whoever numbers in the same segment waits from here until this transaction ends, and where it comes to nothing the
    /// next has this number. So it is taken last, when all is judged and locked, and is written into a record before the
    /// commit: one that is not is a gap.
    #[must_use = "a number that is written nowhere is a gap"]
    pub async fn gapless_number_now(
        &self,
        numbering: &'static str,
        segment: impl Into<String>,
    ) -> Result<i64> {
        self.scalar_of(NEXT, &[&numbering, &segment.into()]).await
    }

    /// Numbers without gaps, for those that must run on unbroken (invoices, vouchers): the next number of `numbering` in
    /// `segment` (one per year, per company…; `""` where it has none) is written into `column` of a record this transaction
    /// made, with the commit. Taken there, at the very end: whoever numbers in the same numbering and segment waits only for
    /// the commit, and a number never kept never was. The record has the number once it is committed; until then the column
    /// holds what it was made with. A system that counted it itself before goes on from its own last number:
    /// `SELECT roka.numbering_start('invoices.number', '2026', …)` in a migration.
    pub fn gapless_number<T: Resource, V>(
        &self,
        id: Id<T>,
        column: crate::Column<T, V>,
        numbering: &'static str,
        segment: impl Into<String>,
    ) -> Result<()> {
        let mut changes = self.changes();
        if !changes.created.contains(&(T::TABLE, id.uuid())) {
            return Err(anyhow!(
                "a gapless number for {} {id}, which this transaction did not make: it would change unseen in the audit",
                T::NAME
            )
            .into());
        }
        if changes
            .numbered
            .iter()
            .any(|n| n.table == T::TABLE && n.id == id.uuid() && n.column == column.name)
        {
            return Err(anyhow!(
                "a second gapless number for {}.{} of {} {id}: it would take two",
                T::TABLE,
                column.name,
                T::NAME
            )
            .into());
        }
        changes.numbered.push(Numbered {
            table: T::TABLE,
            id: id.uuid(),
            column: column.name,
            numbering,
            segment: segment.into(),
        });
        Ok(())
    }
}
