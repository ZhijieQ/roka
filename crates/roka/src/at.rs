use roka_core::{Permission, PlaceAt, Reader, Result, Schema, Tx, refuse};
use serde::Deserialize;
use uuid::Uuid;

/// Where what the people who run a system set counts: in a place, with its kind; everywhere where nothing is said.
#[derive(Deserialize, Schema)]
pub(crate) struct At {
    pub place_kind: Option<String>,
    pub place_id: Option<Uuid>,
}

impl At {
    pub(crate) fn place(&self, db: &Reader) -> Result<Option<PlaceAt>> {
        match (&self.place_kind, self.place_id) {
            (Some(kind), Some(id)) => {
                let place = db.context().places.named(kind);
                Ok(Some(place.ok_or_else(|| refuse("place_unknown"))?.at(id)))
            }
            (None, None) => Ok(None),
            _ => Err(refuse("place_missing")),
        }
    }

    /// Refuses who does not hold it there.
    pub(crate) fn require(&self, tx: &Tx, permission: Permission) -> Result<()> {
        match self.place(tx)? {
            Some(at) => tx.require(permission, at),
            None => tx.require_everywhere(permission),
        }
    }
}
