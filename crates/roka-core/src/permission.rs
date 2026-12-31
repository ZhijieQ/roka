use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{Account, Id, Topic, Trees};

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
    /// Whether it cannot be held in any one place: who holds it, holds it over everything.
    pub fn is_in_no_place(&self) -> bool {
        matches!(self.places, HeldIn::None)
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
    /// Those who hold it in this place, or around it: to tell them something.
    pub const fn at(self, place: PlaceAt) -> RoleAt {
        RoleAt {
            role: self.name,
            place: Some(place),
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

/// Those who hold a role, wherever or in one place.
#[derive(Clone, Copy, Debug)]
pub struct RoleAt {
    pub role: &'static str,
    pub place: Option<PlaceAt>,
}
impl From<&Role> for RoleAt {
    fn from(role: &Role) -> Self {
        Self {
            role: role.name,
            place: None,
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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    /// What it is called.
    pub title: String,
    /// All there are, and those still to come.
    pub all: bool,
    pub permissions: BTreeSet<String>,
}

/// One role somebody holds now.
#[derive(Clone, Debug)]
pub struct Grant {
    /// By which it can be found afterwards, when it is over too.
    pub id: Id<Grant>,
    pub role: Arc<RoleNow>,
    pub scope: Scope,
    /// Until when; none: until it is taken back.
    pub until: Option<Timestamp>,
    /// None: the system.
    pub given_by: Option<Id<Account>>,
}

/// All that somebody may do, as it is at this request.
#[derive(Clone, Default)]
pub struct Held {
    pub(crate) grants: Vec<Grant>,
    trees: Arc<Trees>,
    pub(crate) only: Option<Arc<BTreeSet<String>>>,
    pub(crate) shared: BTreeMap<String, String>,
    reached: Arc<Mutex<HashMap<String, Arc<Reach>>>>,
    pub(crate) stands_for: Arc<Vec<StandsFor>>,
}

/// Somebody who is stood in for, with what he holds by the roles that are for the one who stands in.
#[derive(Clone, Debug)]
pub struct StandsFor {
    pub account: Id<Account>,
    pub held: Held,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("grants", &self.grants)
            .field("only", &self.only)
            .field("stands_for", &self.stands_for)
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
    fn and_as(&mut self, other: &Self) {
        self.everything |= other.everything;
        for (kind, more) in &other.places {
            let ids = self.places.entry(kind.clone()).or_default();
            ids.extend(more);
            ids.sort_unstable();
            ids.dedup();
        }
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
    pub fn new(grants: Vec<Grant>, trees: Arc<Trees>) -> Self {
        Self {
            grants,
            trees,
            only: None,
            shared: BTreeMap::new(),
            reached: Arc::default(),
            stands_for: Arc::default(),
        }
    }
    /// He stands in for these: what each of them holds, he may do as that one.
    #[must_use]
    pub fn standing_for(self, others: Vec<StandsFor>) -> Self {
        Self {
            stands_for: Arc::new(others),
            ..self
        }
    }
    /// Those he stands in for now.
    pub fn stands_for(&self) -> &[StandsFor] {
        &self.stands_for
    }
    /// Without those he stands in for: for whoever does something for him in turn (an assistant, a key).
    #[must_use]
    pub fn by_himself(self) -> Self {
        Self {
            stands_for: Arc::default(),
            ..self
        }
    }
    /// By permission a mark of the records that were shared with him for it.
    #[must_use]
    pub fn with_shared(self, permissions: BTreeMap<String, String>) -> Self {
        Self {
            shared: permissions,
            ..self
        }
    }
    #[must_use]
    pub fn only(self, permissions: BTreeSet<String>) -> Self {
        Self {
            only: Some(Arc::new(permissions)),
            reached: Arc::default(),
            ..self.by_himself()
        }
    }

    pub(crate) fn giving(&self, permissions: &[Permission]) -> Vec<&Grant> {
        let gives = |grant: &&Grant| {
            permissions.iter().any(|one| {
                self.lets(one.name) && (grant.role.all || grant.role.permissions.contains(one.name))
            })
        };
        let mut all: Vec<_> = self.grants.iter().filter(gives).collect();
        all.sort_unstable_by_key(|grant| grant.id.uuid());
        all
    }
    pub(crate) fn by(&self, one: Option<&Grant>) -> Self {
        let shared = match one {
            Some(_) => BTreeMap::new(),
            None => self.shared.clone(),
        };
        Self {
            grants: one.into_iter().cloned().collect(),
            trees: self.trees.clone(),
            only: self.only.clone(),
            shared,
            reached: Arc::default(),
            stands_for: Arc::default(),
        }
    }

    /// What was given to him by name: all he holds but for a role that may do everything, his own and that of those he stands in for.
    /// For what falls to somebody because of the post he has: an administrator may do it too, and it is not his for that alone. It is
    /// never more than he holds, and what was shared with him and what his key is for stay as they are.
    /// `None` is not that he holds nothing: no role that may do everything is in it, so what he holds is what was given to him by
    /// name, and is to be asked as it is. Who has such a role and nothing beside it gets a `Held` with no grant in it.
    /// ```
    /// # fn falls_to_him(held: &roka_core::Held) -> bool {
    /// let given = held.as_given();
    /// given.as_ref().unwrap_or(held).has("orders.approve")
    /// # }
    /// ```
    #[must_use]
    pub fn as_given(&self) -> Option<Self> {
        let has_all = |held: &Self| held.grants.iter().any(|grant| grant.role.all);
        let others = self.stands_for.iter();
        if !has_all(self) && !others.clone().any(|one| has_all(&one.held)) {
            return None;
        }
        let given = |held: &Self| {
            let grants = held.grants.iter().filter(|grant| !grant.role.all);
            Self {
                grants: grants.cloned().collect(),
                reached: Arc::default(),
                ..held.clone()
            }
        };
        let others = others.map(|one| StandsFor {
            account: one.account,
            held: given(&one.held),
        });
        Some(given(self).standing_for(others.collect()))
    }

    pub(crate) fn trees(&self) -> &Trees {
        &self.trees
    }

    pub(crate) fn lets(&self, permission: &str) -> bool {
        self.only
            .as_ref()
            .is_none_or(|only| only.contains(permission))
    }

    pub(crate) fn shared(&self, permission: &str) -> bool {
        self.shared.contains_key(permission) && self.lets(permission)
    }

    pub(crate) fn how_many(&self, kind: &str, id: Uuid, below: bool) -> usize {
        match below {
            true => self.trees.within(kind, id).len(),
            false => 1,
        }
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

    pub(crate) fn weighed(&self, permission: &str) -> Reach {
        self.goes(self.scopes(permission, false))
    }
    pub(crate) fn scopes(&self, permission: &str, by_name: bool) -> impl Iterator<Item = &Scope> {
        let gives = move |grant: &&Grant| match grant.role.all {
            true => !by_name,
            false => grant.role.permissions.contains(permission),
        };
        let grants = self.lets(permission).then_some(&self.grants);
        let grants = grants.into_iter().flatten().filter(gives);
        grants.map(|grant| &grant.scope)
    }
    pub(crate) fn goes<'a>(&self, scopes: impl IntoIterator<Item = &'a Scope>) -> Reach {
        let mut reach = Reach::default();
        for scope in scopes {
            match scope {
                Scope::Everything => reach.everything = true,
                Scope::Own => reach.own = true,
                Scope::Place { kind, id, below } => {
                    let ids = reach.places.entry(kind.clone()).or_default();
                    if *below {
                        ids.extend(self.trees.within(kind, *id));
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

    /// How far each of these goes, with that of those he stands in for. Dozens of permissions reach the same thousands of places:
    /// those held by the same grants share what is found of them, so it is looked for once, and can be said once.
    pub fn reaches(&self, permissions: &[&str]) -> Vec<Arc<Reach>> {
        let mut found: HashMap<Vec<usize>, Arc<Reach>> = HashMap::new();
        let mut each = Vec::with_capacity(permissions.len());
        for permission in permissions {
            let others = self.stands_for.iter().flat_map(|one| &one.held.grants);
            let gives_it = |(at, grant): (usize, &Grant)| {
                let gives = grant.role.all || grant.role.permissions.contains(*permission);
                (gives && self.lets(permission)).then_some(at)
            };
            let by = self.grants.iter().chain(others).enumerate();
            let by = by.filter_map(gives_it).collect();
            let reach = found
                .entry(by)
                .or_insert_with(|| self.reach_with_others(permission));
            each.push(reach.clone());
        }
        each
    }

    pub(crate) fn reach_with_others(&self, permission: &str) -> Arc<Reach> {
        let own = self.reach(permission);
        if self.stands_for.is_empty() || own.everything {
            return own;
        }
        let mut all = Reach::clone(&own);
        for one in self.stands_for.iter() {
            all.and_as(&one.held.reach(permission));
        }
        Arc::new(all)
    }

    /// Whether he himself holds all that the other holds, as far, and all that the other may do as somebody else: so that what he
    /// does to the other's account gives him nothing.
    pub fn outranks(&self, other: &Self) -> bool {
        let others = |one: &StandsFor| self.outranks(&one.held);
        other.stands_for.iter().all(others)
            && other.grants.iter().all(|grant| {
                if grant.role.all {
                    return self.is_whole()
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
    /// Whether it is all he holds, and not only a part that he came with.
    pub fn is_whole(&self) -> bool {
        self.only.is_none()
    }

    /// Whether any of what he holds, or somebody he stands in for does, counts in this place, whatever it lets one do.
    pub fn counts_in(&self, at: PlaceAt) -> bool {
        let covers = |grant: &Grant| match &grant.scope {
            Scope::Everything => true,
            Scope::Own => false,
            Scope::Place { kind, id, below } => {
                kind == at.place.name
                    && if *below {
                        self.trees.within(kind, *id).contains(&at.id)
                    } else {
                        *id == at.id
                    }
            }
        };
        let mut others = self.stands_for.iter();
        self.grants.iter().any(covers) || others.any(|one| one.held.counts_in(at))
    }

    /// Whether he holds nothing at all: nothing but what is open to all can be done in his name.
    pub fn is_nothing(&self) -> bool {
        let gives = |grant: &Grant| grant.role.all || !grant.role.permissions.is_empty();
        self.shared.is_empty() && !self.grants.iter().any(gives)
    }

    pub(crate) fn of_all() -> Self {
        let role = RoleNow {
            all: true,
            ..RoleNow::default()
        };
        let grants = vec![Grant {
            id: Id::new(Uuid::nil()),
            role: Arc::new(role),
            scope: Scope::Everything,
            until: None,
            given_by: None,
        }];
        Self {
            grants,
            ..Self::default()
        }
    }

    /// Whether he holds it over anything at all.
    pub fn has(&self, permission: &str) -> bool {
        self.shared(permission) || self.has_by_grant(permission)
    }
    pub(crate) fn has_by_grant(&self, permission: &str) -> bool {
        let gives = |one: &Grant| one.role.all || one.role.permissions.contains(permission);
        self.lets(permission) && self.grants.iter().any(gives)
    }

    /// The same, or somebody he stands in for does.
    pub fn has_with_others(&self, permission: &str) -> bool {
        let others = |one: &StandsFor| one.held.has(permission);
        self.has(permission) || self.stands_for.iter().any(others)
    }

    /// Every permission held over something, for a page to draw its menu by, with those of whom he stands in for. `known` are those
    /// there are.
    pub fn permissions<'a>(&self, known: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let has = |name: &&str| self.has_with_others(name);
        known.into_iter().filter(has).collect()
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
