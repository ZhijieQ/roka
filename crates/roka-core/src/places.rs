//! Places that are within others, a branch within a branch: which each is within is asked at every request of somebody who holds a
//! role there, and kept in memory.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

use uuid::Uuid;

use crate::{Place, PlaceAt, Result, memory::InMemory};

/// Where it is told that places were moved within others.
pub const PLACES_CHANGED: &str = "roka.places";

/// Places of a kind that are within others, however deep: a site within a site, a branch within a branch. Which one each
/// is directly within is read with SQL that gives the id and the one it is in (`SELECT id, parent_id FROM sites`), and kept in
/// memory: it is asked at every request of somebody who holds a role there. Whoever moves one tells [`PLACES_CHANGED`].
pub struct Tree {
    sql: &'static str,
    have: InMemory<Parents>,
    /// One reads it again, the others wait.
    reading: tokio::sync::Mutex<()>,
}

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

impl Tree {
    pub fn new(sql: &'static str) -> Self {
        Self {
            sql,
            have: InMemory::default(),
            reading: tokio::sync::Mutex::new(()),
        }
    }

    async fn fresh(&self, pool: &roka_database::Pool) -> Result<()> {
        if self.have.get().is_some() {
            return Ok(());
        }
        let _turn = self.reading.lock().await;
        if self.have.get().is_some() {
            return Ok(());
        }
        let db = pool.get().await?;
        let from = Instant::now();
        let rows = roka_database::rows(&db, self.sql, &[]).await?;
        self.have.keep(Some(from), Parents::of(rows)?);
        Ok(())
    }

    fn now(&self) -> Arc<Parents> {
        self.have.last().unwrap_or_default()
    }
}

/// The kinds of places a system has.
#[derive(Clone, Default)]
pub struct Places(BTreeMap<&'static str, Option<Arc<Tree>>>);

pub fn places() -> Places {
    Places::default()
}

impl Places {
    pub fn add(&mut self, place: Place, tree: Option<Tree>) -> Result<(), String> {
        match self.0.insert(place.name, tree.map(Arc::new)) {
            Some(_) => Err(format!("the kind of place {} is there twice", place.name)),
            None => Ok(()),
        }
    }
    /// The names of the kinds there are.
    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.keys().copied()
    }
    pub fn knows(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
    /// The kind of this name.
    pub fn named(&self, name: &str) -> Option<Place> {
        let (name, _) = self.0.get_key_value(name)?;
        Some(Place { name })
    }
    /// Whether those of this kind are within each other.
    pub fn nests(&self, name: &str) -> bool {
        self.tree(name).is_some()
    }
    fn tree(&self, name: &str) -> Option<&Tree> {
        self.0.get(name).and_then(Option::as_deref)
    }
    /// The SQL that says which each of a kind is directly within, where they are within each other.
    pub(crate) fn parents(&self, name: &str) -> Option<&'static str> {
        Some(self.tree(name)?.sql)
    }
    /// This place and all within it.
    pub fn within(&self, name: &str, id: Uuid) -> Vec<Uuid> {
        let mut all = vec![id];
        if let Some(tree) = self.tree(name) {
            all.extend(tree.now().below(id));
        }
        all
    }
    /// Those it is within, the nearest first; read on the connection of who asks where they were moved, for he may hold the last.
    pub async fn above_in(&self, db: &crate::Reader, at: PlaceAt) -> Result<Vec<Uuid>> {
        let Some(tree) = self.tree(at.place.name) else {
            return Ok(Vec::new());
        };
        let parents = match tree.have.get() {
            Some(kept) => kept,
            None => {
                let rows = db.rows_of(tree.sql, &[]).await?;
                tree.have.keep_of(db, Parents::of(rows)?)
            }
        };
        Ok(parents.above(at.id))
    }
    /// Places were moved: read them anew before they are asked next.
    pub fn changed(&self) {
        for tree in self.0.values().flatten() {
            tree.have.changed();
        }
    }
    /// Reads what was moved, or never read; nothing while all is as it was.
    pub async fn fresh(&self, pool: &roka_database::Pool) -> Result<()> {
        for tree in self.0.values().flatten() {
            tree.fresh(pool).await?;
        }
        Ok(())
    }

    /// The same places as one transaction sees them: what it moved itself is where it put it. For a judgement made in it
    /// (who_may); the places kept in memory are not touched.
    pub async fn read_in(&self, db: &crate::Reader) -> Result<Self> {
        let mut all = BTreeMap::new();
        for (name, tree) in &self.0 {
            let read = match tree {
                None => None,
                Some(tree) => {
                    let parents = Parents::of(db.rows_of(tree.sql, &[]).await?)?;
                    let read = Tree::new(tree.sql);
                    read.have.keep(Some(Instant::now()), parents);
                    Some(Arc::new(read))
                }
            };
            all.insert(*name, read);
        }
        Ok(Self(all))
    }
}
