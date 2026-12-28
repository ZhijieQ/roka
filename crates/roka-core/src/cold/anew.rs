//! A block written anew: nothing in one is changed, but it is read, put right, and put in the place of the former in one transaction. So
//! goes what is personal of somebody who left, what older keys sealed, and how a table looked before.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio_postgres::Row;
use uuid::Uuid;

use super::{
    aside,
    block::{Block, Names, Resealed},
    shape::{one_text, quoted},
};
use crate::{Account, Action, Caller, Context, Id, Moves, Reader, Result, Tx};

/// So many blocks are asked whether somebody is named in them at once.
const AT_ONCE: i64 = 1000;

/// What of a table is somebody's, and what becomes of it when he goes: `$1` is his account.
#[derive(Clone, Debug, Default)]
pub(crate) struct His {
    pub table: String,
    pub is: String,
    /// The columns that are emptied, each with what stands in it then; none: the rows go.
    pub sets: Option<BTreeMap<String, String>>,
    /// Where the rows do not say whose they are: the table of the records they belong to, and which of those are his.
    pub heads: Option<Heads>,
    pub names: Option<Naming>,
    /// What of him is yet to go from the table itself, by others than who says this.
    pub still: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Heads {
    pub table: String,
    pub is: String,
}

/// Fields that name what was only its record's, and goes with what they name.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Naming {
    pub fields: Vec<String>,
    /// The column with the id of the record.
    pub of: String,
    pub kind: String,
}

/// The same as it is kept until it is done to every block.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Forget {
    id: i64,
    account: Uuid,
    kind: String,
    table: String,
    his: String,
    sets: Option<BTreeMap<String, String>>,
    heads: Option<Heads>,
    still: Option<String>,
    names: Option<Naming>,
    done: i64,
}

impl His {
    /// The statement that takes him out of the table.
    pub fn sql(&self) -> String {
        let (table, is) = (&self.table, &self.is);
        match &self.sets {
            None => format!("DELETE FROM {table} WHERE {is}"),
            Some(sets) => {
                let sets = sets
                    .iter()
                    .map(|(column, empty)| format!("{column} = {empty}"));
                let sets: Vec<_> = sets.collect();
                format!("UPDATE {table} SET {} WHERE {is}", sets.join(", "))
            }
        }
    }
}

impl Forget {
    /// Whether a block may have anything of him.
    fn may_be_in(&self, names: &[u8], block: &Block) -> bool {
        Names::may_have(names, self.account) || self.heads.is_some() && block.is_of_others()
    }
}

impl Reader {
    /// The block without what is somebody's who left, where that is not yet written.
    pub(super) async fn without_who_left(
        &self,
        row: &Row,
        block: Arc<Block>,
    ) -> Result<Arc<Block>> {
        let Some(forgets) = row.try_get::<_, Option<Json>>("forgets")? else {
            return Ok(block);
        };
        let mut forgets: Vec<Forget> = serde_json::from_value(forgets)?;
        let names: Vec<u8> = row.try_get("names")?;
        forgets.retain(|one| one.may_be_in(&names, &block));
        if forgets.is_empty() {
            return Ok(block);
        }
        let mut without = (*block).clone();
        for one in &forgets {
            self.forgotten(one, &mut without).await?;
        }
        Ok(Arc::new(without))
    }

    async fn forgotten(&self, one: &Forget, block: &mut Block) -> Result<()> {
        let places = block.places_of_tables();
        let mut its = places.into_iter().filter(|(table, _)| *table == one.table);
        let Some(first) = its.next() else {
            return Ok(());
        };
        let shape = self.shape_of(&one.table).await?;
        let is = format!("coalesce(({}), false)", one.his);
        let sql = match &one.sets {
            None => shape.rows(&format!("{} WHERE NOT {is}", one.table), quoted),
            Some(sets) => shape.rows(&one.table, |name| match sets.get(name) {
                Some(empty) => format!("CASE WHEN {is} THEN {empty} ELSE {} END", quoted(name)),
                None => quoted(name),
            }),
        };
        for (table, nth) in std::iter::once(first).chain(its) {
            let rows = among(block, &table, nth);
            let rows = self
                .rows_among(&table, &rows, &sql, &[&one.account])
                .await?;
            block.becomes(&table, nth, one_text(&rows)?)?;
        }
        Ok(())
    }

