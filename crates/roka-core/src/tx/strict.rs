use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::LazyLock,
};

use anyhow::anyhow;
use opentelemetry::{KeyValue, global, metrics::Counter};
use uuid::Uuid;

use super::{Changes, locked, order::Lock, write::sealed_in};
use crate::{Access, PlaceAt, Reader, Resource, Result, Topic, Tx, zone::TOLD_HOW};

static MISTAKES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.records.mistakes")
        .with_unit("{mistake}")
        .with_description("Mistakes of the program in what it does with records: what was locked and not saved, what was made where nobody asked whether the caller may; by which, kind of record and operation.")
        .build()
});

const OF_ROKA: &[&str] = &["roka.", "cache.", "~"];
const ROKAS: &[&str] = &["batch", "notices", crate::RIGHTS_CHANGED];

/// The names of changes the modules have beside those of their records: `Module::topics`.
#[derive(Default)]
pub struct Topics(pub BTreeSet<&'static str>);

#[derive(Default)]
pub(super) struct Looks {
    read: BTreeSet<&'static str>,
    said: BTreeSet<String>,
    asked: bool,
    unknown: Option<String>,
    may: Vec<PlaceAt>,
    everywhere: bool,
    pub(super) locks: BTreeSet<Lock>,
}

pub(super) type Open = BTreeMap<(&'static str, Uuid), &'static str>;

impl Reader {
    fn strict(&self) -> bool {
        self.context().strict
    }

    pub(super) fn reads_by_itself(&self, sql: &str) {
        if !self.strict() && self.0.action.live.is_none() {
            return;
        }
        let mut looks = locked(&self.0.looks);
        looks.asked = true;
        looks.read.extend(self.context().kinds.kinds_in(sql));
    }

    pub(super) fn follows(&self) -> Vec<Topic> {
        let looks = locked(&self.0.looks);
        let (kinds, places) = (&self.context().kinds, &self.context().places);
        let own = |name: &String| kinds.get(name).is_none() && !places.knows(name);
        if looks.said.iter().any(own) {
            return Vec::new();
        }
        let more = looks
            .read
            .iter()
            .filter(|kind| !looks.said.contains(**kind));
        more.map(|kind| Topic::from(*kind)).collect()
    }
    pub(super) fn swap_read(&self, read: &mut BTreeSet<&'static str>, said: &mut BTreeSet<String>) {
        let mut looks = locked(&self.0.looks);
        std::mem::swap(&mut looks.read, read);
        std::mem::swap(&mut looks.said, said);
    }
    pub(super) fn is_said(&self, topic: &Topic) {
        let name = topic.as_str().split('/').next().unwrap_or_default();
        locked(&self.0.looks).said.insert(name.to_owned());
    }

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
        let tells = |topic: &Topic| !topic.as_str().starts_with(TOLD_HOW);
        if self.strict() && looks.asked && !watched.iter().any(tells) {
            return Err(anyhow!("a live answer reads by a statement of its own and watches nothing: it would stay as it is; say db.watch(…) of what tells that it has changed").into());
        }
        Ok(watched)
    }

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

    pub(super) fn may_be_made<T: Resource>(&self, all: &[T]) -> Result<()> {
        let caller = self.caller();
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
