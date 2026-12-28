//! Places that are within others, a branch within a branch: which each is within is asked at every request of somebody who holds a
//! role there, and kept in memory.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

use uuid::Uuid;

use crate::{Memory, Place, PlaceAt, Reader, Result, memory::InMemory};

/// Where it is told that places were moved within others.
pub const PLACES_CHANGED: &str = "roka.places";

#[derive(Default)]
struct Parents {
    up: HashMap<Uuid, Uuid>,
    down: HashMap<Uuid, Vec<Uuid>>,
}

impl Parents {
    fn of(rows: Vec<tokio_postgres::Row>) -> Result<Self> {
        let mut parents = Self::default();
        for row in rows {
            let (id, up): (Uuid, Option<Uuid>) = (row.try_get(0)?, row.try_get(1)?);
            if let Some(up) = up {
                parents.up.insert(id, up);
                parents.down.entry(up).or_default().push(id);
            }
        }
        Ok(parents)
    }

    /// All within it, however deep, itself left out.
    fn below(&self, id: Uuid) -> Vec<Uuid> {
        let (mut all, mut next) = (Vec::new(), vec![id]);
        let mut seen = HashSet::from([id]);
        while let Some(at) = next.pop() {
            for &one in self.down.get(&at).map_or(&[][..], Vec::as_slice) {
                if seen.insert(one) {
                    all.push(one);
                    next.push(one);
                }
            }
        }
        all
    }

    /// Those it is within, the nearest first.
    fn above(&self, id: Uuid) -> Vec<Uuid> {
        let (mut all, mut at) = (Vec::new(), id);
        let mut seen = HashSet::from([id]);
        while let Some(&up) = self.up.get(&at) {
            if !seen.insert(up) {
                break;
            }
            all.push(up);
            at = up;
        }
        all
    }
}

/// Which place is within which, of every kind of which some are within others, as it stood at one moment.
#[derive(Default)]
pub struct Trees(BTreeMap<&'static str, Parents>);

impl Trees {
    /// This place and all within it.
    pub fn within(&self, kind: &str, id: Uuid) -> Vec<Uuid> {
        let mut all = vec![id];
        if let Some(parents) = self.0.get(kind) {
            all.extend(parents.below(id));
        }
        all
    }
    /// Those it is within, the nearest first.
    pub fn above(&self, at: PlaceAt) -> Vec<Uuid> {
        let parents = self.0.get(at.place.name);
        parents.map_or_else(Vec::new, |parents| parents.above(at.id))
    }
}

/// The kinds of places a system has. Places of a kind may be within others, however deep: a site within a site, a branch within a
/// branch. Which one each is directly within is read with SQL that gives the id and the one it is in (`SELECT id, parent_id FROM
/// sites`), and kept in memory: it is asked at every request of somebody who holds a role there. Whoever moves one says so
/// ([`crate::Tx::places_moved`]).
#[derive(Default)]
pub struct Places {
    /// Each with that SQL, where they are within each other.
    kinds: BTreeMap<&'static str, Option<&'static str>>,
    trees: InMemory<Trees>,
    /// One reads them again, the others wait.
    reading: tokio::sync::Mutex<()>,
}

pub fn places() -> Places {
    Places::default()
}

impl Places {
    pub fn add(&mut self, place: Place, parents: Option<&'static str>) -> Result<(), String> {
        match self.kinds.insert(place.name, parents) {
            Some(_) => Err(format!("the kind of place {} is there twice", place.name)),
            None => Ok(()),
        }
    }
    /// The names of the kinds there are.
    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.kinds.keys().copied()
    }
    pub fn knows(&self, name: &str) -> bool {
        self.kinds.contains_key(name)
    }
    /// The kind of this name.
    pub fn named(&self, name: &str) -> Option<Place> {
        let (name, _) = self.kinds.get_key_value(name)?;
        Some(Place { name })
    }
    /// Whether those of this kind are within each other.
    pub fn nests(&self, name: &str) -> bool {
        self.parents(name).is_some()
    }
    /// The SQL that says which each of a kind is directly within, where they are within each other.
    pub(crate) fn parents(&self, name: &str) -> Option<&'static str> {
        self.kinds.get(name).copied().flatten()
    }
    fn nested(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        let all = self.kinds.iter();
        all.filter_map(|(kind, parents)| Some((*kind, (*parents)?)))
    }

    /// As they are for who has seen this mark ([`crate::Memory::Places`]) in the database: out of memory where they were read under it.
    pub async fn as_marked(&self, mark: Uuid, pool: &roka_database::Pool) -> Result<Arc<Trees>> {
        if let Some(kept) = self.trees.get(mark) {
            return Ok(kept);
        }
        let _turn = self.reading.lock().await;
        if let Some(kept) = self.trees.get(mark) {
            return Ok(kept);
        }
        let db = pool.get().await?;
        let since = Instant::now();
        let mut read = Trees::default();
        for (kind, sql) in self.nested() {
            let rows = roka_database::rows(&db, sql, &[]).await?;
            read.0.insert(kind, Parents::of(rows)?);
        }
        let read = Arc::new(read);
        self.trees.keep(mark, since, read.clone());
        Ok(read)
    }

    /// As one transaction sees them: what it moved itself is where it put it, whether it has said so or not.
    pub async fn read_in(&self, db: &Reader) -> Result<Trees> {
        let mut read = Trees::default();
        for (kind, sql) in self.nested() {
            let rows = db.rows_of(sql, &[]).await?;
            read.0.insert(kind, Parents::of(rows)?);
        }
        Ok(read)
    }
}

impl Reader {
    /// Which place is within which, as this sees it.
    pub async fn trees(&self) -> Result<Arc<Trees>> {
        let places = &self.context().places;
        self.in_memory(Memory::Places, &places.trees, async |db: &Self| {
            places.read_in(db).await
        })
        .await
    }
}