    /// The blocks behind this one that may have something of somebody.
    async fn blocks_with(
        &self,
        kind: &str,
        account: Uuid,
        heads: Option<&Heads>,
        after: i64,
    ) -> Result<Vec<i64>> {
        let mut all: Vec<i64> = Vec::new();
        if let Some(heads) = heads {
            let sql = format!("SELECT id FROM {} WHERE {}", heads.table, heads.is);
            let rows = self.rows_as_they_are(&sql, &[&account]).await?;
            let ids = rows.iter().map(|row| row.try_get(0));
            let ids: Vec<Uuid> = ids.collect::<std::result::Result<_, _>>()?;
            let sql = "SELECT w.block FROM roka.cold_where($1, $2) w JOIN roka_cold.block b ON b.id = w.block WHERE b.kind = $3 AND b.id > $4
                UNION SELECT v.block FROM roka_cold.void v JOIN roka_cold.block b ON b.id = v.block WHERE v.id = ANY ($2) AND b.kind = $3 AND b.id > $4";
            let rows = self
                .rows_as_they_are(sql, &[&heads.table, &ids, &kind, &after])
                .await?;
            for row in rows {
                all.push(row.try_get(0)?);
            }
        }
        let mut last = after;
        loop {
            let sql = "SELECT id, names FROM roka_cold.block WHERE kind = $1 AND id > $2 ORDER BY id LIMIT $3";
            let rows = self
                .rows_as_they_are(sql, &[&kind, &last, &AT_ONCE])
                .await?;
            for row in &rows {
                last = row.try_get(0)?;
                if Names::may_have(row.try_get(1)?, account) {
                    all.push(last);
                }
            }
            if rows.len() < usize::try_from(AT_ONCE).unwrap_or(usize::MAX) {
                break;
            }
        }
        all.sort_unstable();
        all.dedup();
        Ok(all)
    }

    /// The rows of a statement over a table, `$1` being somebody's account, as they lie in blocks and not in the table.
    pub(crate) async fn his_in_blocks(
        &self,
        table: &str,
        heads: Option<&Heads>,
        account: Id<Account>,
        sql: &str,
    ) -> Result<Vec<Row>> {
        let mut found = Vec::new();
        let sql_of_kinds = "SELECT DISTINCT l.kind FROM roka.warm_link l WHERE l.\"table\" = $1 AND l.cold AND EXISTS (SELECT FROM roka_cold.block b WHERE b.kind = l.kind)";
        for row in self.rows_as_they_are(sql_of_kinds, &[&table]).await? {
            let kind: String = row.try_get(0)?;
            for id in self.blocks_with(&kind, account.uuid(), heads, 0).await? {
                for block in self.blocks(&[id]).await? {
                    let rows = block.of_these(&block.counts());
                    if rows.iter().any(|(its, _)| its == table) {
                        found.extend(self.rows_among(table, &rows, sql, &[&account]).await?);
                    }
                }
            }
        }
        found.extend(self.his_in_bin(table, account, sql).await?);
        Ok(found)
    }
}

/// The rows of one table of a block, and beside them those of its other tables.
fn among(block: &Block, table: &str, nth: usize) -> Vec<(String, String)> {
    let mut rows = vec![(table.to_owned(), block.rows_at(table, nth))];
    rows.extend(block.all().into_iter().filter(|(its, _)| its != table));
    rows
}

impl Tx {
    /// Takes somebody out of a table: what is there at once, on both sides, and what is pressed from here on for whoever reads it, until
    /// it is written so.
    pub(crate) async fn forgets(&self, his: &His, account: Id<Account>) -> Result<u64> {
        self.nothing_moves().await?;
        let says = "SELECT set_config('roka.old', $1, true)";
        self.rows_of(says, &[&"forgets"]).await?;
        let gone = self.execute_of(&his.sql(), &[&account]).await?;
        self.rows_of(says, &[&""]).await?;
        self.forgets_in_blocks(his, account).await?;
        self.forgets_in_bin(his, account).await?;
        Ok(gone)
    }
    /// The same of what was deleted, at once. What he is in and nobody knows how to read any more goes whole.
    async fn forgets_in_bin(&self, his: &His, account: Id<Account>) -> Result<()> {
        let one = Forget {
            id: 0,
            account: account.uuid(),
            kind: String::new(),
            table: his.table.clone(),
            his: his.is.clone(),
            sets: his.sets.clone(),
            heads: his.heads.clone(),
            still: None,
            names: his.names.clone(),
            done: 0,
        };
        for mut entry in self.deleted_with(&his.table, account.uuid(), true).await? {
            if entry.lost.is_some() {
                self.goes_for_good(Some(vec![entry.id])).await?;
                continue;
            }
            self.let_go_of(&one, &entry.block).await?;
            self.forgotten(&one, &mut entry.block).await?;
            self.deleted_anew(entry).await?;
        }
        Ok(())
    }
    pub(crate) async fn forgets_in_blocks(&self, his: &His, account: Id<Account>) -> Result<()> {
        let what = json!({
            "account": account, "table": his.table, "his": his.is, "sets": his.sets,
            "heads": his.heads, "still": his.still, "names": his.names, "at": self.now(),
        });
        let sql = "SELECT roka.cold_forget($1)";
        self.rows_as_they_are(sql, &[&what]).await.map(drop)
    }

