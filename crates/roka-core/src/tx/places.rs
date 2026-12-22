//! Places put within others ([`crate::Tree`]).

use anyhow::anyhow;
use roka_database::{Batch, Got};
use uuid::Uuid;

use crate::{PlaceAt, Result, Tx};

impl Tx {
    /// Whether a place may be put within another of its kind: not within itself, nor within one that is within it, or none of
    /// them would lead to the top any more. Asked before it is moved; until this transaction is over nobody else moves one of the
    /// kind, so that no two moves make a circle together.
    pub async fn may_lie_within(&self, at: PlaceAt, within: impl Into<Uuid>) -> Result<bool> {
        let Some(tree) = self.context().places.parents(at.place.name) else {
            return Err(anyhow!(
                "a {} is within no other: Module::nested_place says which each is in",
                at.place.name
            )
            .into());
        };
        let mut batch = Batch::default();
        // A statement of its own: what the one before moved is seen by the next.
        batch.read(
            "one moves a place at a time",
            "SELECT pg_advisory_xact_lock(hashtextextended('roka.places.' || $1, 0))",
            vec![Box::new(at.place.name)],
        );
        batch.read(
            "whether a place is within another",
            format!(
                "WITH RECURSIVE tree(id, within) AS NOT MATERIALIZED ({tree}), up(id) AS (SELECT $1::uuid UNION SELECT tree.within FROM up JOIN tree USING (id) WHERE tree.within IS NOT NULL) SELECT NOT EXISTS (SELECT FROM up WHERE id = $2)"
            ),
            vec![Box::new(within.into()), Box::new(at.id)],
        );
        let last = self.send_batch(batch).await?.pop().map(Got::rows);
        let rows = last.unwrap_or_default();
        let row = rows
            .first()
            .ok_or_else(|| anyhow!("nothing said of the places"))?;
        Ok(row.try_get(0)?)
    }
}
