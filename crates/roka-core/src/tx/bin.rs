//! What is deleted goes whole into a bin, each record in a block of its own as what is old is pressed ([`crate::cold`]), with all that goes
//! with it; and comes back as it was. Its files stay where they are until it is cleared.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::Timestamp;
use roka_database::{Batch, Param};
use serde::Serialize;
use serde_json::Value as Json;
use tokio_postgres::Row;
use uuid::Uuid;

use super::{Locked, Touched, grants::Grants, missing};
use crate::{
    Account, Along, ByRight, Came, Cut, Id, Kind, Operation, Params, PartAsked, Permission, Reader,
    Reads, Refusal, Resource, Result, Rule, Schema, Topic, Tx, WarmLink, any,
    cold::{Block, Names, Pressed, Resealed, aside, lost},
    may,
};

/// To clear what is deleted, for good.
pub const MANAGE_BIN: Permission = Permission::new("bin.manage", "Look after what is deleted");
/// What is told whenever something comes into the bin or goes out of it.
pub const BIN_CHANGED: &str = "roka.bin";
/// The action by which a record comes back, as it is in the audit.
pub const TAKE_BACK: &str = "bin.take_back";

/// So many are read at once, and looked at for one part of the list.
const AT_ONCE: usize = 100;
const LOOKED_AT: usize = 2000;

/// Who may take one back: whoever may do that for which it was locked when it was deleted.
#[derive(Clone, Debug)]
pub(crate) struct Asks {
    operation: String,
    asked: Vec<Permission>,
}

/// One he sees, and by what right he may do each of what was asked.
pub(crate) struct Judged {
    id: Uuid,
    may: Vec<Option<ByRight>>,
}

impl Asks {
    fn rule<T: Resource>(&self) -> Rule<T> {
        let mut all = T::operations().into_iter();
        let named = all.find(|one| one.name == self.operation);
        named.filter(|_| !self.operation.is_empty()).map_or_else(
            || any(self.asked.iter().map(|one| may::<T>(*one))),
            |one: Operation<T>| one.who,
        )
    }
}

/// Which of these rows, that are in no table, he sees as if they were there, and what he may do with each.
pub(crate) async fn judged<T: Resource>(
    db: Reader,
    rows: Vec<(String, String)>,
    asks: Vec<Asks>,
) -> Result<Vec<Judged>> {
    let (table, caller) = (T::TABLE, db.caller());
    let rules: Vec<Rule<T>> = asks.iter().map(Asks::rule).collect();
    let mut params = Params::default();
    let each = rules.iter().map(|rule| {
        let turns = rule.turns(caller).enumerate().map(|(by, turn)| {
            let says = db.rule_in(turn, rule, &mut params);
            format!("WHEN ({says}) IS TRUE THEN {by}")
        });
        format!("CASE {} END", turns.collect::<Vec<_>>().join(" "))
    });
    let each = each.collect::<Vec<_>>().join(", ");
    let visible = db.rule(&T::visible(), &mut params);
    let sql =
        format!("SELECT {table}.id, ARRAY[{each}]::integer[] AS may FROM {table} WHERE {visible}");
    let with: Vec<_> = params.refs().collect();
    let found = db.rows_among(table, &rows, &sql, &with).await?;
    let read = |row: &Row| {
        let by: Vec<Option<i32>> = row.try_get("may")?;
        let right = |(rule, by): (&Rule<T>, Option<i32>)| {
            let turn = rule.turns(caller).nth(usize::try_from(by?).ok()?)?;
            let held = turn.map_or(&caller.held, |one| &one.held);
            let grants = held.giving(rule.permissions());
            Some(Grants::of(held, grants).by(turn.map(|one| one.account)))
        };
        Ok(Judged {
            id: row.try_get("id")?,
            may: rules.iter().zip(by).map(right).collect(),
        })
    };
    found.iter().map(read).collect()
}