    /// What the audit has of somebody who goes, where it is pressed: the tables of it are cleared by `roka.forget_in_audit`.
    #[doc(hidden)]
    pub async fn forgets_in_audit(&self, account: Id<Account>) -> Result<()> {
        let sets = |all: &[(&str, &str)]| {
            let all = all.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned()));
            Some(all.collect())
        };
        let whence = "account_id = $1 AND (address IS NOT NULL OR agent <> '' OR detail IS NOT NULL OR salt_whence IS NOT NULL)";
        let his = [
            (
                whence,
                sets(&[
                    ("address", "NULL"),
                    ("agent", "''"),
                    ("detail", "NULL"),
                    ("salt_whence", "NULL"),
                ]),
            ),
            (
                "personal_of = $1",
                sets(&[
                    ("changes", "changes - personal"),
                    ("personal", "NULL"),
                    ("personal_of", "NULL"),
                    ("salt_changes", "NULL"),
                ]),
            ),
        ];
        for (is, sets) in his {
            let his = His {
                table: "roka.audit".to_owned(),
                is: is.to_owned(),
                still: Some(is.to_owned()),
                sets,
                ..His::default()
            };
            self.forgets_in_blocks(&his, account).await?;
        }
        Ok(())
    }

    /// Writes a block as it is read now: without who left, as its tables are, sealed by the first key, and without what does not count
    /// any more. What could not be opened is said.
    async fn written_anew(&self, id: i64) -> Result<(bool, Resealed)> {
        self.has_the_turn(true).await?;
        self.let_go(id).await?;
        let Some(loaded) = self.blocks(&[id]).await?.into_iter().next() else {
            return Ok((false, Resealed::default()));
        };
        let sql = "SELECT b.edition, b.kind, (SELECT jsonb_object_agg(o.key, (SELECT max(s.edition) FROM roka_cold.shape s WHERE s.\"table\" = o.key)) FROM jsonb_each(b.shapes) o) AS shapes,
              (SELECT l.\"by\" FROM roka.warm_link l WHERE l.kind = b.kind AND l.nth = 0) AS by FROM roka_cold.block b WHERE b.id = $1";
        let rows = self.rows_as_they_are(sql, &[&id]).await?;
        let row = rows.first().context("a block that is not there")?;
        let (edition, shapes): (i32, Json) = (row.try_get("edition")?, row.try_get("shapes")?);
        let by: Option<String> = row.try_get("by")?;
        let cx = self.context().clone();
        let made = aside(move || {
            let mut block = loaded.only(&loaded.counts());
            let resealed = block.seal_anew(&cx.keys)?;
            let pressed = block.press()?;
            // As it will be read.
            let back = Block::undo(&pressed.body, &pressed.sum, pressed.size)?;
            anyhow::ensure!(
                back.all() == block.all(),
                "it does not come out as it went in"
            );
            Ok((block, pressed, resealed, cx.keys.places()))
        });
        let (block, pressed, resealed, places) = made.await?;
        let int = |n: usize| i32::try_from(n).map_err(anyhow::Error::from);
        let ids: Vec<Uuid> = block.ids().collect();
        let found_by: Vec<Uuid> = by.map(|by| block.heads(&by).collect()).unwrap_or_default();
        let nobody = Uuid::nil();
        let heads = (!block.is_of_others()).then(|| format!("[{}]", block.of_heads()));
        let sql = "SELECT roka.cold_anew($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)";
        let is_written = self
            .scalar_of(
                sql,
                &[
                    &id,
                    &edition,
                    &int(ids.len())?,
                    &int(block.rows())?,
                    &found_by.iter().min(),
                    &found_by.iter().max(),
                    &ids.iter().min().unwrap_or(&nobody),
                    &ids.iter().max().unwrap_or(&nobody),
                    &block.names(),
                    &block.keys(&places),
                    &shapes,
                    &int(pressed.size)?,
                    &pressed.sum.as_slice(),
                    &pressed.body,
                    &heads,
                ],
            )
            .await?;
        self.sees_anew();
        Ok((is_written, resealed))
    }
}

