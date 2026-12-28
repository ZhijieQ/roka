//! What is older still is pressed: some hundred records with all that is theirs in one block, in the same database. It is found, seen
//! and read as ever, by the same rules; `roka.cold_press` is the one way in and `roka.cold_back` the one way out.

mod anew;
mod block;
pub mod pack;
mod shape;
mod undone;

use std::{collections::HashSet, sync::Arc};

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use crate::{
    Action, Caller, Column, Context, Error, Field, Kinds, Refusal, Resource, Result, Setting, Tx,
    WarmLink, warm_side,
};
pub use anew::{Anew, Behind, forget_in_blocks, seal_deleted, still_forgetting};
pub(crate) use anew::{Heads, His, Naming};
pub use block::Resealed;
pub(crate) use block::{Block, Names, Pressed};
pub use shape::Reshapes;
pub(crate) use shape::lost;
pub(crate) use undone::{BLOCKS_AT_ONCE, Look, Reached, Span, Touched, Undone, speaks_of};
pub use undone::{Blocks, Place, Sought, Way};

/// So many records, or rows that are no record's, are in a block.
const TOGETHER: usize = 500;
/// A block is no larger before it is pressed, unless one record alone is.
const LARGEST: usize = 1 << 20;
/// Rows that are no record's are pressed so many at once, sorted by what they are found by: those of one lie in a block or two.
const ROWS_AT_ONCE: i32 = 50_000;
/// Who waits longer than this is pressed with fewer.
const LONGEST: SignedDuration = SignedDuration::from_hours(24 * 31);

/// Of what kind what was put aside is pressed, and when.
#[derive(Clone, Copy, Debug)]
pub struct GoesCold {
    pub kind: &'static str,
    /// Counted from the same moment as until it is put aside; none: never.
    pub days: &'static Setting<Option<i64>>,
    /// The date by which its records are mostly looked for: those near each other lie together.
    usual: Option<&'static str>,
    /// What rows that are no record's are found by.
    by: Option<&'static str>,
}

impl GoesCold {
    pub fn of<T: Resource, V: Field>(
        usual: Column<T, V>,
        days: &'static Setting<Option<i64>>,
    ) -> Self {
        Self {
            kind: T::NAME,
            days,
            usual: Some(usual.name),
            by: None,
        }
    }
    /// Of rows that are no record's, put aside by [`crate::GoesWarm::rows`]; `by` is what they are looked for by.
    pub const fn rows(
        kind: &'static str,
        by: &'static str,
        days: &'static Setting<Option<i64>>,
    ) -> Self {
        Self {
            kind,
            days,
            usual: None,
            by: Some(by),
        }
    }
}

/// A table whose rows may be pressed, with why nobody counts by what is old in it.
#[derive(Clone, Copy, Debug)]
pub struct MayBePressed {
    pub table: &'static str,
    pub why: &'static str,
}

impl Kinds {
    pub fn add_cold(&mut self, it: GoesCold) {
        self.cold.push(it);
    }
    pub fn add_pressed(&mut self, it: MayBePressed) {
        self.pressed.push(it);
    }
    /// The kinds of which what was put aside is pressed.
    pub fn cold(&self) -> impl Iterator<Item = &GoesCold> {
        self.cold.iter()
    }
    /// Writes down of each link whether its rows are pressed.
    pub(crate) fn with_cold(&self, links: &mut [WarmLink]) {
        for link in links {
            let Some(cold) = self.cold.iter().find(|one| one.kind == link.kind) else {
                continue;
            };
            link.cold = self.pressed.iter().any(|one| one.table == link.table);
            if link.nth == 0 {
                link.usual = cold.usual.map(str::to_owned);
                link.by = cold.by.map(str::to_owned);
            }
        }
    }
    /// Records of this table may lie in blocks, or what is theirs.
    pub(crate) fn is_pressed(&self, table: &str) -> bool {
        self.cold
            .iter()
            .any(|cold| cold.by.is_none() && self.lies_in(cold, table))
    }
    fn lies_in(&self, cold: &GoesCold, table: &str) -> bool {
        self.warm()
            .any(|warm| warm.kind == cold.kind && warm.table == table)
    }
    /// Whether anything of a kind is pressed; else only its files go where the cold ones are.
    pub fn has_pressed(&self, kind: &str) -> bool {
        self.warm_links()
            .iter()
            .any(|link| link.kind == kind && link.cold)
    }
    /// The kind whose own rows of this table are pressed, not only what is theirs.
    pub(crate) fn pressed_whole(&self, table: &str) -> Option<&GoesCold> {
        let whole = self.pressed.iter().any(|one| one.table == table);
        let mut all = self.cold.iter().filter(|_| whole);
        all.find(|cold| self.lies_in(cold, table))
    }
    /// What cannot be pressed as it is said.
    pub fn wrong_cold(&self) -> Vec<String> {
        let mut wrong = Vec::new();
        for (nth, one) in self.cold.iter().enumerate() {
            if self
                .cold
                .iter()
                .take(nth)
                .any(|other| other.kind == one.kind)
            {
                wrong.push(format!("it is said twice when {} is pressed", one.kind));
            }
            if !self.warm().any(|warm| warm.kind == one.kind) {
                wrong.push(format!(
                    "{} is pressed, but never put aside first: Module::goes_warm",
                    one.kind
                ));
            }
        }
        let links = self.warm_links();
        for one in &links {
            let above = links
                .iter()
                .find(|up| up.kind == one.kind && Some(up.nth) == one.under);
            let Some(above) = above else { continue };
            if above.cold && !one.cold {
                wrong.push(format!(
                    "{} may be pressed, and {}, which goes with it, may not: Module::may_be_pressed",
                    above.table, one.table
                ));
            }
            if one.cold && !above.cold && above.nth > 0 {
                wrong.push(format!(
                    "{} may be pressed, and {}, to which it belongs, may not: Module::may_be_pressed",
                    one.table, above.table
                ));
            }
        }
        for one in &self.pressed {
            if one.why.trim().is_empty() {
                wrong.push(format!(
                    "it is not said why nobody counts by what is old in {}",
                    one.table
                ));
            }
        }
        let marked = self.all().flat_map(|kind| (kind.sealed)());
        for place in marked.filter(|place| place.marked) {
            if self.pressed.iter().any(|one| one.table == place.table) {
                wrong.push(format!(
                    "{} may be pressed, and is looked for by its sealed {}, by which nothing in a block is found: Module::may_be_pressed",
                    place.table, place.column
                ));
            }
        }
        wrong.sort();
        wrong.dedup();
        wrong
    }
}

