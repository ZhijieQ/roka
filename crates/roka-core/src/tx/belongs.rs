//! What belongs to the record that names it ([`crate::Belonging`]): it comes and goes as the field that names it is written.

use std::collections::HashSet;

use uuid::Uuid;

use crate::{Comes, Moves, Record, Resource, Result, Tx};

impl Tx {
    /// What the fields of this one name that is then its own.
    pub(super) fn own<R: Record>(&self, it: &R) -> Vec<Comes> {
        let fields = self.context().kinds.owning(R::points());
        let named = fields.filter_map(|p| {
            Some(Comes {
                to: Uuid::nil(),
                id: it.uuid_in(p.field)?,
                field: p.field,
                types: p.types,
            })
        });
        named.collect()
    }

    /// Of a record of this kind, or of its parts: what named these before names those now.
    pub(super) fn owns(into: &mut Moves, record: Uuid, before: Vec<Uuid>, now: Vec<Comes>) {
        let named: HashSet<Uuid> = now.iter().map(|one| one.id).collect();
        let gone = before.iter().filter(|id| !named.contains(*id));
        into.goes.extend(gone.map(|id| (record, *id)));
        let new = now.into_iter().filter(|one| !before.contains(&one.id));
        into.comes
            .extend(new.map(|one| Comes { to: record, ..one }));
    }

    pub(super) async fn have_moved(&self, moves: Moves) -> Result<()> {
        if moves.comes.is_empty() && moves.goes.is_empty() {
            return Ok(());
        }
        match self.context().kinds.belonging() {
            Some(it) => (it.moves)(self.clone(), moves).await,
            None => Ok(()),
        }
    }
}

impl Moves {
    pub(super) fn of<T: Resource>() -> Self {
        Self {
            kind: T::NAME,
            comes: Vec::new(),
            goes: Vec::new(),
        }
    }
}