/// What a round did to blocks: how many it wrote anew, and whether there is more to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anew {
    pub blocks: i64,
    pub more: bool,
}

const WRITES: &str = "roka.cold_anew";

/// Takes those who left out of the next blocks, for as long as `goes_on`: what is not done yet nobody sees all the same. One that cannot
/// be read holds up only the one it is of.
pub async fn forget_in_blocks(cx: &Context, goes_on: impl Fn() -> bool) -> Result<Anew> {
    let mut done = Anew::default();
    let mut wrong = None;
    let sql = "SELECT to_jsonb(f) FROM roka_cold.forget f ORDER BY f.id";
    let rows = cx.write.get().await?.query(sql, &[]).await?;
    for row in rows {
        let one: Forget = serde_json::from_value(row.try_get(0)?)?;
        match one.leaves_all(cx, &goes_on, &mut done.blocks).await {
            Ok(through) => done.more |= !through,
            Err(error) if error.is_database_away() || error.is_out_of_room() => return Err(error),
            Err(error) => wrong = wrong.or(Some(error)),
        }
    }
    wrong.map_or(Ok(done), Err)
}

impl Forget {
    /// Whether he is out of all there are.
    async fn leaves_all(
        &self,
        cx: &Context,
        goes_on: impl Fn() -> bool,
        written: &mut i64,
    ) -> Result<bool> {
        let Some(blocks) = self.blocks(cx).await? else {
            return Ok(false);
        };
        for id in blocks {
            if !goes_on() {
                return Ok(false);
            }
            *written += i64::from(self.leaves(cx, id).await?);
        }
        let work = |tx: Tx| async move { tx.is_forgotten(self.id, None, 0).await };
        cx.transaction(&Caller::system(WRITES), &Action::new("old.forget"), work)
            .await?;
        Ok(true)
    }

    /// The blocks that may still have something of him; none while something of him in the table itself may yet be pressed.
    async fn blocks(&self, cx: &Context) -> Result<Option<Vec<i64>>> {
        let work = |tx: Tx| async move {
            tx.has_the_turn(true).await?;
            if let Some(still) = &self.still {
                let sql = format!("SELECT EXISTS (SELECT FROM {} WHERE {still})", self.table);
                let rows = tx.rows_as_they_are(&sql, &[&self.account]).await?;
                if rows.iter().any(|row| row.get(0)) {
                    return Ok(None);
                }
            }
            let heads = self.heads.as_ref();
            let all = tx.blocks_with(&self.kind, self.account, heads, self.done);
            all.await.map(Some)
        };
        cx.transaction(&Caller::system(WRITES), &Action::new("old.forget"), work)
            .await
    }

    /// Writes one without him.
    async fn leaves(&self, cx: &Context, id: i64) -> Result<bool> {
        let work = |tx: Tx| async move {
            tx.has_the_turn(true).await?;
            let (written, _) = tx.written_anew(id).await?;
            tx.is_forgotten(self.id, Some(id), i64::from(written))
                .await?;
            Ok(written)
        };
        cx.transaction(&Caller::system(WRITES), &Action::new("old.forget"), work)
            .await
    }
}

impl Tx {
    async fn is_forgotten(&self, id: i64, block: Option<i64>, n: i64) -> Result<()> {
        let sql = "SELECT roka.cold_forgot($1, $2, $3, $4)";
        self.rows_as_they_are(sql, &[&id, &block, &n, &self.now()])
            .await?;
        Ok(())
    }

    /// What the fields that go of those who left named was their record's alone, and goes too: before the block is without them.
    pub(super) async fn let_go(&self, id: i64) -> Result<()> {
        let sql = "SELECT to_jsonb(f), b.names FROM roka_cold.block b JOIN roka_cold.forget f ON f.kind = b.kind AND f.done < b.id WHERE b.id = $1 AND f.names IS NOT NULL ORDER BY f.id";
        let rows = self.rows_as_they_are(sql, &[&id]).await?;
        if rows.is_empty() {
            return Ok(());
        }
        let Some(block) = self.as_it_was_written(id).await? else {
            return Ok(());
        };
        for row in rows {
            let one: Forget = serde_json::from_value(row.try_get(0)?)?;
            if one.may_be_in(row.try_get(1)?, &block) {
                self.let_go_of(&one, &block).await?;
            }
        }
        Ok(())
    }