/// What of a kind is pressed next: a block at a time.
pub struct ToPress {
    kind: &'static str,
    table: &'static str,
    links: Arc<Vec<WarmLink>>,
    batch: i64,
    chunks: Vec<Vec<Uuid>>,
}

/// Why nothing came of a block.
#[derive(Debug, thiserror::Error)]
enum Not {
    #[error("it would be too large")]
    TooLarge,
    #[error("what comes out of it is not what went in")]
    Unlike,
}

/// What a block is written from.
struct Made {
    block: Block,
    pressed: block::Pressed,
    names: Vec<u8>,
}

pub(crate) async fn aside<T: Send + 'static>(
    does: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T> {
    let done = tokio::task::spawn_blocking(does).await;
    Ok(done.map_err(anyhow::Error::from)??)
}

impl GoesCold {
    /// How many are to be pressed that were done with before this, counted no further than one more than `most`.
    pub async fn count_due(&self, db: &crate::Reader, before: Timestamp, most: i64) -> Result<i64> {
        let most = i32::try_from(most + 1).unwrap_or(i32::MAX);
        let sql = "SELECT count(*) FROM roka.cold_due($1, $2, $3)";
        db.scalar_of(sql, &[&self.kind, &before, &most]).await
    }

    /// The next to be pressed; none where they are still too few.
    pub async fn next(&self, cx: &Context, before: Timestamp) -> Result<Option<ToPress>> {
        let warm = cx.kinds.warm().find(|warm| warm.kind == self.kind);
        let Some(warm) = warm.filter(|_| cx.kinds.has_pressed(self.kind)) else {
            return Ok(None);
        };
        let db = cx.write.get().await?;
        let sql = "SELECT id, moment FROM roka.cold_due($1, $2, $3)";
        let rows = db.query(sql, &[&self.kind, &before, &ROWS_AT_ONCE]).await?;
        let mut ids: Vec<Uuid> = Vec::with_capacity(rows.len());
        let mut oldest = before;
        for row in &rows {
            ids.push(row.try_get(0)?);
            oldest = oldest.min(row.try_get(1)?);
        }
        let is_full = i32::try_from(ids.len()).unwrap_or(i32::MAX) >= ROWS_AT_ONCE;
        let waits_long = oldest.duration_until(before) > LONGEST;
        if !is_full && !waits_long {
            if self.by.is_some() {
                return Ok(None);
            }
            ids.truncate(ids.len() / TOGETHER * TOGETHER);
        }
        if ids.is_empty() {
            return Ok(None);
        }
        db.query_one("SELECT roka.cold_make($1)", &[&self.kind])
            .await?;
        let batch = db
            .query_one("SELECT nextval('roka_cold.batch')", &[])
            .await?;
        let mut links = cx.kinds.warm_links();
        links.retain(|link| link.kind == self.kind && link.cold);
        Ok(Some(ToPress {
            kind: self.kind,
            table: warm.table,
            links: Arc::new(links),
            batch: batch.try_get(0)?,
            chunks: ids.chunks(TOGETHER).rev().map(<[Uuid]>::to_vec).collect(),
        }))
    }
}

