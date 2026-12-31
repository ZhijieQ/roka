use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use serde_json::{Map, Value as Json};
use uuid::Uuid;

use crate::{Kinds, Memory, Place, PlaceAt, Reader, Result, memory::InMemory, tx::PARTS};

/// Where it is told that places were moved within others.
pub const PLACES_CHANGED: &str = "roka.places";

const ELSEWHERE: &str = "SELECT name FROM (
        SELECT format('%s.%s', n.nspname, c.relname) AS name, n.nspname, pg_table_is_visible(c.oid) AND c.relname = ANY ($2) AS bare
        FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
        UNION SELECT format('%s.%s', n.nspname, p.proname), n.nspname, false FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace) there
    WHERE nspname <> 'pg_catalog' AND (bare OR name = ANY ($1)) ORDER BY 1";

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
/// firm.site`), and kept in memory: it is asked at every request of somebody who holds a role there. A record that is made, saved or
/// deleted tells by itself that one moved, and so do its parts; so that SQL reads their tables and nothing else. Whoever moves one with
/// SQL of his own says so ([`crate::Tx::places_moved`]).
#[derive(Default)]
pub struct Places {
    kinds: BTreeMap<&'static str, Option<Nested>>,
    trees: InMemory<Trees>,
}

struct Nested {
    sql: &'static str,
    tables: BTreeSet<String>,
    names: BTreeSet<String>,
    all_columns: bool,
}

impl Nested {
    fn by(sql: &'static str) -> Self {
        Self {
            sql,
            tables: crate::tx::tables(sql).collect(),
            names: crate::tx::names(sql).collect(),
            all_columns: sql.contains('*'),
        }
    }

    fn moves_with(&self, kinds: &Kinds, table: &str, fields: Option<&Map<String, Json>>) -> bool {
        let reads = |table: &str| self.tables.contains(table);
        let Some(fields) = fields else {
            return reads(table) || kinds.parts_of(table).any(reads);
        };
        fields.keys().any(|field| match field.strip_prefix(PARTS) {
            Some(part) => reads(part),
            None => reads(table) && (self.all_columns || self.names.contains(field)),
        })
    }
}

pub fn places() -> Places {
    Places::default()
}

impl Places {
    pub fn add(&mut self, place: Place, parents: Option<&'static str>) -> Result<(), String> {
        match self.kinds.insert(place.name, parents.map(Nested::by)) {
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
    pub(crate) fn parents(&self, name: &str) -> Option<&'static str> {
        Some(self.kinds.get(name)?.as_ref()?.sql)
    }
    fn nested(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        let all = self.kinds.iter();
        all.filter_map(|(kind, nested)| Some((*kind, nested.as_ref()?.sql)))
    }
    pub(crate) fn move_with(
        &self,
        kinds: &Kinds,
        table: &str,
        fields: Option<&Map<String, Json>>,
    ) -> bool {
        let mut nested = self.kinds.values().flatten();
        nested.any(|nested| nested.moves_with(kinds, table, fields))
    }

    /// Kinds of places of which nobody would hear that one moved: read from what is no table of a record or of its parts, or from
    /// nothing that is known.
    pub async fn unheard(
        &self,
        db: &impl tokio_postgres::GenericClient,
        kinds: &Kinds,
    ) -> Result<Vec<String>, tokio_postgres::Error> {
        let mut wrong = Vec::new();
        for (place, nested) in &self.kinds {
            let Some(nested) = nested else { continue };
            let (known, others): (Vec<_>, Vec<_>) = nested
                .tables
                .iter()
                .partition(|table| kinds.has_table(table));
            let names: Vec<_> = nested.names.iter().collect();
            let mut why = Vec::new();
            for row in db.query(ELSEWHERE, &[&others, &names]).await? {
                let name: String = row.try_get(0)?;
                why.push(format!("reads {name}, which is no table of a record (Module::resource, Module::part) named with its schema"));
            }
            if known.is_empty() && why.is_empty() {
                why.push("names no table of a record with its schema (firm.site)".to_owned());
            }
            wrong.extend(why.into_iter().map(|why| {
                format!("nobody would hear that a {place} moved: what says which is within which {why}: {}", nested.sql)
            }));
        }
        Ok(wrong)
    }

    /// As they are for who has seen this mark ([`crate::Memory::Places`]) in the database: out of memory where they were read under it.
    pub async fn as_marked(&self, mark: Uuid, pool: &roka_database::Pool) -> Result<Arc<Trees>> {
        let read = async || {
            let db = pool.get().await?;
            let mut read = Trees::default();
            for (kind, sql) in self.nested() {
                let rows = roka_database::rows(&db, sql, &[]).await?;
                read.0.insert(kind, Parents::of(rows)?);
            }
            Ok(read)
        };
        self.trees.as_marked(mark, read).await
    }

    /// As one transaction sees them: what it moved itself is where it put it, whether it has said so or not.
    pub async fn read_in(&self, db: &Reader) -> Result<Trees> {
        let mut read = Trees::default();
        for (kind, sql) in self.nested() {
            let rows = db.rows_as_they_are(sql, &[]).await?;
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn one_may_move_with_what_says_where_it_is_and_with_nothing_else() {
        let mut places = places();
        let (site, shop) = (Place::new("site"), Place::new("shop"));
        let sql = "SELECT id, \"within_id\" FROM Firm.sites WHERE closed_at IS NULL";
        places.add(site, Some(sql)).unwrap();
        places.add(shop, None).unwrap();
        let saved = |table: &str, fields: Json| {
            places.move_with(&Kinds::default(), table, fields.as_object())
        };
        assert!(saved("firm.sites", json!({"name": 1, "within_id": 1})));
        assert!(saved("firm.sites", json!({"closed_at": 1})));
        assert!(!saved("firm.sites", json!({"name": 1, "within": 1})));
        assert!(!saved("firm.shops", json!({"within_id": 1})));
        assert!(places.move_with(&Kinds::default(), "firm.sites", None));
        assert!(!places.move_with(&Kinds::default(), "firm.shops", None));
    }

    #[test]
    fn a_column_is_known_in_capitals_and_where_all_are_read() {
        for sql in [
            "SELECT ID, Within_ID FROM firm.sites",
            "SELECT * FROM firm.sites",
        ] {
            let mut places = places();
            places.add(Place::new("site"), Some(sql)).unwrap();
            let moved = json!({"within_id": 1});
            assert!(
                places.move_with(&Kinds::default(), "firm.sites", moved.as_object()),
                "{sql}"
            );
        }
    }
}
