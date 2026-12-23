//! Who may do what, and to which data. An action has a [`Permission`]; a [`Role`] is a set of them, which is data and can be
//! changed while the system runs; a [`Grant`] gives somebody a role within a [`Scope`]. What is not granted is not allowed.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use uuid::Uuid;

use crate::{Id, Places, Topic};

/// Something that can be allowed: `Permission::new("orders.refund", "Give the money of an order back")`. The name stays as it is
/// once it is out, for roles in the database have it. It is held over everything, and in the kinds of places it says
/// ([`Permission::in_places`]): a role given in another place would let nobody do it, and nobody would see why.
#[derive(Clone, Copy, Debug)]
pub struct Permission {
    pub name: &'static str,
    pub title: &'static str,
    pub places: HeldIn,
}

/// The kinds of places a permission can be held in, beside over everything.
#[derive(Clone, Copy, Debug)]
pub enum HeldIn {
    None,
    These(&'static [Place]),
    Any,
}

impl Permission {
    pub const fn new(name: &'static str, title: &'static str) -> Self {
        Self {
            name,
            title,
            places: HeldIn::None,
        }
    }
    /// It can be held in these kinds of places: `.in_places(&[STORE])`.
    #[must_use]
    pub const fn in_places(self, places: &'static [Place]) -> Self {
        Self {
            places: HeldIn::These(places),
            ..self
        }
    }
    /// It can be held in whatever kinds of places the system has: for what knows none of them itself.
    #[must_use]
    pub const fn in_any_place(self) -> Self {
        Self {
            places: HeldIn::Any,
            ..self
        }
    }
    /// Whether it can be held in places of this kind.
    pub fn held_in(&self, kind: &str) -> bool {
        match self.places {
            HeldIn::None => false,
            HeldIn::These(places) => places.iter().any(|place| place.name == kind),
            HeldIn::Any => true,
        }
    }
}
impl PartialEq for Permission {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for Permission {}

/// Who a route is for. A [`Permission`] is one as well: whoever holds it, over whatever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Public,
    SignedIn,
    Needs(Permission),
}
/// Anybody, signed in or not.
pub const PUBLIC: Access = Access::Public;
/// Whoever is signed in; what he may do with which data is for the rules of that data to say.
pub const SIGNED_IN: Access = Access::SignedIn;

impl From<Permission> for Access {
    fn from(permission: Permission) -> Self {
        Self::Needs(permission)
    }
}

/// A role the program comes with. Whoever may manage roles can change what is in it.
#[derive(Clone, Copy, Debug)]
pub struct Role {
    pub name: &'static str,
    pub title: &'static str,
    pub permissions: &'static [Permission],
    /// For the accounts of programs (what a carrier reports by): a page that gives roles to people does not offer it.
    pub for_programs: bool,
}

impl Role {
    pub const fn new(
        name: &'static str,
        title: &'static str,
        permissions: &'static [Permission],
    ) -> Self {
        Self {
            name,
            title,
            permissions,
            for_programs: false,
        }
    }
    #[must_use]
    pub const fn for_programs(self) -> Self {
        Self {
            for_programs: true,
            ..self
        }
    }
}

/// A kind of place that data belongs to and a role can be held in: a store, a branch, a project. What that is only the
/// system knows that uses this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: &'static str,
}

impl Place {
    pub const fn new(name: &'static str) -> Self {
        Self { name }
    }
    /// One of them.
    pub fn at(self, id: impl Into<Uuid>) -> PlaceAt {
        PlaceAt {
            place: self,
            id: id.into(),
        }
    }
}

/// One place of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceAt {
    pub place: Place,
    pub id: Uuid,
}
impl From<PlaceAt> for Topic {
    fn from(at: PlaceAt) -> Self {
        Self::of(at.place.name, at.id)
    }
}

/// Over which data a role is held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Everything,
    /// What belongs to whoever holds it.
    Own,
    /// In a place, and (`below`) all within it.
    Place {
        kind: String,
        id: Uuid,
        below: bool,
    },
}
impl From<PlaceAt> for Scope {
    fn from(at: PlaceAt) -> Self {
        Self::Place {
            kind: at.place.name.to_owned(),
            id: at.id,
            below: true,
        }
    }
}

/// What is in a role at the moment.
#[derive(Clone, Debug, Default)]
pub struct RoleNow {
    pub name: String,
    /// All there are, and those still to come.
    pub all: bool,
    pub permissions: BTreeSet<String>,
}

/// One role somebody holds now.
#[derive(Clone, Debug)]
pub struct Grant {
    pub role: Arc<RoleNow>,
    pub scope: Scope,
}

/// All that somebody may do, as it is at this request.
#[derive(Clone, Default)]
pub struct Held {
    grants: Vec<Grant>,
    places: Arc<Places>,
    /// With a key that is only for some things, no more than these.
    only: Option<Arc<BTreeSet<String>>>,
    /// What he may do with some record or other that was shared with him.
    shared: BTreeSet<String>,
    /// How far each permission goes, once it was asked: a request asks the same of every kind and every operation.
    reached: Arc<Mutex<HashMap<String, Arc<Reach>>>>,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("grants", &self.grants)
            .field("only", &self.only)
            .finish_non_exhaustive()
    }
}