impl ToPress {
    /// Presses the next block of them; how many are in it, and none where all are done.
    pub async fn press(&mut self, cx: &Context) -> Result<Option<i64>> {
        while let Some(mut ids) = self.chunks.pop() {
            let error = match self.one(cx, &ids).await {
                Ok(done) => return Ok(Some(done)),
                Err(error) => error,
            };
            let not = match &error {
                Error::Failed(failed) => failed.downcast_ref::<Not>(),
                Error::Refused(_) => None,
            };
            if not.is_none() {
                return Err(error);
            }
            if ids.len() > 1 {
                let more = ids.split_off(ids.len() / 2);
                self.chunks.extend([more, ids]);
                continue;
            }
            tracing::error!(kind = self.kind, id = ?ids, "it stays as it is: what comes out of a block is not what went in");
            let db = cx.write.get().await?;
            db.query_one("SELECT roka.cold_stay($1, $2)", &[&self.kind, &ids])
                .await?;
        }
        Ok(None)
    }

    async fn one(&self, cx: &Context, ids: &[Uuid]) -> Result<i64> {
        let work = |tx: Tx| async move {
            tx.has_the_turn(true).await?;
            let sql = format!(
                "SELECT id FROM {} WHERE id = ANY ($1) AND roka_cold_block IS NULL ORDER BY array_position($1, id)",
                warm_side(self.table)
            );
            let rows = tx.rows_of(&sql, &[&ids]).await?;
            let ids = rows.iter().map(|row| row.try_get(0));
            let ids: Vec<Uuid> = ids.collect::<Result<_, _>>()?;
            if ids.is_empty() {
                return Ok(0);
            }
            let rows = tx
                .rows_of(
                    "SELECT nth, says FROM roka.cold_rows($1, $2)",
                    &[&self.kind, &ids],
                )
                .await?;
            let rows = rows
                .iter()
                .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
            let rows: Vec<(i32, String)> = rows.collect::<Result<_>>()?;
            if ids.len() > 1 && rows.iter().map(|(_, row)| row.len()).sum::<usize>() > LARGEST {
                return Err(anyhow::Error::new(Not::TooLarge).into());
            }
            let (links, its) = (self.links.clone(), ids.clone());
            let made = aside(move || {
                let block = Block::of(&links, &its, rows)?;
                let (pressed, names) = (block.press()?, block.names());
                Ok(Made {
                    block,
                    pressed,
                    names,
                })
            })
            .await?;
            let id = self.put(&tx, &ids, &made).await?;
            let sql = "SELECT body, sum, size FROM roka_cold.block WHERE id = $1";
            let row = tx.rows_of(sql, &[&id]).await?;
            let row = row.first().ok_or_else(Refusal::not_found)?;
            let (body, sum): (Vec<u8>, Vec<u8>) = (row.try_get(0)?, row.try_get(1)?);
            let size: i32 = row.try_get(2)?;
            let (links, all) = (self.links.clone(), ids.iter().copied().collect());
            let rows = aside(move || {
                let back = Block::undo(&body, &sum, usize::try_from(size)?)?;
                back.by_link(&links, &all)
            })
            .await?;
            let sql = "SELECT roka.cold_press($1, $2, $3)";
            if !tx.scalar_of::<bool>(sql, &[&id, &ids, &rows]).await? {
                return Err(anyhow::Error::new(Not::Unlike).into());
            }
            Ok(i64::try_from(ids.len()).unwrap_or(i64::MAX))
        };
        let caller = Caller::system("roka.cold");
        let action = Action::new(format!("old.{}", self.kind));
        cx.transaction(&caller, &action, work).await
    }

    async fn put(&self, tx: &Tx, ids: &[Uuid], made: &Made) -> Result<i64> {
        let int = |n: usize| i32::try_from(n).map_err(anyhow::Error::from);
        let by = self.links.iter().find_map(|link| link.by.as_deref());
        let found_by: Vec<Uuid> = by
            .map(|by| made.block.heads(by).collect())
            .unwrap_or_default();
        // Behind the rows: while they are read nobody changes their tables.
        let tables: Vec<&str> = self.links.iter().map(|link| link.table.as_str()).collect();
        let shapes = "SELECT jsonb_object_agg(e.\"table\", e.edition) FROM (SELECT s.\"table\", max(s.edition) AS edition FROM roka_cold.shape s WHERE s.\"table\" = ANY ($1) GROUP BY 1) e";
        let shapes: serde_json::Value = tx.scalar_of(shapes, &[&tables]).await?;
        let places = tx.context().keys.places();
        let sql = "SELECT roka.cold_put($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)";
        tx.scalar_of(
            sql,
            &[
                &self.kind,
                &self.batch,
                &int(ids.len())?,
                &int(made.block.rows())?,
                &found_by.iter().min(),
                &found_by.iter().max(),
                &ids.iter().min(),
                &ids.iter().max(),
                &made.names,
                &made.block.keys(&places),
                &shapes,
                &int(made.pressed.size)?,
                &made.pressed.sum.as_slice(),
                &made.pressed.body,
                &tx.now(),
            ],
        )
        .await
    }
}

