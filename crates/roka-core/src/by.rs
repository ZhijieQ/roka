//! By which grant something was done: the tightest of those that would have let him, and what of it whoever did it is told.

use jiff::Timestamp;
use serde::Serialize;
use uuid::Uuid;

use crate::{Account, Caller, Choice, Grant, Held, Id, Resource, Schema, Scope, Tx, Way};

/// By what right something was done ([`Tx::by_right`]): to be kept with it, for who asks later why he could.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ByRight {
    /// Of whom, where it was by the right of somebody he stands in for; none: by his own.
    pub of: Option<Id<Account>>,
    /// The grant that let it be: the tightest where more than one would have. Several where no single one would, or where it was not
    /// asked over what. None where it was by no grant: over what is his own, by what was shared with him, or for the system.
    pub grants: Vec<Id<Grant>>,
}

/// Over what a role is held, in one word; of a place it is told beside it which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum Over {
    Everything,
    Own,
    Place,
}

/// By what right something was done, as whoever did it is told: no more than what is his to know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "ByWhich")]
pub struct By {
    /// Whom he did it for, where only the right of that one let him; left out where it was his own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_id: Option<Id<Account>>,
    /// The grant that let him, the tightest of several; more than one where only these together did, or where it was not asked over
    /// what. None where it took none: what is his own, or was shared with him.
    pub grants: Vec<ByGrant>,
}

/// One of the grants he did it by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "ByGrant")]
pub struct ByGrant {
    /// Left out where it is that of another, whom he stands in for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Id<Grant>>,
    pub role: String,
    /// What the role is called.
    pub title: String,
    pub scope: Over,
    pub place_kind: Option<String>,
    pub place_id: Option<Uuid>,
    /// In the place and all within it; else in the place alone.
    pub below: bool,
    /// Left out where it has no end, and where it is that of another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
    /// Who gave it to him. Left out where it was the system; and, for it is not theirs to know, for who came with a key, and where it is
    /// that of another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given_by: Option<Id<Account>>,
}

/// How tightly a grant holds whoever has it: the tightest is the least. First over how much, then what its role lets him do, then for
/// how long; of two that are alike in all of this, the one that was given first. No two are the same, and nothing in it hangs on
/// where or when it is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Tight {
    /// Over his own, in a place, over everything.
    wide: u8,
    /// How many places.
    places: usize,
    below: bool,
    /// How many permissions; the last of all: whatever there is.
    does: usize,
    for_good: bool,
    until: Option<Timestamp>,
    given: Uuid,
}

impl Held {
    pub(crate) fn tight(&self, grant: &Grant) -> Tight {
        let (wide, places, below) = match &grant.scope {
            Scope::Own => (0, 0, false),
            Scope::Place { kind, id, below } => (1, self.how_many(kind, *id, *below), *below),
            Scope::Everything => (2, 0, false),
        };
        Tight {
            wide,
            places,
            below,
            does: match grant.role.all {
                true => usize::MAX,
                false => grant.role.permissions.len(),
            },
            for_good: grant.until.is_none(),
            until: grant.until,
            given: grant.id.uuid(),
        }
    }
    /// The tightest first.
    pub(crate) fn by_tightness(&self, grants: &mut [&Grant]) {
        if grants.len() > 1 {
            grants.sort_by_cached_key(|one| self.tight(one));
        }
    }
}

impl Caller {
    /// What he is told of the right he did something by.
    fn told(&self, right: &ByRight) -> By {
        let held = match right.of {
            None => Some(&self.held),
            Some(other) => {
                let mut others = self.held.stands_for().iter();
                others.find(|one| one.account == other).map(|one| &one.held)
            }
        };
        let own = right.of.is_none();
        // Who has a key may be anybody: who gives what to whom is nothing to him.
        let himself = own && self.way == Way::Person && self.key.is_none();
        let mut grants = Vec::with_capacity(right.grants.len());
        for id in &right.grants {
            let its = |one: &&Grant| one.id == *id;
            let Some(one) = held.and_then(|held| held.grants.iter().find(its)) else {
                continue;
            };
            let (scope, place, below) = match &one.scope {
                Scope::Everything => (Over::Everything, None, true),
                Scope::Own => (Over::Own, None, true),
                Scope::Place { kind, id, below } => (Over::Place, Some((kind, *id)), *below),
            };
            grants.push(ByGrant {
                id: own.then_some(one.id),
                role: one.role.name.clone(),
                title: one.role.title.clone(),
                scope,
                place_kind: place.map(|(kind, _)| kind.clone()),
                place_id: place.map(|(_, id)| id),
                below,
                until: one.until.filter(|_| own),
                given_by: one.given_by.filter(|_| himself),
            });
        }
        By {
            for_id: right.of,
            grants,
        }
    }
}

impl Tx {
    /// By which grant this was done to a record, for the answer: what [`Tx::by_right`] says, as he is told it. No question to the
    /// database. A record that is opened in here to be answered with ([`Tx::open`]) has it already.
    pub fn by<T: Resource>(&self, id: Id<T>) -> By {
        self.caller().told(&self.by_right(id))
    }
    /// The same of what is about no record this locked or made: by the first right that was asked for here.
    pub fn by_first(&self) -> By {
        self.caller().told(&self.by_first_right())
    }
}