const ENTRY: &str = "SELECT b.id, b.kind, b.record_id, b.at, b.account_id, b.operation, b.asked, b.own, b.records, b.shapes, b.size, b.sum, b.body,
    (SELECT jsonb_agg(to_jsonb(s) ORDER BY s.\"table\", s.edition) FROM roka_cold.shape s WHERE s.edition >= (b.shapes->>s.\"table\")::integer
      AND EXISTS (SELECT FROM roka_cold.shape n WHERE n.\"table\" = s.\"table\" AND n.edition > (b.shapes->>s.\"table\")::integer)) AS steps
  FROM roka.bin b WHERE";

/// One that was deleted, as its tables are now.
pub(crate) struct Entry {
    pub id: Uuid,
    kind: String,
    record: Uuid,
    at: Timestamp,
    by: Option<Id<Account>>,
    operation: String,
    asked: Vec<String>,
    own: bool,
    records: BTreeMap<String, Vec<Uuid>>,
    pub block: Block,
    /// The table of which it is not known what its rows would be by now.
    pub lost: Option<String>,
}

impl Entry {
    async fn read(db: &Reader, row: &Row) -> Result<Self> {
        let (body, sum): (Vec<u8>, Vec<u8>) = (row.try_get("body")?, row.try_get("sum")?);
        let size: i32 = row.try_get("size")?;
        let undone = aside(move || Block::undo(&body, &sum, usize::try_from(size)?));
        let mut block = undone.await?;
        let shapes: Json = row.try_get("shapes")?;
        let lost = lost(row, &shapes)?;
        if lost.is_none() {
            db.as_the_tables_are(row, &shapes, &mut block).await?;
        }
        Ok(Self {
            id: row.try_get("id")?,
            kind: row.try_get("kind")?,
            record: row.try_get("record_id")?,
            at: row.try_get("at")?,
            by: row.try_get("account_id")?,
            operation: row.try_get("operation")?,
            asked: row.try_get("asked")?,
            own: row.try_get("own")?,
            records: serde_json::from_value(row.try_get("records")?)?,
            block,
            lost,
        })
    }
    /// He deleted what was his own.
    fn is_his(&self, account: Option<Id<Account>>) -> bool {
        self.operation.is_empty() && self.own && self.by.is_some() && self.by == account
    }
    fn ids(&self) -> HashSet<Uuid> {
        self.records.values().flatten().copied().collect()
    }
}

/// The rows of blocks by their table, each table once.
fn by_table<'a>(blocks: impl Iterator<Item = &'a Block>) -> Vec<(String, String)> {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    for (table, rows) in blocks.flat_map(Block::all) {
        let its = all.entry(table).or_default();
        if !its.is_empty() {
            its.push(',');
        }
        its.push_str(&rows);
    }
    all.into_iter().collect()
}

/// One in the bin, as he is told of it.
#[derive(Debug, Serialize, Schema)]
pub struct Deleted {
    /// Its own place in the bin.
    pub id: Uuid,
    pub kind: String,
    pub record_id: Uuid,
    /// What it is called, where its kind says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub at: Timestamp,
    /// Who deleted it; none: the system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<Id<Account>>,
    pub may_take_back: bool,
    /// Its kind is another since, and it cannot come back.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub altered: bool,
}

/// What finds the statics of permissions by their names.
type Known<'a> = &'a (dyn Fn(&str) -> Option<Permission> + Send + Sync);

impl Reader {
    async fn entries(&self, which: &str, with: super::Asking<'_>) -> Result<Vec<Entry>> {
        let rows = self.rows_of(&format!("{ENTRY} {which}"), with).await?;
        let mut all = Vec::with_capacity(rows.len());
        for row in &rows {
            all.push(Entry::read(self, row).await?);
        }
        Ok(all)
    }

    /// How many are in the bin, whoever sees them.
    #[doc(hidden)]
    pub async fn count_deleted(&self) -> Result<i64> {
        self.watch(Topic::new(BIN_CHANGED));
        self.scalar_of("SELECT count(*) FROM roka.bin", &[]).await
    }

    /// What was deleted of what he may take back, and all of it for whoever looks after the bin, the last first.
    #[doc(hidden)]
    pub async fn deleted(
        &self,
        kind: Option<&str>,
        asked: &PartAsked,
        known: Known<'_>,
    ) -> Result<Cut<Deleted>> {
        self.watch(Topic::new(BIN_CHANGED));
        let list = format!("bin {}", kind.unwrap_or_default());
        let begins = self.begins_at(&list, asked)?;
        let mut came: Vec<Came<Deleted>> = Vec::new();
        for reads in begins.reads() {
            came.push(self.deleted_from(kind, reads, known).await?);
        }
        self.cut(&list, begins, came, |one| Ok(one.id))
    }

    async fn deleted_from(
        &self,
        kind: Option<&str>,
        Reads { newer, from, most }: Reads,
        known: Known<'_>,
    ) -> Result<Came<Deleted>> {
        let (mut found, mut looked, mut from, mut is_first) = (Vec::new(), 0, from, true);
        loop {
            let (on, down) = match (newer, is_first) {
                (true, true) => (">=", ""),
                (true, false) => (">", ""),
                (false, _) => ("<", " DESC"),
            };
            let which = format!(
                "b.id {on} $1 AND ($2::text IS NULL OR b.kind = $2) ORDER BY b.id{down} LIMIT {AT_ONCE}"
            );
            let entries = self.entries(&which, &[&from, &kind]).await?;
            (looked, is_first) = (looked + entries.len(), false);
            let is_last = entries.len() < AT_ONCE;
            from = entries.last().map_or(from, |one| one.id);
            found.extend(self.seen_of(&entries, known).await?);
            if is_last || found.len() >= most {
                found.truncate(most);
                return Ok((found, None));
            }
            if looked >= LOOKED_AT {
                return Ok((found, Some(from)));
            }
        }
    }

    /// Those he is told of among these, in their order; what one is called, only where he would see it.
    async fn seen_of(&self, entries: &[Entry], known: Known<'_>) -> Result<Vec<Deleted>> {
        let mut judged = self.judged(entries, known).await?;
        let mut by_kind: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for one in entries.iter().filter(|one| judged.contains_key(&one.id)) {
            by_kind.entry(&one.kind).or_default().push(one);
        }
        let mut labels: HashMap<(&str, Uuid), String> = HashMap::new();
        for (name, its) in by_kind {
            let Some(kind) = self.context().kinds.get(name).filter(|k| k.labelled) else {
                continue;
            };
            let mut params = Params::default();
            let ids = its.iter().map(|one| one.record).collect();
            let sql = (kind.called)(ids, &mut params);
            let with: Vec<_> = params.refs().collect();
            let rows = by_table(its.iter().map(|one| &one.block));
            for row in self.rows_among(kind.table, &rows, &sql, &with).await? {
                if let (id, Some(label)) = (row.try_get(0)?, row.try_get(1)?) {
                    labels.insert((name, id), label);
                }
            }
        }
        let looks_after = self.caller().reach(MANAGE_BIN).everything;
        let told = entries.iter().filter_map(|one| {
            let is_altered = one.lost.is_some() || !self.is_known(one);
            let may_take_back = judged.remove(&one.id).flatten().is_some();
            if !may_take_back && !looks_after && !(is_altered && self.is_trusted(one)) {
                return None;
            }
            Some(Deleted {
                id: one.id,
                kind: one.kind.clone(),
                record_id: one.record,
                label: labels.remove(&(one.kind.as_str(), one.record)),
                at: one.at,
                by: one.by,
                may_take_back,
                altered: is_altered,
            })
        });
        Ok(told.collect())
    }

    fn is_known(&self, one: &Entry) -> bool {
        self.context().kinds.get(&one.kind).is_some()
    }
    /// Who is told that it is there, where nothing says any more who would see it.
    fn is_trusted(&self, one: &Entry) -> bool {
        one.by.is_some() && one.by == self.caller().account
            || self.caller().reach(MANAGE_BIN).everything
    }

    /// Those of these he sees, by their own id, and by what right he may take each back.
    async fn judged(
        &self,
        entries: &[Entry],
        known: Known<'_>,
    ) -> Result<HashMap<Uuid, Option<ByRight>>> {
        let mut by_kind: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for one in entries.iter().filter(|one| one.lost.is_none()) {
            by_kind.entry(&one.kind).or_default().push(one);
        }
        let mut all = HashMap::new();
        for (name, its) in by_kind {
            let Some(kind) = self.context().kinds.get(name) else {
                continue;
            };
            let mut asks: Vec<(&str, &[String])> = Vec::new();
            for one in &its {
                let this = (one.operation.as_str(), one.asked.as_slice());
                if !asks.contains(&this) {
                    asks.push(this);
                }
            }
            let each = asks.iter().map(|(operation, asked)| Asks {
                operation: (*operation).to_owned(),
                asked: asked.iter().filter_map(|name| known(name)).collect(),
            });
            let rows = by_table(its.iter().map(|one| &one.block));
            let found = (kind.judged)(self.clone(), rows, each.collect()).await?;
            let mut found: HashMap<Uuid, _> =
                found.into_iter().map(|one| (one.id, one.may)).collect();
            for one in its {
                let Some(may) = found.remove(&one.record) else {
                    continue;
                };
                let this = (one.operation.as_str(), one.asked.as_slice());
                let nth = asks.iter().position(|asks| *asks == this);
                let right = nth.and_then(|nth| may.into_iter().nth(nth).flatten());
                let is_free = one.operation.is_empty() && one.asked.is_empty() && !one.own;
                let him = one.is_his(self.caller().account) || is_free && self.is_trusted(one);
                all.insert(one.id, right.or_else(|| him.then(ByRight::default)));
            }
        }
        Ok(all)
    }

    /// Those that have rows of a table and may name somebody in them, or are of the very id.
    pub(crate) async fn deleted_with(
        &self,
        table: &str,
        account: Uuid,
        lock: bool,
    ) -> Result<Vec<Entry>> {
        let sql = "SELECT id, names, jsonb_path_exists(records, '$.*[*] ? (@ == $id)', jsonb_build_object('id', $2::uuid)) AS itself FROM roka.bin WHERE shapes ? $1";
        let mut ids: Vec<Uuid> = Vec::new();
        for row in self.rows_of(sql, &[&table, &account]).await? {
            if row.try_get("itself")? || Names::may_have(row.try_get("names")?, account) {
                ids.push(row.try_get("id")?);
            }
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let lock = if lock { " FOR UPDATE" } else { "" };
        let which = format!("b.id = ANY ($1) ORDER BY b.id{lock}");
        self.entries(&which, &[&ids]).await
    }
    /// The rows of a statement over a table, `$1` being somebody's account, as they lie in the bin.
    pub(crate) async fn his_in_bin(
        &self,
        table: &str,
        account: Id<Account>,
        sql: &str,
    ) -> Result<Vec<Row>> {
        let mut found = Vec::new();
        for one in self.deleted_with(table, account.uuid(), false).await? {
            if one.lost.is_none() {
                let rows = by_table(std::iter::once(&one.block));
                let its = self.rows_among(table, &rows, sql, &[&account]).await?;
                found.extend(its);
            }
        }
        Ok(found)
    }
}

/// Rows that go with a record, still to be read: those of a table that name one of these.
struct Below {
    kind: Option<&'static str>,
    table: String,
    under: Option<i32>,
    via: String,
    among: Option<(&'static str, &'static str)>,
    of: Vec<Uuid>,
}

/// A record with all that goes with it.
#[derive(Default)]
struct Whole {
    links: Vec<WarmLink>,
    /// Those of them that are records.
    kinds: BTreeMap<i32, &'static str>,
    rows: Vec<(i32, String)>,
}

/// One as it is put into the bin.
struct Put {
    id: Uuid,
    records: Json,
    names: Vec<u8>,
    keys: Vec<String>,
    tables: Vec<String>,
    pressed: Pressed,
}

impl Tx {
    /// Whatever is deleted here from now on goes for good: somebody goes, and with him what is his.
    #[doc(hidden)]
    pub fn deletes_for_good(&self) {
        self.changes().for_good = true;
    }

    /// What went into the bin here, but for what went with it: its kind and its id.
    #[doc(hidden)]
    pub fn went_into_bin(&self) -> Vec<(&'static str, Uuid)> {
        self.changes().in_bin.clone()
    }

    /// Puts these, which are about to be deleted, into the bin with all that goes with them. In it already, it is the later that counts.
    pub(super) async fn put_in_bin<T: Resource>(&self, these: Vec<(Uuid, Locked)>) -> Result<()> {
        if these.is_empty() || T::NO_BIN.is_some() || self.changes().for_good {
            return Ok(());
        }
        let ids: Vec<Uuid> = these.iter().map(|(id, _)| *id).collect();
        let whole = self.whole_of(T::NAME, T::TABLE, &ids).await?;
        let (places, kinds) = (self.context().keys.places(), whole.kinds.clone());
        let made = aside(move || {
            let block = Block::of(&whole.links, &ids, whole.rows)?;
            let each = ids.iter().map(|id| {
                let one = block.only(&HashSet::from([*id]));
                let mut records: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
                for (nth, ids) in one.ids_by_link() {
                    if let Some(kind) = kinds.get(&nth) {
                        records.entry(kind).or_default().extend(ids);
                    }
                }
                let mut tables: Vec<_> = one.all().into_iter().map(|(table, _)| table).collect();
                tables.sort();
                tables.dedup();
                Ok(Put {
                    id: *id,
                    records: serde_json::to_value(&records)?,
                    names: one.names(),
                    keys: one.keys(&places),
                    tables,
                    pressed: one.press()?,
                })
            });
            each.collect::<anyhow::Result<Vec<_>>>()
        });
        let made = made.await?;
        let tables: HashSet<&str> = made
            .iter()
            .flat_map(|one| one.tables.iter().map(String::as_str))
            .collect();
        let tables: Vec<&str> = tables.into_iter().collect();
        // Behind the rows: while they are read nobody changes their tables.
        let shapes: BTreeMap<String, i32> = serde_json::from_value(
            self.scalar_of("SELECT roka.bin_shapes($1)", &[&tables])
                .await?,
        )?;
        self.changes()
            .in_bin
            .extend(made.iter().map(|one| (T::NAME, one.id)));
        let mut batch = Batch::default();
        for (one, (_, locked)) in made.into_iter().zip(these) {
            let its: BTreeMap<_, _> = shapes
                .iter()
                .filter(|(table, _)| one.tables.contains(table))
                .collect();
            let named = T::operations().into_iter();
            let named = named.filter(|_| !locked.name.is_empty());
            let named = named.into_iter().find(|its| its.name == locked.name);
            let asked: Vec<&str> = named.map_or(locked.asks, |its| {
                its.who.permissions().iter().map(|one| one.name).collect()
            });
            let size = i32::try_from(one.pressed.size).map_err(anyhow::Error::from)?;
            let with: Vec<Param> = vec![
                Box::new(T::NAME),
                Box::new(one.id),
                Box::new(self.now()),
                Box::new(self.caller().account),
                Box::new(locked.name),
                Box::new(asked),
                Box::new(locked.own),
                Box::new(one.records),
                Box::new(serde_json::to_value(its)?),
                Box::new(one.names),
                Box::new(one.keys),
                Box::new(size),
                Box::new(one.pressed.sum.to_vec()),
                Box::new(one.pressed.body),
            ];
            let sql = "INSERT INTO roka.bin (kind, record_id, at, account_id, operation, asked, own, records, shapes, names, keys, size, sum, body)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
                ON CONFLICT (kind, record_id) DO UPDATE SET id = excluded.id, at = excluded.at, account_id = excluded.account_id, operation = excluded.operation,
                  asked = excluded.asked, own = excluded.own, records = excluded.records, shapes = excluded.shapes, names = excluded.names, keys = excluded.keys,
                  size = excluded.size, sum = excluded.sum, body = excluded.body";
            batch.change("into the bin", Some(1), sql, with);
        }
        self.send_changes(batch).await?;
        self.changed(Topic::new(BIN_CHANGED));
        Ok(())
    }

    /// Reads these records with all that goes with them, and has nobody add to it.
    async fn whole_of(
        &self,
        kind: &'static str,
        table: &'static str,
        ids: &[Uuid],
    ) -> Result<Whole> {
        #[derive(crate::Record)]
        struct ByKey {
            holder: String,
            via: String,
            of: String,
        }
        let sql = "SELECT * FROM roka.goes_by_key()";
        let by_key: Vec<ByKey> = self.all_of(sql, &[]).await?;
        let kinds = self.context().kinds.clone();
        let mut next = vec![Below {
            kind: Some(kind),
            table: table.to_owned(),
            under: None,
            via: "id".to_owned(),
            among: None,
            of: ids.to_vec(),
        }];
        let (mut whole, mut seen) = (Whole::default(), HashSet::new());
        while !next.is_empty() {
            let mut batch = Batch::default();
            for one in &next {
                let mut with: Vec<Param> = vec![Box::new(one.of.clone())];
                let among = one.among.map(|(column, word)| {
                    with.push(Box::new(word));
                    format!(" AND t.{column} = $2")
                });
                let sql = format!(
                    "SELECT row_to_json(t)::text AS row, row_to_json(t)->>'id' AS id FROM {} AS t WHERE t.{} = ANY ($1){} ORDER BY 2 FOR UPDATE",
                    one.table,
                    one.via,
                    among.unwrap_or_default()
                );
                batch.read("what goes with it", sql, with);
            }
            let got = self.send_batch(batch).await?;
            let mut below = Vec::new();
            for (one, got) in next.into_iter().zip(got) {
                let nth = i32::try_from(whole.links.len()).map_err(anyhow::Error::from)?;
                let (before, mut its) = (whole.rows.len(), Vec::new());
                for row in got.rows() {
                    let (row, id): (String, Option<String>) =
                        (row.try_get("row")?, row.try_get("id")?);
                    let at = (one.table.clone(), id.clone().unwrap_or_else(|| row.clone()));
                    if seen.insert(at) {
                        its.extend(id.and_then(|id| Uuid::try_parse(&id).ok()));
                        whole.rows.push((nth, row));
                    }
                }
                if whole.rows.len() == before {
                    continue;
                }
                let mut add = |kind, table: &str, via: &str, among| {
                    let same =
                        |it: &Below| it.under == Some(nth) && it.table == table && it.via == via;
                    if !below.iter().any(same) {
                        below.push(Below {
                            kind,
                            table: table.to_owned(),
                            under: Some(nth),
                            via: via.to_owned(),
                            among,
                            of: its.clone(),
                        });
                    }
                };
                if let Some(kind) = one.kind.filter(|_| !its.is_empty()) {
                    whole.kinds.insert(nth, kind);
                    let mut binned = self.changes();
                    binned.binned.extend(its.iter().map(|id| (kind, *id)));
                    drop(binned);
                    for part in kinds.parts().filter(|part| part.of == kind) {
                        add(None, part.table, part.by, None);
                    }
                    for it in kinds.with(kind) {
                        add(Some(it.kind), it.table, it.by, it.among);
                    }
                    let its = kinds.along().iter().filter(|along| along.lets_go.is_none());
                    for along in its.chain(kinds.get(kind).filter(|k| k.steps).map(|_| &STEPS)) {
                        add(None, along.table, along.record, Some((along.kind, kind)));
                    }
                }
                if !its.is_empty() {
                    for by in by_key.iter().filter(|by| by.of == one.table) {
                        add(None, &by.holder, &by.via, None);
                    }
                }
                whole.links.push(WarmLink {
                    kind: kind.to_owned(),
                    nth,
                    table: one.table,
                    under: one.under,
                    via: one.under.map(|_| one.via),
                    among: None,
                    moment: None,
                    cold: false,
                    usual: None,
                    by: None,
                });
            }
            next = below;
        }
        Ok(whole)
    }

    /// What points to these by their kind and id goes with them; what is only let go stays with one that is in the bin.
    pub(super) fn go_along<T: Resource>(&self, ids: Vec<Uuid>) {
        if ids.is_empty() {
            return;
        }
        let mut changes = self.changes();
        for id in &ids {
            changes.steps.remove(&(T::TABLE, *id));
        }
        let for_good: Vec<Uuid> = ids
            .iter()
            .filter(|id| !changes.binned.contains(&(T::NAME, **id)))
            .copied()
            .collect();
        drop(changes);
        let kinds = self.context().kinds.clone();
        let steps = kinds.get(T::NAME).filter(|kind| kind.steps);
        self.with_commit(|last| {
            for along in kinds.along().iter().chain(steps.map(|_| &STEPS)) {
                let these = match along.lets_go {
                    Some(_) => &for_good,
                    None => &ids,
                };
                along.goes(T::NAME, these, last);
            }
        });
    }

    /// Puts one back as it was, with all that went with it.
    #[doc(hidden)]
    pub async fn take_back(&self, kind: &str, id: Uuid, known: Known<'_>) -> Result<()> {
        // Nobody who goes meets it on its way.
        self.has_the_turn(true).await?;
        let which = "(b.kind, b.record_id) = ($1, $2) FOR UPDATE";
        let one = self.entries(which, &[&kind, &id]).await?.pop();
        let one = one.ok_or_else(Refusal::not_found)?;
        let its = self.context().kinds.get(&one.kind);
        let altered = one.lost.as_ref().or(its.is_none().then_some(&one.kind));
        if let Some(what) = altered {
            return Err(match self.is_trusted(&one) {
                true => Refusal::conflict("bin_altered").with("table", what),
                false => Refusal::not_found().into(),
            });
        }
        let mut judged = self.judged(std::slice::from_ref(&one), known).await?;
        let right = judged.remove(&one.id).ok_or_else(Refusal::not_found)?;
        let Some(right) = right else {
            let permission = one.asked.iter().find_map(|name| known(name));
            return Err(permission
                .map_or_else(
                    || Refusal::not_allowed("not_yours", ""),
                    |one| missing(one, &self.reach(one)),
                )
                .into());
        };
        let records: Vec<(Kind, &Vec<Uuid>)> = one
            .records
            .iter()
            .filter_map(|(name, ids)| Some((self.context().kinds.get(name)?, ids)))
            .collect();
        self.stands_under(&one, &records).await?;
        self.put_back(&one).await?;
        self.execute_of("DELETE FROM roka.bin WHERE id = $1", &[&one.id])
            .await?;
        for (kind, ids) in &records {
            for id in *ids {
                self.changes().touched.push(Touched {
                    kind: kind.name,
                    id: *id,
                    changes: None,
                    personal: None,
                    op: Some("insert"),
                    unchecked: None,
                    by_right: Some(right.clone()),
                });
                self.changed(Topic::of(kind.name, *id));
            }
            self.changed(Topic::new(kind.name));
        }
        self.changed(Topic::new(BIN_CHANGED));
        self.wakes();
        Ok(())
    }

    /// What it goes with is there, and is none that is old; and what is looked at by it is looked at again.
    async fn stands_under(&self, one: &Entry, records: &[(Kind, &Vec<Uuid>)]) -> Result<()> {
        let own = one.ids();
        let named = |table: &str, ids: &[Uuid], column: &str| {
            let mut named = one
                .block
                .named_by(table, &ids.iter().copied().collect(), column);
            named.retain(|id| !own.contains(id));
            named.into_iter().collect::<Vec<Uuid>>()
        };
        let kinds = self.context().kinds.clone();
        for (kind, ids) in records {
            self.before_naming_of(kind.name, |column| named(kind.table, ids, column))
                .await?;
            for with in kinds.all_with().filter(|with| with.kind == kind.name) {
                let Some(of) = kinds.get(with.of) else {
                    continue;
                };
                let under = named(kind.table, ids, with.by);
                self.not_under_old(of.table, under.clone()).await?;
                let sql = format!(
                    "SELECT id FROM {} WHERE id = ANY ($1) ORDER BY id FOR KEY SHARE",
                    of.table
                );
                if !under.is_empty() && self.rows_of(&sql, &[&under]).await?.len() < under.len() {
                    return Err(Refusal::conflict("bin_points_to_gone").with("field", with.by));
                }
            }
        }
        Ok(())
    }

    /// What is in a column of its own, where that is hidden from nobody.
    fn value_in(&self, one: &Entry, column: &str) -> Option<String> {
        let kind = self.context().kinds.get(&one.kind)?;
        let mut kept = (kind.kept)().into_iter();
        kept.find(|it| it.column == column && !it.hidden)?;
        let rows = one.block.all();
        let (_, rows) = rows.iter().find(|(table, _)| table == kind.table)?;
        let rows: Vec<Json> = serde_json::from_str(&format!("[{rows}]")).ok()?;
        let id = Json::String(one.record.to_string());
        match rows.iter().find(|row| row["id"] == id)?.get(column)? {
            Json::String(value) => Some(value.clone()),
            value @ Json::Number(_) => Some(value.to_string()),
            Json::Null | Json::Bool(_) | Json::Array(_) | Json::Object(_) => None,
        }
    }

    async fn put_back(&self, one: &Entry) -> Result<()> {
        let rows = by_table(std::iter::once(&one.block));
        let tables: Vec<&str> = rows.iter().map(|(table, _)| table.as_str()).collect();
        let sql = "SELECT c.columns, c.come_from FROM unnest($1::text[]) WITH ORDINALITY AS t (name, nth), LATERAL roka.bin_columns(t.name) c ORDER BY t.nth";
        let columns = self.rows_of(sql, &[&tables]).await?;
        let (mut each, mut with) = (Vec::new(), Vec::new());
        for ((table, rows), its) in rows.iter().zip(&columns) {
            let (columns, from): (String, String) = (its.try_get(0)?, its.try_get(1)?);
            with.push(format!("[{rows}]"));
            let n = with.len();
            each.push(format!(
                "w{n} AS (INSERT INTO {table} ({columns}) OVERRIDING SYSTEM VALUE SELECT {from} FROM json_populate_recordset(NULL::{table}, ${n}::text::json) AS r)"
            ));
        }
        // In one statement: what they point to among themselves is looked at once all of them are there.
        let sql = format!("WITH {} SELECT 1", each.join(", "));
        let with: Vec<_> = with
            .iter()
            .map(|one| one as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        let put = self.rows_of(&sql, &with).await;
        self.changes().changed = true;
        put.map(drop).map_err(|error| {
            let field = error.unique_field().map(str::to_owned);
            let state = error.sql_state().map(|state| state.code().to_owned());
            let (code, said) = match state.as_deref() {
                Some("23505" | "23P01") => {
                    let its = error.table()
                        == self
                            .context()
                            .kinds
                            .get(&one.kind)
                            .map(|k| k.table.to_owned());
                    let value = field.as_deref().filter(|_| its);
                    let value = value.and_then(|field| self.value_in(one, field));
                    ("bin_taken", vec![("field", field), ("value", value)])
                }
                Some("23503") => ("bin_points_to_gone", vec![("field", field)]),
                Some("23502" | "23514" | "22P02" | "22003" | "22007" | "22001") => {
                    ("bin_altered", vec![("table", error.table())])
                }
                _ => return error,
            };
            let said = said
                .into_iter()
                .filter_map(|(name, value)| Some((name, value?)));
            let no = crate::Error::from(Refusal::conflict(code));
            said.fold(no, |no, (name, value)| no.with(name, value))
        })
    }

    /// Has one go for good, or all there are; how many went.
    #[doc(hidden)]
    pub async fn clear_deleted(&self, which: Option<(&str, Uuid)>) -> Result<i64> {
        let Some((kind, id)) = which else {
            return self.goes_for_good(None).await;
        };
        let at = "(b.kind, b.record_id) = ($1, $2) FOR UPDATE";
        let one = self.entries(at, &[&kind, &id]).await?.pop();
        let one = one.ok_or_else(Refusal::not_found)?;
        self.goes_for_good(Some(vec![one.id])).await
    }
    pub(crate) async fn goes_for_good(&self, ids: Option<Vec<Uuid>>) -> Result<i64> {
        let sql =
            "DELETE FROM roka.bin WHERE $1::uuid[] IS NULL OR id = ANY ($1) RETURNING records";
        let gone = self.rows_of(sql, &[&ids]).await?;
        self.changes().changed = true;
        let mut all: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        for row in &gone {
            let its: BTreeMap<String, Vec<Uuid>> = serde_json::from_value(row.try_get(0)?)?;
            for (kind, ids) in its {
                all.entry(kind).or_default().extend(ids);
            }
        }
        let kinds = self.context().kinds.clone();
        self.with_commit(|last| {
            for along in kinds.along().iter().filter(|along| along.lets_go.is_some()) {
                for (kind, ids) in &all {
                    along.goes(kind, ids, last);
                }
            }
        });
        self.changed(Topic::new(BIN_CHANGED));
        Ok(i64::try_from(gone.len()).unwrap_or(i64::MAX))
    }

    /// Writes one anew as it is now; without a record of its own it goes.
    pub(crate) async fn deleted_anew(&self, one: Entry) -> Result<()> {
        if one.block.heads("id").next().is_none() {
            return self.goes_for_good(Some(vec![one.id])).await.map(drop);
        }
        let places = self.context().keys.places();
        let block = one.block;
        let made = aside(move || {
            let mut tables: Vec<_> = block.all().into_iter().map(|(table, _)| table).collect();
            tables.sort();
            tables.dedup();
            Ok((block.names(), block.keys(&places), tables, block.press()?))
        });
        let (names, keys, tables, pressed) = made.await?;
        let size = i32::try_from(pressed.size).map_err(anyhow::Error::from)?;
        // One of which it is not known what its tables would be stays as it was written.
        let sql = "UPDATE roka.bin SET names = $2, keys = $3, size = $4, sum = $5, body = $6, shapes = CASE WHEN $7 THEN roka.bin_shapes($8) ELSE shapes END WHERE id = $1";
        let with: super::Asking<'_> = &[
            &one.id,
            &names,
            &keys,
            &size,
            &pressed.sum.as_slice(),
            &pressed.body,
            &one.lost.is_none(),
            &tables,
        ];
        self.execute_of(sql, with).await?;
        Ok(())
    }

    /// Seals anew by the first key what others sealed in the next of those in the bin, but for these: which it was, and what of it no key
    /// there is opens.
    pub(crate) async fn seal_deleted(&self, but: &[Uuid]) -> Result<Option<(Uuid, Resealed)>> {
        let which = "b.keys <> '{}' AND NOT b.keys <@ ARRAY[$1::text] AND b.id <> ALL ($2) ORDER BY b.id LIMIT 1 FOR UPDATE";
        let first = self.context().keys.first().to_owned();
        let Some(mut one) = self.entries(which, &[&first, &but]).await?.pop() else {
            return Ok(None);
        };
        let resealed = one.block.seal_anew(&self.context().keys)?;
        let id = one.id;
        self.deleted_anew(one).await?;
        Ok(Some((id, resealed)))
    }
}

/// The steps of a record that keeps who did them.
const STEPS: Along = Along {
    name: "steps",
    table: "roka.step",
    kind: "kind",
    record: "record_id",
    lets_go: None,
};

impl Along {
    fn goes(&self, kind: &str, ids: &[Uuid], last: &mut Batch) {
        if ids.is_empty() {
            return;
        }
        let sql = self.lets_go.map_or_else(
            || {
                format!(
                    "DELETE FROM {} WHERE {} = $1 AND {} = ANY ($2)",
                    self.table, self.kind, self.record
                )
            },
            str::to_owned,
        );
        let with: Vec<Param> = vec![Box::new(kind.to_owned()), Box::new(ids.to_vec())];
        last.change(self.name, None, sql, with);
    }
}