/// The links of a kind as the database goes by them, also of one the program puts aside no more.
const LINKS: &str = "SELECT coalesce(jsonb_agg(to_jsonb(l) - 'live' ORDER BY nth), '[]') FROM roka.warm_link l WHERE kind = $1 AND cold";

impl Tx {
    async fn links_of(&self, kind: &str) -> Result<Vec<WarmLink>> {
        let links: serde_json::Value = self.scalar_of(LINKS, &[&kind]).await?;
        Ok(serde_json::from_value(links)?)
    }

    /// Takes these out of the blocks they lie in, to the warm side.
    pub(crate) async fn out_of_blocks(&self, kind: &str, ids: &[Uuid]) -> Result<()> {
        let links = self.links_of(kind).await?;
        let sql = "SELECT \"table\" FROM roka.warm_link WHERE kind = $1 AND nth = 0";
        let table: Option<String> = self
            .rows_of(sql, &[&kind])
            .await?
            .first()
            .map(|row| row.try_get(0))
            .transpose()?;
        let Some(table) = table.filter(|_| !links.is_empty()) else {
            return Ok(());
        };
        let blocks: Vec<i64> = if links.iter().any(|link| link.by.is_some()) {
            let sql = "SELECT DISTINCT b.id FROM unnest($2::uuid[]) AS i JOIN roka_cold.block b ON b.kind = $1 AND i BETWEEN b.low AND b.high WHERE NOT EXISTS (SELECT FROM roka_cold.void v WHERE v.block = b.id AND v.id = i) ORDER BY 1";
            self.ids_of_blocks(sql, &[&kind, &ids]).await?
        } else {
            let sql = "SELECT DISTINCT block FROM roka.cold_where($1, $2) ORDER BY 1";
            self.ids_of_blocks(sql, &[&table, &ids]).await?
        };
        let wanted: HashSet<Uuid> = ids.iter().copied().collect();
        for id in blocks {
            self.empty(id, &links, Some(&wanted)).await?;
        }
        self.sees_anew();
        Ok(())
    }

    async fn ids_of_blocks(
        &self,
        sql: &str,
        with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<Vec<i64>> {
        let rows = self.rows_of(sql, with).await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// Takes the last block there is apart, to the warm side: how many records were in it, by their kind; none where there is no block.
    #[doc(hidden)]
    pub async fn unpack_one(&self) -> Result<Option<(String, i64)>> {
        self.has_the_turn(true).await?;
        let sql = "SELECT id, kind FROM roka_cold.block ORDER BY id DESC LIMIT 1";
        let rows = self.rows_of(sql, &[]).await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let (id, kind): (i64, String) = (row.try_get(0)?, row.try_get(1)?);
        let links = self.links_of(&kind).await?;
        let back = self.empty(id, &links, None).await?;
        Ok(Some((kind, back)))
    }

    /// Has these of a block, or all that counts in it, lie beside it again.
    async fn empty(
        &self,
        id: i64,
        links: &[WarmLink],
        wanted: Option<&HashSet<Uuid>>,
    ) -> Result<i64> {
        self.let_go(id).await?;
        let block = self.blocks(&[id]).await?;
        let block = block.into_iter().next().ok_or_else(Refusal::not_found)?;
        let mut its: HashSet<Uuid> = block
            .ids()
            .filter(|id| wanted.is_none_or(|all| all.contains(id)))
            .collect();
        for void in block.void.iter() {
            its.remove(void);
        }
        // Of one in which nothing counts any more the block goes, where all of it is wanted.
        if its.is_empty() && wanted.is_some() {
            return Ok(0);
        }
        let rows = block.by_link(links, &its)?;
        let its: Vec<Uuid> = its.into_iter().collect();
        let sql = "SELECT roka.cold_back($1, $2, $3, $4)";
        self.scalar_of::<i64>(sql, &[&id, &its, &rows, &self.now()])
            .await?;
        Ok(i64::try_from(its.len()).unwrap_or(i64::MAX))
    }
}

pub(crate) fn away_or_damaged(damaged: bool) -> Refusal {
    Refusal::new(503, if damaged { "old_damaged" } else { "old_away" }).passing()
}
