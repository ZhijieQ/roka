//! The grants something is done by, of one person.

use crate::{Account, ByRight, Grant, Held, Id, by::Tight};

/// The tightest first, with how tight they are: what takes several together is not as tight as what one gives.
#[derive(Default)]
pub(super) struct Grants {
    ids: Vec<Id<Grant>>,
    pub tight: (bool, Option<Tight>),
}

impl Grants {
    pub fn of(held: &Held, mut grants: Vec<&Grant>) -> Self {
        held.by_tightness(&mut grants);
        Self {
            ids: grants.iter().map(|one| one.id).collect(),
            tight: (grants.len() > 1, grants.first().map(|one| held.tight(one))),
        }
    }
    /// The tightest of those that are enough by themselves; else it takes all of them together.
    pub fn enough<'a>(held: &Held, all: Vec<&'a Grant>, alone: impl Fn(&'a Grant) -> bool) -> Self {
        let mut enough: Vec<_> = match all.len() {
            0 | 1 => Vec::new(),
            _ => all.iter().copied().filter(|one| alone(one)).collect(),
        };
        if enough.is_empty() {
            return Self::of(held, all);
        }
        held.by_tightness(&mut enough);
        enough.truncate(1);
        Self::of(held, enough)
    }
    /// Of whom: none, where they are his own.
    pub fn by(self, of: Option<Id<Account>>) -> ByRight {
        let grants = self.ids;
        ByRight { of, grants }
    }
}

/// Of those he stands in for who may, the one whose grant is the tightest.
pub(super) fn tightest(others: impl Iterator<Item = (Id<Account>, Grants)>) -> ByRight {
    let one = others.min_by_key(|(_, grants)| grants.tight);
    one.map_or_else(ByRight::default, |(of, grants)| grants.by(Some(of)))
}