    async fn let_go_of(&self, one: &Forget, block: &Block) -> Result<()> {
        let kinds = &self.context().kinds;
        let naming = one.names.as_ref();
        let Some((naming, kind)) =
            naming.and_then(|it| Some((it, kinds.all().find(|kind| kind.name == it.kind)?)))
        else {
            return Ok(());
        };
        let mut goes = Vec::new();
        for (table, nth) in block.places_of_tables() {
            if table != one.table {
                continue;
            }
            let rows = among(block, &table, nth);
            for field in &naming.fields {
                let sql = format!(
                    "SELECT {}, {field} FROM {table} WHERE ({}) AND {field} IS NOT NULL",
                    naming.of, one.his
                );
                let its = self
                    .rows_among(&table, &rows, &sql, &[&one.account])
                    .await?;
                for row in its {
                    goes.push((row.try_get(0)?, row.try_get(1)?));
                }
            }
        }
        let (kind, comes) = (kind.name, Vec::new());
        self.have_moved(Moves { kind, comes, goes }).await
    }
}

/// Blocks that hold up nobody, and are to be written anew all the same.
#[derive(Clone, Copy, Debug)]
pub enum Behind {
    /// Written as a table looked before.
    Shape,
    /// Something in them is sealed by another key than the first.
    Keys,
}

impl Behind {
    fn sql(self) -> &'static str {
        match self {
            Self::Shape => {
                "FROM roka_cold.block b WHERE $1::text IS NOT NULL AND EXISTS (SELECT FROM roka_cold.shape s WHERE s.edition > (b.shapes->>s.\"table\")::integer)"
            }
            Self::Keys => {
                "FROM roka_cold.block b WHERE b.keys <> '{}' AND NOT b.keys <@ ARRAY[$1::text]"
            }
        }
    }
    /// How many blocks are behind, those in the bin among them.
    pub async fn count(self, cx: &Context) -> Result<i64> {
        let deleted = match self {
            Self::Shape => "0",
            Self::Keys => {
                "(SELECT count(*) FROM roka.bin b WHERE b.keys <> '{}' AND NOT b.keys <@ ARRAY[$1::text])"
            }
        };
        let sql = format!("SELECT count(*) + {deleted} {}", self.sql());
        let row = cx
            .write
            .get()
            .await?
            .query_one(&sql, &[&cx.keys.first()])
            .await?;
        Ok(row.try_get(0)?)
    }
    /// Writes the next of them anew, but for these; which it was, and what in it no key there is opens. None where there is none.
    pub async fn write_next(self, cx: &Context, but: &[i64]) -> Result<Option<(i64, Resealed)>> {
        let sql = format!(
            "SELECT b.id {} AND b.id <> ALL ($2) ORDER BY b.id LIMIT 1",
            self.sql()
        );
        let row = cx
            .write
            .get()
            .await?
            .query_opt(&sql, &[&cx.keys.first(), &but])
            .await?;
        let Some(row) = row else {
            let sql = "SELECT roka.cold_shapes_unused()";
            cx.write.get().await?.query_one(sql, &[]).await?;
            return Ok(None);
        };
        let id: i64 = row.try_get(0)?;
        let work = |tx: Tx| async move { tx.written_anew(id).await };
        let (_, resealed) = cx
            .transaction(
                &Caller::system(WRITES),
                &Action::new("old.write_anew"),
                work,
            )
            .await?;
        Ok(Some((id, resealed)))
    }
}

/// Seals anew by the first key what others sealed in the next of those in the bin, but for these; which it was, and what in it no key there
/// is opens.
pub async fn seal_deleted(cx: &Context, but: &[Uuid]) -> Result<Option<(Uuid, Resealed)>> {
    let but = but.to_vec();
    let work = |tx: Tx| {
        let but = but.clone();
        async move { tx.seal_deleted(&but).await }
    };
    let action = Action::new("old.write_anew");
    cx.transaction(&Caller::system(WRITES), &action, work).await
}

/// How many who left are still to be taken out of blocks, and how many blocks there are of the kinds that may have something of them.
pub async fn still_forgetting(db: &Reader) -> Result<(i64, i64)> {
    let sql = "SELECT count(DISTINCT f.account), (SELECT count(*) FROM roka_cold.block b WHERE EXISTS (SELECT FROM roka_cold.forget o WHERE o.kind = b.kind AND o.done < b.id)) FROM roka_cold.forget f";
    let rows = db.rows_as_they_are(sql, &[]).await?;
    let row = rows.first().context("a count that is none")?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}
