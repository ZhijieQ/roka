//! What lies in blocks, as whoever looks finds it: its rows are given with the question, and stand among those of their table. So all
//! that is asked is asked once, by one rule, and nothing is written for it.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    ops::Deref,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use jiff::Timestamp;
use roka_database::{Batch, Got, Param};
use tokio_postgres::{Row, types::ToSql};
use uuid::Uuid;

use super::{
    aside, away_or_damaged,
    block::{Block, Names},
};
use crate::{Params, Reader, Record, Resource, Result, Rule, memory::InMemory};

/// What was undone is kept for a moment, for who goes on with the same.
const KEPT_FOR: Duration = Duration::from_mins(1);
const MOST_KEPT: usize = 32 << 20;
/// So many blocks are looked through in one request.
const AT_ONCE: usize = 100;
/// So many are asked for at once where only some may have who is sought: of a thousand, some ten seem to and do not.
const FILTERS_AT_ONCE: usize = 1000;
/// So many are asked for at once where they lie in packs.
const FROM_OUTSIDE: usize = 8;

/// The blocks that were undone last, and what stays in the tables of what is pressed.
#[derive(Default)]
pub struct Blocks {
    kept: Mutex<Vec<Kept>>,
    stay: InMemory<BTreeMap<String, Vec<String>>>,
}

struct Kept {
    id: i64,
    as_of: i64,
    block: Arc<Block>,
    at: Instant,
}

impl Blocks {
    fn known(&self) -> (Vec<i64>, Vec<i64>) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|one| one.at.elapsed() < KEPT_FOR);
        kept.iter().map(|one| (one.id, one.as_of)).unzip()
    }
    fn get(&self, id: i64, as_of: i64) -> Option<Arc<Block>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let one = kept.iter().find(|one| (one.id, one.as_of) == (id, as_of));
        one.map(|one| one.block.clone())
    }
    fn keep(&self, id: i64, as_of: i64, block: Arc<Block>) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|one| one.id != id);
        kept.push(Kept {
            id,
            as_of,
            block,
            at: Instant::now(),
        });
        let mut size: usize = kept.iter().map(|one| one.block.size).sum();
        let mut go = 0;
        while size > MOST_KEPT && go < kept.len() {
            size -= kept.get(go).map_or(0, |one| one.block.size);
            go += 1;
        }
        kept.drain(..go);
    }
}

/// What is known of a block beside its bytes.
pub(super) struct Body {
    pub bytes: Vec<u8>,
    pub sum: Vec<u8>,
    pub size: usize,
    pub shapes: serde_json::Value,
}

impl Body {
    /// As it lies in the database.
    pub fn of(row: &Row, bytes: Vec<u8>) -> Result<Self> {
        let size: i32 = row.try_get("size")?;
        Ok(Self {
            bytes,
            sum: row.try_get("sum")?,
            size: usize::try_from(size).map_err(anyhow::Error::from)?,
            shapes: row.try_get("shapes")?,
        })
    }
}

/// A block with what in it does not count any more.
pub(crate) struct Loaded {
    block: Arc<Block>,
    pub void: HashSet<Uuid>,
}
impl Deref for Loaded {
    type Target = Block;
    fn deref(&self) -> &Block {
        &self.block
    }
}
impl Loaded {
    pub(super) fn counts(&self) -> HashSet<Uuid> {
        self.ids().filter(|id| !self.void.contains(id)).collect()
    }
}

/// Rows of a table as JSON behind each other.
type Rows = (String, String);

/// What was undone for one who looks.
#[derive(Default)]
pub(crate) struct Undone {
    /// Of what it is known whether it lies in a block.
    looked: HashSet<(String, Uuid)>,
    rows: BTreeMap<String, String>,
}

/// Rows that stand for a table in a statement: beside its own, or alone.
struct Stands<'a> {
    table: &'a str,
    rows: &'a str,
    alone: bool,
}

/// The dates of a column that were asked for, from one to another.
pub(crate) struct Span {
    pub column: &'static str,
    /// What it is to the database.
    pub kind: &'static str,
    pub ends: Vec<(Option<String>, Option<String>)>,
}

impl Span {
    /// That a block may have any of it.
    pub(crate) fn sql(&self, params: &mut Params) -> String {
        let (column, kind) = (self.column, self.kind);
        let mut any = vec![format!("NOT b.dates ? '{column}'")];
        for (from, to) in &self.ends {
            let mut end = |said: &Option<String>, how: &str| {
                let said = params.add(said.clone()?);
                Some(format!("(b.dates->'{column}'->>{how} {said}::text::{kind}"))
            };
            let both = [
                end(to, &format!("0)::{kind} <=")),
                end(from, &format!("1)::{kind} >=")),
            ];
            let both: Vec<_> = both.into_iter().flatten().collect();
            any.push(format!("({})", both.join(" AND ")));
        }
        format!("({})", any.join(" OR "))
    }
}

/// How far a list has come among the blocks, each by its date.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Reached {
    /// The last of them that is through.
    pub through: Option<(Timestamp, i64)>,
    /// The one in which it stopped.
    pub within: Option<(Timestamp, i64)>,
}

#[derive(crate::Record)]
pub(crate) struct Touched {
    pub id: i64,
    pub until: Timestamp,
}
impl From<(Timestamp, i64)> for Touched {
    fn from((until, id): (Timestamp, i64)) -> Self {
        Self { id, until }
    }
}

/// What a statement over a kind is about.
pub(crate) enum Look {
    /// All that is no block.
    Beside,
    /// What lies in a block, and nothing else.
    Whole,
    /// These records, for what is theirs lies in a block.
    Among(Vec<Uuid>),
}