/// How far a permission goes for somebody.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    pub everything: bool,
    pub own: bool,
    /// By kind of place, in order.
    pub places: HashMap<String, Vec<Uuid>>,
}

impl Reach {
    pub fn is_none(&self) -> bool {
        !self.everything && !self.own && self.places.is_empty()
    }
    /// Whether it goes as far as the other at least.
    pub fn includes(&self, other: &Self) -> bool {
        self.everything
            || (!other.everything
                && (!other.own || self.own)
                && other.places.iter().all(|(kind, ids)| {
                    let mine = self.places.get(kind);
                    ids.iter()
                        .all(|id| mine.is_some_and(|m| m.binary_search(id).is_ok()))
                }))
    }
    pub fn covers(&self, at: PlaceAt) -> bool {
        self.everything
            || self
                .places
                .get(at.place.name)
                .is_some_and(|ids| ids.binary_search(&at.id).is_ok())
    }
}

impl Held {
    pub fn new(grants: Vec<Grant>, places: Arc<Places>) -> Self {
        Self {
            grants,
            places,
            only: None,
            shared: BTreeSet::new(),
            reached: Arc::default(),
        }
    }
    #[must_use]
    pub fn with_shared(self, permissions: impl IntoIterator<Item = String>) -> Self {
        Self {
            shared: permissions.into_iter().collect(),
            ..self
        }
    }
    #[must_use]
    pub fn only(self, permissions: BTreeSet<String>) -> Self {
        Self {
            only: Some(Arc::new(permissions)),
            reached: Arc::default(),
            ..self
        }
    }

    /// Whether whatever it is that lets him do this is open to him at all, with this key.
    pub(crate) fn lets(&self, permission: &str) -> bool {
        self.only
            .as_ref()
            .is_none_or(|only| only.contains(permission))
    }

    /// Whether some record or other was shared with him for this, and is open to him with this key.
    pub(crate) fn shared(&self, permission: &str) -> bool {
        self.shared.contains(permission) && self.lets(permission)
    }

    /// Each grant is weighed whole, its role with its scope; what they give together is all of it.
    pub fn reach(&self, permission: &str) -> Arc<Reach> {
        let mut all = self.reached.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = all.get(permission) {
            return known.clone();
        }
        let reach = Arc::new(self.weighed(permission));
        all.insert(permission.to_owned(), reach.clone());
        reach
    }

    fn weighed(&self, permission: &str) -> Reach {
        let mut reach = Reach::default();
        if !self.lets(permission) {
            return reach;
        }
        for grant in &self.grants {
            if !grant.role.all && !grant.role.permissions.contains(permission) {
                continue;
            }
            match &grant.scope {
                Scope::Everything => reach.everything = true,
                Scope::Own => reach.own = true,
                Scope::Place { kind, id, below } => {
                    let ids = reach.places.entry(kind.clone()).or_default();
                    if *below {
                        ids.extend(self.places.within(kind, *id));
                    } else {
                        ids.push(*id);
                    }
                }
            }
        }
        for ids in reach.places.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        reach
    }

    /// How far each of these goes. Dozens of permissions reach the same thousands of places: those held by the same grants share
    /// what is found of them, so it is looked for once, and can be said once.
    pub fn reaches(&self, permissions: &[&str]) -> Vec<Arc<Reach>> {
        let mut found: HashMap<Vec<usize>, Arc<Reach>> = HashMap::new();
        let mut each = Vec::with_capacity(permissions.len());
        for permission in permissions {
            let by = |(at, grant): (usize, &Grant)| {
                let gives = grant.role.all || grant.role.permissions.contains(*permission);
                (gives && self.lets(permission)).then_some(at)
            };
            let by = self.grants.iter().enumerate().filter_map(by).collect();
            let reach = found.entry(by).or_insert_with(|| self.reach(permission));
            each.push(reach.clone());
        }
        each
    }

    /// Whether he holds all that the other holds, as far: so that what he does to the other's account gives him nothing.
    pub fn outranks(&self, other: &Self) -> bool {
        other.grants.iter().all(|grant| {
            if grant.role.all {
                return self.lets_all()
                    && self
                        .grants
                        .iter()
                        .any(|g| g.role.all && g.scope == Scope::Everything);
            }
            grant
                .role
                .permissions
                .iter()
                .all(|p| self.reach(p).includes(&other.reach(p)))
        })
    }
    fn lets_all(&self) -> bool {
        self.only.is_none()
    }

    /// Whether he holds nothing at all: nothing but what is open to all can be done in his name.
    pub fn is_nothing(&self) -> bool {
        let gives = |grant: &Grant| grant.role.all || !grant.role.permissions.is_empty();
        self.shared.is_empty() && !self.grants.iter().any(gives)
    }

    /// Whether he holds it over anything at all.
    pub fn has(&self, permission: &str) -> bool {
        self.lets(permission)
            && (self.shared.contains(permission)
                || self
                    .grants
                    .iter()
                    .any(|g| g.role.all || g.role.permissions.contains(permission)))
    }

    /// Every permission held over something, for a page to draw its menu by. `known` are those there are.
    pub fn permissions<'a>(&self, known: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        known.into_iter().filter(|name| self.has(name)).collect()
    }
}

impl<T> From<Id<T>> for Topic
where
    T: crate::Resource,
{
    fn from(id: Id<T>) -> Self {
        Self::of(T::NAME, id.uuid())
    }
}
