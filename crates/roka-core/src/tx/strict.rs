//! What is most likely a mistake of who writes a system, and would go wrong in silence: told where it is made, while the system is made
//! ([`crate::Parts::strict`]). In production nobody is stopped by it. Two of them are looked for there too, for they cost what
//! somebody did or let everybody do it, and not every branch is gone through before: those are written down and counted.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::LazyLock,
};

use anyhow::anyhow;
use opentelemetry::{KeyValue, global, metrics::Counter};
use uuid::Uuid;

use super::{Changes, locked, order::Lock, write::sealed_in};
use crate::{Access, PlaceAt, Reader, Resource, Result, Topic, Tx};

static MISTAKES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.records.mistakes")
        .with_unit("{mistake}")
        .with_description("Mistakes of the program in what it does with records: what was locked and not saved, what was made where nobody asked whether the caller may; by which, kind of record and operation.")
        .build()
});

/// What the names of Roka's own changes begin with, up to the first `/`: nobody says them of his own.
const OF_ROKA: &[&str] = &["roka.", "cache.", "~"];
const ROKAS: &[&str] = &["batch", "notices", crate::RIGHTS_CHANGED];

/// The names of changes the modules have beside those of their records: `Module::topics`.
#[derive(Default)]
pub struct Topics(pub BTreeSet<&'static str>);

/// What is known of one who looks.
#[derive(Default)]
pub(super) struct Looks {
    /// The kinds a statement of one's own read, past what is watched by itself.
    read: BTreeSet<&'static str>,
    /// A statement of one's own was asked, over whatever tables.
    asked: bool,
    /// The first name that was watched and that nothing ever tells of.
    unknown: Option<String>,
    /// Over which places it was asked whether he may.
    may: Vec<PlaceAt>,
    everywhere: bool,
    /// What it locked, by kind.
    pub(super) locks: BTreeSet<Lock>,
}

/// What a transaction locked and has not done with yet: by table and id, the kind.
pub(super) type Open = BTreeMap<(&'static str, Uuid), &'static str>;

impl Reader {
    fn strict(&self) -> bool {
        self.context().strict
    }

    /// A statement of one's own is asked: which records an answer then hangs on is his to say.
    pub(super) fn reads_by_itself(&self, sql: &str) {
        if !self.strict() {
            return;
        }
        let mut looks = locked(&self.0.looks);
        looks.asked = true;
        looks.read.extend(self.context().kinds.kinds_in(sql));
    }

    /// The name, where nothing goes by it.
    pub(super) fn is_unknown(&self, topic: &Topic) -> Option<String> {
        let name = topic.as_str();
        let name = name.split_once('/').map_or(name, |(name, _)| name);
        let (kinds, places) = (&self.context().kinds, &self.context().places);
        let unknown = self.strict()
            && kinds.get(name).is_none()
            && !places.knows(name)
            && !ROKAS.contains(&name)
            && !OF_ROKA.iter().any(|of| name.starts_with(of))
            && !self
                .shared::<Topics>()
                .is_ok_and(|topics| topics.0.contains(name));
        unknown.then(|| format!("{}, which is the name of nothing: not of a kind of record (its Resource::NAME), nor of a kind of place, nor said with Module::topics", topic.as_str()))
    }
    pub(super) fn looks_for(&self, topic: &Topic) {
        if let Some(unknown) = self.is_unknown(topic) {
            locked(&self.0.looks).unknown.get_or_insert(unknown);
        }
    }

    /// What this answer hangs on, for who gets it again whenever that changes. While the system is made it is an error where that
    /// cannot be all: he would look at what was, and nothing would say so.
    #[doc(hidden)]
    pub fn hangs_on(&self) -> Result<BTreeSet<Topic>> {
        let watched = self.watched();
        let looks = locked(&self.0.looks);
        if let Some(unknown) = &looks.unknown {
            return Err(anyhow!("a live answer watches {unknown}").into());
        }
        let about = |kind: &str| {
            watched
                .iter()
                .any(|one| one.as_str().split('/').next() == Some(kind))
        };
        // A name of one's own may stand for whatever was read.
        let own = watched.iter().any(|one| {
            let kind = one.as_str().split('/').next().unwrap_or_default();
            self.context().kinds.get(kind).is_none()
        });
        let missing = looks.read.iter().find(|kind| !own && !about(kind));
        if let Some(kind) = missing {
            return Err(anyhow!("a live answer reads each {kind} by a statement of its own and does not watch them: it would stay as it is; say db.watch(\"{kind}\")").into());
        }
        if looks.asked && watched.is_empty() {
            return Err(anyhow!("a live answer reads by a statement of its own and watches nothing: it would stay as it is; say db.watch(…) of what tells that it has changed").into());
        }
        Ok(watched)
    }

    /// It was asked whether he may do something in this place, or everywhere.
    pub(super) fn may_in(&self, at: Option<PlaceAt>) {
        let mut looks = locked(&self.0.looks);
        match at {
            Some(at) => looks.may.push(at),
            None => looks.everywhere = true,
        }
    }
}

impl Tx {
    /// It is given back as it was locked: nothing of it is changed here, it was only kept from others. What was locked is saved, deleted
    /// or said to be so; anything else is told as a mistake while the system is made, for what was changed of it would be lost.
    /// One that did change is one too.
    pub fn unchanged<T: Resource>(&self, it: &T) -> Result<()> {
        self.unchanged_all(std::slice::from_ref(it))
    }
    /// The same of many.
    pub fn unchanged_all<T: Resource>(&self, all: &[T]) -> Result<()> {
        let mut changes = self.changes();
        for it in all {
            let id = it.id().unwrap_or_default();
            if !self.strict() {
                changes.open.remove(&(T::TABLE, id));
                continue;
            }
            // Made here (insert_or_lock gives those too), it is as it was made.
            if changes.created.contains(&(T::TABLE, id)) {
                continue;
            }
            let Some(before) = changes.before.get(&(T::TABLE, id)) else {
                return Err(anyhow!(
                    "{} {id} is said to be unchanged without having been locked",
                    T::NAME
                )
                .into());
            };
            if before.seen != serde_json::to_value(it)? || before.sealed != sealed_in(it) {
                return Err(anyhow!(
                    "{} {id} is said to be unchanged and is another: tx.save",
                    T::NAME
                )
                .into());
            }
            changes.open.remove(&(T::TABLE, id));
        }
        Ok(())
    }

    /// A record that Roka locked and hands on, of which nobody has to say that he left it as it is.
    #[doc(hidden)]
    pub fn handed_on<T: Resource>(&self, it: &T) {
        if let Some(id) = it.id() {
            self.changes().open.remove(&(T::TABLE, id));
        }
    }

    /// A record was locked: it is to be done with, and where he may do something to it he may in its places.
    pub(super) fn opened<T: Resource>(&self, it: &T, id: Uuid, asks: bool, changes: &mut Changes) {
        if !changes.created.contains(&(T::TABLE, id)) {
            changes.open.insert((T::TABLE, id), T::NAME);
        }
        if asks {
            for one in T::places() {
                if let Some(id) = it.uuid_in(one.name) {
                    self.may_in(Some(one.place.at(id)));
                }
            }
        }
    }

    /// A mistake that is there in production too: an error while the system is made, written down and counted where people use it.
    fn wrong(&self, what: &'static str, kind: &'static str, said: String) -> Result<()> {
        if self.strict() {
            return Err(anyhow!(said).into());
        }
        let action = self.action().to_owned();
        tracing::error!(kind, action, "{said}");
        MISTAKES.add(
            1,
            &[
                KeyValue::new("what", what),
                KeyValue::new("kind", kind),
                KeyValue::new("action", action),
            ],
        );
        Ok(())
    }

    /// Nothing that was locked is left as if nobody had thought of it; asked before it is committed.
    pub(crate) fn left_nothing_open(&self) -> Result<()> {
        if self.is_broken() || self.first().is_some() {
            return Ok(());
        }
        let open = std::mem::take(&mut self.changes().open);
        let Some(((_, id), kind)) = open.first_key_value() else {
            return Ok(());
        };
        let said = format!(
            "{kind} {id} is locked and neither saved nor deleted: what was changed of it is lost. tx.save(&mut it), which writes nothing where nothing is another; or tx.unchanged(&it) where it was only to be kept from others"
        );
        self.wrong("unsaved", kind, said)
    }

    /// What of these is made in a place nobody was asked about: everybody could make it there.
    pub(super) fn may_be_made<T: Resource>(&self, all: &[T]) -> Result<()> {
        let caller = self.caller();
        // What is a place itself was in none before: nobody can have been asked there.
        let places: Vec<_> = T::places()
            .into_iter()
            .filter(|one| one.name != "id")
            .collect();
        if places.is_empty() || caller.is_system() || crate::meet::is_telling() {
            return Ok(());
        }
        let changes = self.changes();
        if changes.goes_on {
            return Ok(());
        }
        drop(changes);
        let his: HashSet<Uuid> = caller
            .held
            .stands_for()
            .iter()
            .map(|one| one.account.uuid())
            .chain(caller.account.map(|a| a.uuid()))
            .collect();
        let looks = locked(&self.reader.0.looks);
        // Of a permission no place has the route has asked already.
        let by_route =
            matches!(self.reader.0.action.access, Access::Needs(one) if one.is_in_no_place());
        if looks.everywhere || by_route {
            return Ok(());
        }
        let owner = T::owner();
        for it in all {
            let is_his = owner
                .as_ref()
                .and_then(|owner| it.uuid_in(owner.name))
                .is_some_and(|of| his.contains(&of));
            // In any field of it: it may be of the place above the one that was asked about (made in a shop, and its company's).
            let ids: Vec<Uuid> = T::columns()
                .iter()
                .filter_map(|one| it.uuid_in(one))
                .collect();
            let within = |at: &PlaceAt| {
                let all = self.caller().held.trees().within(at.place.name, at.id);
                all.iter().any(|one| ids.contains(one))
            };
            if is_his || looks.may.iter().any(within) {
                continue;
            }
            let kind = T::NAME;
            let place = places.first().map_or("", |one| one.place.name);
            return self.wrong("unasked", kind, format!("a {kind} is made in a {place} without its having been asked whether the caller may make one there, so everybody can: tx.require(PERMISSION, …), or a lock of a record there by a rule that asks for one; or unchecked(\"why\").insert"));
        }
        Ok(())
    }

    /// The records this transaction has changed or taken away so far, of whatever kind, but those it made.
    #[doc(hidden)]
    pub fn changed_so_far(&self) -> Vec<(&'static str, Uuid)> {
        let changes = self.changes();
        let made: HashSet<Uuid> = changes.created.iter().map(|(_, id)| *id).collect();
        changes
            .touched
            .each()
            .filter(|(_, id)| !made.contains(id))
            .collect()
    }
}
