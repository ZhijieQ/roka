use anyhow::anyhow;
use roka_database::Batch;
use uuid::Uuid;

use crate::{Id, Resource, Result, Tx};

const NEXT: &str = "INSERT INTO roka.numbering (name, segment, last) VALUES ($1, $2, 1) ON CONFLICT (name, segment) DO UPDATE SET last = roka.numbering.last + 1 RETURNING last";

const NEXT_RUNNING: &str = "INSERT INTO roka.running (name, segment, last) VALUES ($1, $2, 1) ON CONFLICT (name, segment) DO UPDATE SET last = roka.running.last + 1 RETURNING last";

pub(super) struct Numbered {
    pub(super) table: &'static str,
    pub(super) id: Uuid,
    column: &'static str,
    numbering: &'static str,
    segment: String,
}

impl Numbered {
    pub(super) fn order(&self) -> (&'static str, &str) {
        (self.numbering, &self.segment)
    }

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

    /// The next number of `numbering` in `segment` (a company and a month, `format!("{company}/2026-12")`), where numbers may skip: had at
    /// once, however many take one, and whoever holds one keeps nobody waiting. A segment begins at 1 when it is first asked for, with
    /// nothing to be made for it before. No number is given twice in a segment. A number whose transaction is not kept is gone: there are
    /// gaps; and who has the lower number may commit after who has the higher. A system that counted a segment itself before goes on from its
    /// own last number: `SELECT roka.running_start('orders.number', '2026-12', …)` in a migration.
    pub async fn running_number(
        &self,
        numbering: &'static str,
        segment: impl Into<String>,
    ) -> Result<i64> {
        let segment = segment.into();
        if self.changes().numbers_by_itself {
            return self.scalar_of(NEXT_RUNNING, &[&numbering, &segment]).await;
        }
        self.context().running.next(numbering, segment).await
    }

    /// From now on running numbers are taken in this transaction, not past it: it wrote itself where they are counted, and past it they
    /// would wait for its own end.
    #[doc(hidden)]
    pub fn numbers_by_itself(&self) {
        self.changes().numbers_by_itself = true;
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