/// Where a row stands among others: by the transaction, where that counts, and its id.
pub type Place = (u64, Uuid);

/// Which way rows are read that are no record's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// By their ids.
    NewestFirst,
    OldestFirst,
    /// By the transactions that wrote them, and their ids.
    AsWritten,
}
impl<'a> Sought<'a> {
    /// The newest first, from the newest on; it stops after some blocks.
    pub fn newest(kind: &'a str, most: usize) -> Self {
        Self {
            kind,
            way: Way::NewestFirst,
            after: None,
            until: None,
            names: None,
            of: None,
            most,
            stops: true,
        }
    }
    /// Behind this one, by its id.
    #[must_use]
    pub fn after(mut self, id: Option<Uuid>) -> Self {
        self.after = id.map(|id| (0, id));
        self
    }
}
impl Way {
    fn comes_before(self, one: Place, other: Place) -> bool {
        match self {
            Self::NewestFirst => one > other,
            Self::OldestFirst | Self::AsWritten => one < other,
        }
    }
    /// What this one comes right after.
    fn just_before(self, (xid, id): Place) -> Place {
        match self {
            Self::NewestFirst => (xid, Uuid::from_u128(id.as_u128().saturating_add(1))),
            Self::OldestFirst => (xid, Uuid::from_u128(id.as_u128().saturating_sub(1))),
            Self::AsWritten if id.is_nil() => (xid.saturating_sub(1), Uuid::max()),
            Self::AsWritten => (xid, Uuid::from_u128(id.as_u128() - 1)),
        }
    }
}

/// What of rows that are no record's is looked for.
#[derive(Clone, Copy, Debug)]
pub struct Sought<'a> {
    pub kind: &'a str,
    pub way: Way,
    /// Behind this one; none: from the first.
    pub after: Option<Place>,
    /// No further than this one.
    pub until: Option<Place>,
    /// Only what has this id in it.
    pub names: Option<Uuid>,
    /// Only what is looked for by this one ([`crate::GoesCold::rows`]).
    pub of: Option<Uuid>,
    pub most: usize,
    /// It stops after some blocks, and says where; else it goes on until it has found so many.
    pub stops: bool,
}

#[derive(Clone, Copy)]
struct Ahead {
    id: i64,
    edge: Place,
}

/// The blocks in which something is sought, in the order in which the first of what is in each may come: read a part at a time, for there
/// may be very many.
struct Queue<'a> {
    sought: &'a Sought<'a>,
    far: Option<Place>,
    known: VecDeque<Ahead>,
    /// The last that was read; none: nothing was yet.
    last: Option<Ahead>,
    is_all: bool,
}

/// `as_of` goes up with the block and with each of its tables: what was undone before is not taken for what it is now.
const LOAD: &str = "SELECT b.id, a.as_of, b.names, b.shapes,
    (SELECT jsonb_agg(to_jsonb(s) ORDER BY s.\"table\", s.edition) FROM roka_cold.shape s WHERE s.edition >= (b.shapes->>s.\"table\")::integer
      AND EXISTS (SELECT FROM roka_cold.shape n WHERE n.\"table\" = s.\"table\" AND n.edition > (b.shapes->>s.\"table\")::integer)) AS steps,
    (SELECT jsonb_agg(to_jsonb(f) ORDER BY f.id) FROM roka_cold.forget f WHERE f.kind = b.kind AND f.done < b.id) AS forgets,
    b.sum, b.size, b.pack, b.start, b.length, b.packed, b.body IS NULL AS elsewhere, b.rebased, ARRAY(SELECT v.id FROM roka_cold.void v WHERE v.block = b.id) AS void, CASE WHEN k.id IS NULL THEN b.body END AS body
  FROM unnest($1::bigint[]) WITH ORDINALITY AS w (id, nth) JOIN roka_cold.block b ON b.id = w.id
  CROSS JOIN LATERAL (SELECT (b.edition + coalesce(sum(m.edition), 0))::bigint AS as_of FROM (SELECT max(s.edition) AS edition FROM roka_cold.shape s WHERE b.shapes ? s.\"table\" GROUP BY s.\"table\") m) a
  LEFT JOIN unnest($2::bigint[], $3::bigint[]) AS k (id, as_of) ON (k.id, k.as_of) = (b.id, a.as_of) ORDER BY w.nth";
const WHERE: &str = "SELECT id, block FROM roka.cold_where($1, $2)";

/// The statement with these rows standing for their tables, and what is given with it behind the parameters it has; none where it is
/// about none of them, or locks or changes what is there.
fn stand_in(sql: &str, given: usize, all: &[Stands<'_>]) -> Option<(String, Vec<String>)> {
    const LOCKS: [&str; 4] = [
        "FOR UPDATE",
        "FOR NO KEY UPDATE",
        "FOR SHARE",
        "FOR KEY SHARE",
    ];
    let mut said = sql.to_owned();
    let (mut with, mut rows) = (Vec::new(), Vec::new());
    for one in all {
        let Some(instead) = renamed(&said, one.table) else {
            continue;
        };
        rows.push(one.rows);
        let table = one.table;
        let its = format!(
            "SELECT r.*, 0::oid AS tableoid FROM json_populate_recordset(NULL::{table}, ${}::text::json) AS r",
            given + rows.len()
        );
        with.push(match one.alone {
            true => format!("\"{table}\" AS NOT MATERIALIZED ({its})"),
            false => format!(
                "\"{table}\" AS NOT MATERIALIZED (SELECT t.*, t.tableoid FROM {table} AS t UNION ALL {its})"
            ),
        });
        said = instead;
    }
    if with.is_empty() || LOCKS.iter().any(|lock| sql.contains(lock)) {
        return None;
    }
    let with = with.join(", ");
    let begins = said.trim_start();
    let word = |text: &str, is: &str| {
        let (first, rest) = text.split_once(char::is_whitespace)?;
        first
            .eq_ignore_ascii_case(is)
            .then(|| rest.trim_start().to_owned())
    };
    let sql = match word(begins, "WITH") {
        Some(rest) => match word(&rest, "RECURSIVE") {
            Some(rest) => format!("WITH RECURSIVE {with}, {rest}"),
            None => format!("WITH {with}, {rest}"),
        },
        None => format!("WITH {with} {begins}"),
    };
    let rows = rows.into_iter().map(|rows| format!("[{rows}]"));
    Some((sql, rows.collect()))
}

/// Whether a statement reads this table.
pub(crate) fn speaks_of(sql: &str, table: &str) -> bool {
    renamed(sql, table).is_some()
}

/// The statement with a table by its name in quotes, as the rows that stand for it are called; none where it does not read it, or only
/// what of it is not old, or writes to it.
fn renamed(sql: &str, table: &str) -> Option<String> {
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let bytes = sql.as_bytes();
    let (mut out, mut from, mut at) = (String::new(), 0, 0);
    let (mut last, mut before) = ("", "");
    while let Some(byte) = bytes.get(at) {
        if matches!(byte, b'\'' | b'"') {
            let end = sql.get(at + 1..)?.find(char::from(*byte))?;
            at += end + 2;
            last = "";
        } else if is_word(*byte) || !byte.is_ascii() {
            let rest = bytes.get(at..)?;
            let long = rest
                .iter()
                .take_while(|b| is_word(**b) || **b == b'.' || !b.is_ascii())
                .count();
            let word = sql.get(at..at + long)?;
            let behind = word.strip_prefix(table);
            if let Some(behind) = behind.filter(|rest| rest.is_empty() || rest.starts_with('.')) {
                let is = |word: &str, no: &str| word.eq_ignore_ascii_case(no);
                let goes = is(before, "DELETE") && is(last, "FROM");
                if goes || ["ONLY", "INTO", "UPDATE"].iter().any(|no| is(last, no)) {
                    return None;
                }
                out.push_str(sql.get(from..at)?);
                out.push_str(&format!("\"{table}\"{behind}"));
                from = at + long;
            }
            (before, last) = (last, word);
            at += long;
        } else {
            at += 1;
        }
    }
    if from == 0 {
        return None;
    }
    out.push_str(sql.get(from..)?);
    Some(out)
}

impl Undone {
    fn stands(&self) -> Vec<Stands<'_>> {
        let each = self.rows.iter().map(|(table, rows)| Stands {
            table,
            rows,
            alone: false,
        });
        each.collect()
    }
    /// The statement as it is asked where something was undone.
    pub fn asked(&self, sql: &str, given: usize) -> Option<(String, Vec<String>)> {
        if self.rows.is_empty() {
            return None;
        }
        stand_in(sql, given, &self.stands())
    }
    /// The same of each that only reads.
    pub fn all_asked(&self, batch: &mut Batch) {
        if self.rows.is_empty() {
            return;
        }
        let stands = self.stands();
        batch.reads_instead(|sql, given| {
            let (sql, rows) = stand_in(sql, given, &stands)?;
            let rows = rows.into_iter().map(|rows| Box::new(rows) as Param);
            Some((sql, rows.collect()))
        });
    }
    fn take_in(&mut self, all: Vec<Rows>) {
        for (table, rows) in all {
            let its = self.rows.entry(table).or_default();
            if !its.is_empty() {
                its.push(',');
            }
            its.push_str(&rows);
        }
    }
    /// A row of a record that was undone, as JSON; none where it was not.
    fn row(&self, table: &str, id: Uuid) -> Option<serde_json::Map<String, serde_json::Value>> {
        let rows = format!("[{}]", self.rows.get(table)?);
        let rows: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(&rows).ok()?;
        let id = id.to_string();
        rows.into_iter()
            .find(|row| row.get("id").and_then(serde_json::Value::as_str) == Some(&id))
    }
}

impl Reader {
    fn undone(&self) -> std::sync::MutexGuard<'_, Undone> {
        self.undone_of()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn blocks(&self, ids: &[i64]) -> Result<Vec<Loaded>> {
        let kept = &self.context().blocks;
        let (known, as_of) = kept.known();
        let rows = self.rows_of(LOAD, &[&ids, &known, &as_of]).await?;
        let mut undone: Vec<Option<Arc<Block>>> = Vec::with_capacity(rows.len());
        let mut outside = Vec::new();
        for row in &rows {
            let body: Option<Vec<u8>> = row.try_get("body")?;
            let block = kept.get(row.try_get("id")?, row.try_get("as_of")?);
            let elsewhere: bool = row.try_get("elsewhere")?;
            undone.push(match (body, block) {
                (Some(body), _) => Some(self.undo_one(row, Body::of(row, body)?).await?),
                (None, Some(block)) => Some(block),
                (None, None) => {
                    if elsewhere {
                        outside.push(row);
                    }
                    None
                }
            });
        }
        let mut came = Vec::with_capacity(outside.len());
        for some in outside.chunks(FROM_OUTSIDE) {
            let some = some.iter().map(|row| self.lies_outside(row));
            came.extend(futures_util::future::try_join_all(some).await?);
        }
        let mut came = came.into_iter();
        let mut all = Vec::with_capacity(rows.len());
        for (row, block) in rows.iter().zip(undone) {
            let elsewhere: bool = row.try_get("elsewhere")?;
            let block = match block {
                Some(block) => block,
                None if elsewhere => {
                    let body = came.next().ok_or_else(|| away_or_damaged(true))?;
                    self.undo_one(row, body).await?
                }
                None => {
                    // It went out of the memory between the two.
                    let body = "SELECT body FROM roka_cold.block WHERE id = $1";
                    let id: i64 = row.try_get("id")?;
                    let body: Vec<u8> = self.scalar_of(body, &[&id]).await?;
                    self.undo_one(row, Body::of(row, body)?).await?
                }
            };
            let block = self.without_who_left(row, block).await?;
            let void: Vec<Uuid> = row.try_get("void")?;
            all.push(Loaded {
                block,
                void: void.into_iter().collect(),
            });
        }
        Ok(all)
    }
    /// A block with all that was ever written into it, also of who left since.
    pub(super) async fn as_it_was_written(&self, id: i64) -> Result<Option<Arc<Block>>> {
        let none: [Vec<i64>; 2] = Default::default();
        let rows = self
            .rows_as_they_are(LOAD, &[&vec![id], &none[0], &none[1]])
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let body = match row.try_get("body")? {
            Some(body) => Body::of(row, body)?,
            None => self.lies_outside(row).await?,
        };
        self.undo_one(row, body).await.map(Some)
    }
    async fn undo_one(&self, row: &Row, body: Body) -> Result<Arc<Block>> {
        let (id, as_of): (i64, i64) = (row.try_get("id")?, row.try_get("as_of")?);
        let rebased: bool = row.try_get("rebased")?;
        let shapes = body.shapes;
        let (bytes, sum, size) = (body.bytes, body.sum, body.size);
        let undone = aside(move || {
            let mut block = Block::undo(&bytes, &sum, size)?;
            if rebased {
                block.comes_before_all();
            }
            Ok(block)
        });
        let mut block = undone.await.map_err(|error| {
            tracing::error!(%error, block = id, "a block of what is old cannot be read");
            away_or_damaged(true)
        })?;
        self.as_the_tables_are(row, &shapes, &mut block).await?;
        let block = Arc::new(block);
        self.context().blocks.keep(id, as_of, block.clone());
        Ok(block)
    }

    /// Has these records of a table, or what is under them, stand among the others from here on, where they lie in blocks: of those
    /// that do.
    async fn take_out(&self, table: &str, ids: &[Uuid], lie: Vec<Row>) -> Result<bool> {
        let mut by_block: BTreeMap<i64, HashSet<Uuid>> = BTreeMap::new();
        for row in lie {
            by_block
                .entry(row.try_get(1)?)
                .or_default()
                .insert(row.try_get(0)?);
        }
        let all: Vec<i64> = by_block.keys().copied().collect();
        let blocks = match all.is_empty() {
            true => Vec::new(),
            false => self.blocks(&all).await?,
        };
        let mut undone = self.undone();
        for id in ids {
            undone.looked.insert((table.to_owned(), *id));
        }
        for (block, ids) in blocks.iter().zip(by_block.values()) {
            undone.take_in(block.of_these(ids));
        }
        Ok(!blocks.is_empty())
    }
    /// Those of these of which it is not known whether they lie in a block; none of a table of which none does.
    fn to_look_for(&self, table: &str, ids: &[Uuid]) -> Vec<Uuid> {
        if !self.context().kinds.is_pressed(table) {
            return Vec::new();
        }
        let undone = self.undone();
        let new = |id: &&Uuid| !undone.looked.contains(&(table.to_owned(), **id));
        ids.iter().filter(new).copied().collect()
    }
    /// Has these records, and all that is theirs, stand among the others where they lie in blocks; whether any did.
    pub(crate) async fn undo(&self, table: &str, ids: &[Uuid]) -> Result<bool> {
        let ids = self.to_look_for(table, ids);
        if ids.is_empty() {
            return Ok(false);
        }
        let lie = self.rows_of(WHERE, &[&table, &ids]).await?;
        self.take_out(table, &ids, lie).await
    }

    /// Has all of these blocks of a table stand among the others.
    pub(crate) async fn undo_blocks(&self, table: &str, ids: &[i64]) -> Result<()> {
        let blocks = self.blocks(ids).await?;
        let mut undone = self.undone();
        for block in blocks {
            let mut its = block.counts();
            its.retain(|id| undone.looked.insert((table.to_owned(), *id)));
            undone.take_in(block.of_these(&its));
        }
        Ok(())
    }

    /// The rows of a statement about these records of a table, wherever they lie: asked in the same trip.
    pub(crate) async fn rows_about(
        &self,
        table: &str,
        ids: &[Uuid],
        sql: &str,
        with: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>> {
        let new = self.to_look_for(table, ids);
        if new.is_empty() {
            return self.rows_of(sql, with).await;
        }
        let mut where_from = Batch::default();
        let given: Vec<Param> = vec![Box::new(table.to_owned()), Box::new(new.clone())];
        where_from.read("in which blocks they lie", WHERE, given);
        let mut got = self.ask_behind(where_from, sql, with).await?.into_iter();
        let lie = got.next().map(Got::rows).unwrap_or_default();
        let rows = got.next().map(Got::rows).unwrap_or_default();
        match self.take_out(table, &new, lie).await? {
            true => self.rows_of(sql, with).await,
            false => Ok(rows),
        }
    }
    /// The same of several statements, made anew where they have to be asked again.
    pub(crate) async fn all_about(
        &self,
        these: &[(&str, &[Uuid])],
        make: impl Fn() -> Result<Batch>,
    ) -> Result<Vec<Got>> {
        let mut batch = Batch::default();
        let mut looked = Vec::new();
        for (table, ids) in these {
            let new = self.to_look_for(table, ids);
            if !new.is_empty() {
                let given: Vec<Param> = vec![Box::new((*table).to_owned()), Box::new(new.clone())];
                batch.read("in which blocks they lie", WHERE, given);
                looked.push((*table, new));
            }
        }
        batch.append(make()?);
        let mut got = self.send_batch(batch).await?;
        let rest = got.split_off(looked.len());
        let mut any = false;
        for ((table, ids), lie) in looked.into_iter().zip(got) {
            any |= self.take_out(table, &ids, lie.rows()).await?;
        }
        match any {
            true => self.send_batch(make()?).await,
            false => Ok(rest),
        }
    }

    /// Has those stand among the others of which this rule holds, where what stays in the table of what is pressed is enough to tell: an
    /// order by its number. Whether there are any.
    pub(crate) async fn undo_by<T: Resource>(&self, rule: &Rule<T>) -> Result<bool> {
        if self.context().kinds.pressed_whole(T::TABLE).is_none() || !rule.is_of_columns() {
            return Ok(false);
        }
        let stay = self.what_stays(T::TABLE).await?;
        if !rule
            .reads()
            .iter()
            .all(|name| stay.iter().any(|one| one == name))
        {
            return Ok(false);
        }
        let mut params = Params::default();
        let sql = format!(
            "SELECT its.id FROM roka_cold.\"{}\" AS its WHERE {} LIMIT {AT_ONCE}",
            T::TABLE,
            self.rule_at(rule, "its.", &mut params)
        );
        let rows = self
            .rows_of(&sql, &params.refs().collect::<Vec<_>>())
            .await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        let ids: Vec<Uuid> = ids.collect::<Result<_, _>>()?;
        self.undo(T::TABLE, &ids).await
    }
    /// The columns that stay in the table of what is pressed; none where nothing was.
    async fn what_stays(&self, table: &str) -> Result<Vec<String>> {
        // No mark: they are altered by a new edition of the program alone.
        let kept = &self.context().blocks.stay;
        if let Some(all) = kept.get(Uuid::nil())
            && let Some(its) = all.get(table)
        {
            return Ok(its.clone());
        }
        let sql = "SELECT l.\"table\", ARRAY(SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid = to_regclass(roka.cold_of(l.\"table\")) AND a.attnum > 0 AND NOT a.attisdropped) FROM roka.warm_link l WHERE l.nth = 0 AND l.cold AND l.by IS NULL AND to_regclass(roka.cold_of(l.\"table\")) IS NOT NULL";
        let (mut all, since) = (BTreeMap::new(), Instant::now());
        for row in self.rows_of(sql, &[]).await? {
            all.insert(row.try_get(0)?, row.try_get(1)?);
        }
        let its = all.get(table).cloned();
        if its.is_some() {
            self.keep_in(kept, Uuid::nil(), since, Arc::new(all));
        }
        Ok(its.unwrap_or_default())
    }

    /// Has the rows that are no record's stand among the others that this id is what they are looked for by: what was done to a record.
    #[doc(hidden)]
    pub async fn undo_rows(&self, kind: &str, by_this: Uuid) -> Result<()> {
        let kinds = &self.context().kinds;
        let Some(by) = kinds
            .cold()
            .find(|one| one.kind == kind)
            .and_then(|one| one.by)
        else {
            return Ok(());
        };
        let Some(warm) = kinds.warm().find(|one| one.kind == kind) else {
            return Ok(());
        };
        if !self
            .undone()
            .looked
            .insert((warm.table.to_owned(), by_this))
        {
            return Ok(());
        }
        let sql = "SELECT id FROM roka_cold.block WHERE kind = $1 AND last >= $2 AND first <= $2 ORDER BY id";
        let rows = self.rows_of(sql, &[&kind, &by_this]).await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        let ids: Vec<i64> = ids.collect::<Result<_, _>>()?;
        if ids.is_empty() {
            return Ok(());
        }
        for block in self.blocks(&ids).await? {
            let mut its = block.found_by(by, by_this);
            its.retain(|id| !block.void.contains(id));
            self.undone().take_in(block.of_these(&its));
        }
        Ok(())
    }

    /// The same of those with these ids, which are no record's.
    #[doc(hidden)]
    pub async fn undo_lines(&self, kind: &str, ids: &[Uuid]) -> Result<()> {
        let sql = "SELECT DISTINCT b.id FROM unnest($2::uuid[]) AS i JOIN roka_cold.block b ON b.kind = $1 AND i BETWEEN b.low AND b.high ORDER BY 1";
        let new: HashSet<Uuid> = {
            let mut undone = self.undone();
            let new = |id: &&Uuid| undone.looked.insert((kind.to_owned(), **id));
            ids.iter().filter(new).copied().collect()
        };
        if new.is_empty() || !self.context().kinds.cold().any(|one| one.kind == kind) {
            return Ok(());
        }
        let ids: Vec<Uuid> = new.iter().copied().collect();
        let rows = self.rows_of(sql, &[&kind, &ids]).await?;
        let blocks = rows.iter().map(|row| row.try_get(0));
        let blocks: Vec<i64> = blocks.collect::<Result<_, _>>()?;
        if blocks.is_empty() {
            return Ok(());
        }
        for block in self.blocks(&blocks).await? {
            let mut its = block.counts();
            its.retain(|id| new.contains(id));
            self.undone().take_in(block.of_these(&its));
        }
        Ok(())
    }

    pub(crate) async fn undo_between(&self, kind: &str, low: Uuid, high: Uuid) -> Result<()> {
        if !self.context().kinds.cold().any(|one| one.kind == kind) {
            return Ok(());
        }
        let sql = "SELECT id FROM roka_cold.block WHERE kind = $1 AND high >= $2 AND low <= $3 ORDER BY id";
        let rows = self.rows_of(sql, &[&kind, &low, &high]).await?;
        let blocks: Result<Vec<i64>> = rows.iter().map(|row| Ok(row.try_get(0)?)).collect();
        for block in self.blocks(&blocks?).await? {
            let mut its = block.counts();
            its.retain(|id| (low..=high).contains(id));
            self.undone().take_in(block.of_these(&its));
        }
        Ok(())
    }

    /// What was undone counts no more: where it lies is another now.
    pub(crate) fn sees_anew(&self) {
        *self.undone() = Undone::default();
    }

    /// Fills in what is not said of these records as they were, by what they are, where they lie in blocks.
    pub(crate) async fn fill_in(&self, table: &str, were: &mut [serde_json::Value]) -> Result<()> {
        let id = |was: &serde_json::Value| was.get("id")?.as_str()?.parse::<Uuid>().ok();
        let ids: Vec<Uuid> = were.iter().filter_map(id).collect();
        if !self.undo(table, &ids).await? {
            return Ok(());
        }
        let undone = self.undone();
        for was in were {
            let now = id(was).and_then(|id| undone.row(table, id));
            if let (Some(now), Some(was)) = (now, was.as_object_mut()) {
                for (name, value) in now {
                    was.entry(name).or_insert(value);
                }
            }
        }
        Ok(())
    }

    /// The blocks of a kind that may have what lies in these spans, those with the latest dates first.
    pub(crate) async fn touched_blocks(
        &self,
        kind: &str,
        spans: &[Span],
        through: Option<(Timestamp, i64)>,
        most: usize,
    ) -> Result<Vec<Touched>> {
        let mut params = Params::default();
        let mut all = vec![format!("b.kind = {}", params.add(kind.to_owned()))];
        all.extend(spans.iter().map(|span| span.sql(&mut params)));
        if let Some((until, id)) = through {
            let (until, id) = (params.add(until), params.add(id));
            all.push(format!("(b.until, b.id) < ({until}, {id})"));
        }
        let sql = format!(
            "SELECT b.id, b.until FROM roka_cold.block b WHERE {} ORDER BY b.until DESC, b.id DESC LIMIT {most}",
            all.join(" AND ")
        );
        self.all_of(&sql, &params.refs().collect::<Vec<_>>()).await
    }

    /// The rows of a statement that finds in what lies in one block what it else finds in their table.
    pub(crate) async fn rows_in_block(
        &self,
        table: &str,
        block: i64,
        make: impl Fn(Look) -> Result<(String, Params)>,
    ) -> Result<Vec<Row>> {
        let Some(block) = self.blocks(&[block]).await?.into_iter().next() else {
            return Ok(Vec::new());
        };
        let its = block.counts();
        let rows = block.of_these(&its);
        let (sql, params) = make(match rows.iter().any(|(its, _)| its == table) {
            true => Look::Whole,
            false => Look::Among(its.into_iter().collect()),
        })?;
        self.rows_among(table, &rows, &sql, &params.refs().collect::<Vec<_>>())
            .await
    }

    /// The rows of a statement for which only these are in a table, and those of others stand among what is there.
    pub(crate) async fn rows_among(
        &self,
        table: &str,
        rows: &[(String, String)],
        sql: &str,
        with: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>> {
        let stands = rows.iter().map(|(its, rows)| Stands {
            table: its,
            rows,
            alone: its == table,
        });
        let stands: Vec<_> = stands.collect();
        let Some((sql, rows)) = stand_in(sql, with.len(), &stands) else {
            return Ok(Vec::new());
        };
        let given = rows.iter().map(|rows| rows as &(dyn ToSql + Sync));
        let all: Vec<_> = with.iter().copied().chain(given).collect();
        self.rows_as_they_are(&sql, &all).await
    }

    /// Rows that are no record's in their order, those that lie in blocks among them: the statement gives so many from behind a place,
    /// which it is told after its own parameters: the id behind which it goes on or none, and with [`Way::AsWritten`] the transaction before
    /// it. `place` says where one stands. Beside them where to go on, where it stopped before it had found so many.
    #[doc(hidden)]
    pub async fn in_order<T: Record>(
        &self,
        sought: Sought<'_>,
        place: impl Fn(&T) -> Place + Send + Sync,
        (sql, with): (&str, &[&(dyn ToSql + Sync)]),
    ) -> Result<(Vec<T>, Option<Place>)> {
        let way = sought.way;
        let kinds = &self.context().kinds;
        let warm = kinds.warm().find(|one| one.kind == sought.kind);
        let pressed = kinds.cold().any(|one| one.kind == sought.kind);
        let mut nearest = Batch::default();
        let table = warm.filter(|_| pressed).map(|one| one.table);
        if table.is_some() {
            let (sql, with) = blocks_ahead(&sought, sought.until, None, Part::First);
            nearest.read("blocks", sql, with.into_vec());
        }
        let after = sought.after;
        let (got, live) = self
            .those_behind::<T>(way, after, nearest, (sql, with))
            .await?;
        let nearest = got.into_iter().flat_map(Got::rows).next();
        let nearest = nearest.map(|row| Ahead::read(&row)).transpose()?;
        let (Some(table), Some(nearest)) = (table, nearest) else {
            return Ok((live, None));
        };
        let full = live
            .last()
            .filter(|_| live.len() >= sought.most)
            .map(&place);
        // Behind all he is given by these lies what is pressed: that is looked for when he goes on.
        if full.is_some_and(|full| way.comes_before(full, nearest.edge)) {
            return Ok((live, None));
        }
        let far = full.or(sought.until);
        let mut ahead = Queue::new(&sought, far);
        if ahead.peek(self).await?.is_none() {
            return Ok((live, None));
        }
        let (mut found, mut start, mut looked) = (Vec::new(), sought.after, 0);
        let mut blocks: BTreeMap<i64, Loaded> = BTreeMap::new();
        let mut held: Vec<(Place, i64)> = Vec::new();
        loop {
            if let Some(next) = ahead.known.pop_front() {
                let block = self.blocks(&[next.id]).await?.into_iter().next();
                if let Some(block) = block {
                    let its = block.places(way == Way::AsWritten);
                    let its = its.filter(|at| {
                        !block.void.contains(&at.1)
                            && start.is_none_or(|start| way.comes_before(start, *at))
                    });
                    held.extend(its.map(|at| (at, next.id)));
                    blocks.insert(next.id, block);
                }
                looked += 1;
            }
            let edge = ahead.peek(self).await?.map(|next| next.edge);
            let is_settled = |at: Place| edge.is_none_or(|edge| way.comes_before(at, edge));
            let goes_on = edge.is_none_or(|edge| {
                start.is_none_or(|start| way.comes_before(start, way.just_before(edge)))
            });
            let settled = held.iter().filter(|(at, _)| is_settled(*at)).count();
            let enough = settled >= sought.most || looked >= AT_ONCE;
            if edge.is_some() && !(enough && goes_on) {
                continue;
            }
            let mut rows: Vec<Rows> = Vec::new();
            for (id, block) in &blocks {
                let its = held.iter().filter(|(at, of)| of == id && is_settled(*at));
                let its: HashSet<Uuid> = its.map(|(at, _)| at.1).collect();
                if !its.is_empty() {
                    rows.extend(block.of_these(&its));
                }
            }
            {
                let mut undone = self.undone();
                undone.rows.remove(table);
                undone.take_in(rows);
            }
            let none = Batch::default();
            let more = self.those_behind::<T>(way, start, none, (sql, with)).await;
            self.undone().rows.remove(table);
            found.extend(more?.1.into_iter().filter(|one| is_settled(place(one))));
            found.truncate(sought.most);
            let Some(edge) = edge.filter(|_| found.len() < sought.most) else {
                return Ok((found, None));
            };
            let next = way.just_before(edge);
            if looked >= AT_ONCE {
                if sought.stops {
                    return Ok((found, Some(next)));
                }
                looked = 0;
            }
            held.retain(|(at, _)| !is_settled(*at));
            blocks.retain(|id, _| held.iter().any(|(_, of)| of == id));
            start = Some(next);
        }
    }

    async fn those_behind<T: Record>(
        &self,
        way: Way,
        after: Option<Place>,
        reads: Batch,
        (sql, with): (&str, &[&(dyn ToSql + Sync)]),
    ) -> Result<(Vec<Got>, Vec<T>)> {
        let (xid, id) = after.map(|(xid, id)| (xid.to_string(), id)).unzip();
        let mut all = with.to_vec();
        if way == Way::AsWritten {
            all.push(&xid);
        }
        all.push(&id);
        self.all_behind(reads, sql, &all).await
    }
}

impl<'a> Queue<'a> {
    fn new(sought: &'a Sought<'a>, far: Option<Place>) -> Self {
        Self {
            sought,
            far,
            known: VecDeque::new(),
            last: None,
            is_all: false,
        }
    }

    /// The next of them.
    async fn peek(&mut self, reader: &Reader) -> Result<Option<Ahead>> {
        while self.known.is_empty() && !self.is_all {
            let (part, most) = match self.sought.names {
                Some(_) => (Part::Filters, FILTERS_AT_ONCE),
                None => (Part::Ids, AT_ONCE + 1),
            };
            let (sql, with) = blocks_ahead(self.sought, self.far, self.last, part);
            let with: Vec<_> = with.refs().collect();
            let rows = reader.rows_of(&sql, &with).await?;
            self.is_all = rows.len() < most;
            for row in rows {
                let one = Ahead::read(&row)?;
                self.last = Some(one);
                let may_have = match self.sought.names {
                    Some(id) => Names::may_have(&row.try_get::<_, Vec<u8>>("names")?, id),
                    None => true,
                };
                if may_have {
                    self.known.push_back(one);
                }
            }
        }
        Ok(self.known.front().copied())
    }
}

impl Ahead {
    fn read(row: &Row) -> Result<Self> {
        let xid: i64 = row.try_get("xid")?;
        Ok(Self {
            id: row.try_get("id")?,
            edge: (u64::try_from(xid).unwrap_or_default(), row.try_get("at")?),
        })
    }
}

/// How much is asked of the blocks ahead.
#[derive(Clone, Copy)]
enum Part {
    /// The first alone, whatever names are in it.
    First,
    Ids,
    /// With what says which names may be in each.
    Filters,
}

/// The statement for the blocks in which something is sought no further than this, from behind the last that was read.
fn blocks_ahead(
    sought: &Sought<'_>,
    far: Option<Place>,
    last: Option<Ahead>,
    part: Part,
) -> (String, Params) {
    let mut params = Params::default();
    let kind = params.add(sought.kind.to_owned());
    let most = match part {
        Part::First => 1,
        Part::Ids => AT_ONCE + 1,
        Part::Filters => FILTERS_AT_ONCE,
    };
    let names = match part {
        Part::Filters => ", b.names",
        Part::First | Part::Ids => "",
    };
    let mut all = vec![format!("b.kind = {kind}")];
    let sql = match sought.way {
        Way::NewestFirst | Way::OldestFirst => {
            let (begins, ends, back, on, down) = if sought.way == Way::OldestFirst {
                ("b.low", "b.high", "<", ">", "")
            } else {
                ("b.high", "b.low", ">", "<", " DESC")
            };
            if let Some((_, after)) = sought.after {
                all.push(format!("{ends} {on} {}", params.add(after)));
            }
            if let Some((_, far)) = far {
                all.push(format!("{begins} {back}= {}", params.add(far)));
            }
            if let Some(last) = last {
                let (at, id) = (params.add(last.edge.1), params.add(last.id));
                all.push(format!(
                    "{begins} {on}= {at} AND ({begins} {on} {at} OR b.id > {id})"
                ));
            }
            if let Some(of) = sought.of {
                let of = params.add(of);
                all.push(format!("b.first <= {of} AND b.last >= {of}"));
            }
            format!(
                "SELECT b.id{names}, 0::bigint AS xid, {begins} AS at FROM roka_cold.block b WHERE {} ORDER BY {begins}{down}, b.id LIMIT {most}",
                all.join(" AND ")
            )
        }
        Way::AsWritten => {
            let last = last.map(|last| (last.edge, params.add(last.id)));
            let mut place = |(xid, id): Place| {
                let xid = params.add(i64::try_from(xid).unwrap_or(i64::MAX));
                format!("{xid}, {}", params.add(id))
            };
            let after = sought
                .after
                .map(|at| format!("(b.final, b.high) > ({})", place(at)));
            let far = far.map(|at| format!("(b.xid, b.at) < ({})", place(at)));
            let last =
                last.map(|(edge, id)| format!("(b.xid, b.at, b.id) > ({}, {id})", place(edge)));
            let asked: Vec<_> = ["true".to_owned()]
                .into_iter()
                .chain(after)
                .chain(far)
                .chain(last)
                .collect();
            format!(
                "SELECT b.id{names}, b.xid, b.at FROM (SELECT b.id{names}, CASE WHEN b.rebased THEN 0 ELSE (b.dates->'xid'->>0)::bigint END AS xid, CASE WHEN b.rebased THEN 0 ELSE (b.dates->'xid'->>1)::bigint END AS final, CASE WHEN b.rebased THEN b.low ELSE '00000000-0000-0000-0000-000000000000' END AS at, CASE WHEN b.rebased THEN b.high ELSE 'ffffffff-ffff-ffff-ffff-ffffffffffff' END AS high FROM roka_cold.block b WHERE {}) b
                 WHERE {} ORDER BY b.xid, b.at, b.id LIMIT {most}",
                all.join(" AND "),
                asked.join(" AND ")
            )
        }
    };
    (sql, params)
}

/// So many blocks are looked through for one part of a list.
pub(crate) const BLOCKS_AT_ONCE: usize = AT_ONCE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_called_otherwise_only_where_it_is_read() {
        for (sql, is) in [
            (
                "SELECT shop.orders.id FROM shop.orders WHERE a = 'shop.orders'",
                Some(r#"SELECT "shop.orders".id FROM "shop.orders" WHERE a = 'shop.orders'"#),
            ),
            ("SELECT id FROM shop.orders_old", None),
            ("SELECT id FROM myshop.orders", None),
            ("INSERT INTO shop.orders SELECT 1", None),
            (
                "WITH a AS (DELETE FROM shop.orders RETURNING 1) SELECT 1",
                None,
            ),
            (
                "SELECT id FROM \"x\", shop.orders o",
                Some("SELECT id FROM \"x\", \"shop.orders\" o"),
            ),
        ] {
            assert_eq!(renamed(sql, "shop.orders").as_deref(), is, "{sql}");
        }
        let hot = format!("SELECT id FROM {}", crate::hot_side("shop.orders"));
        assert_eq!(renamed(&hot, "shop.orders"), None);
    }

    #[test]
    fn rows_stand_beside_those_of_their_table() {
        let one = |alone| Stands {
            table: "shop.orders",
            rows: "{}",
            alone,
        };
        let (sql, given) = stand_in(
            "WITH x AS (SELECT 1) SELECT id FROM shop.orders",
            2,
            &[one(false)],
        )
        .unwrap();
        assert_eq!(given, ["[{}]"]);
        assert_eq!(
            sql,
            "WITH \"shop.orders\" AS NOT MATERIALIZED (SELECT t.*, t.tableoid FROM shop.orders AS t UNION ALL SELECT r.*, 0::oid AS tableoid FROM json_populate_recordset(NULL::shop.orders, $3::text::json) AS r), x AS (SELECT 1) SELECT id FROM \"shop.orders\""
        );
        assert!(stand_in("SELECT id FROM shop.orders FOR UPDATE", 0, &[one(true)]).is_none());
        assert!(stand_in("SELECT id FROM shop.lines", 0, &[one(true)]).is_none());
    }
}
