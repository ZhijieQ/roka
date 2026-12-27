//! Blocks in a cheaper place: many of a kind one behind the other in a pack, and at its end a table of where each begins. Whoever has the
//! pack reads it without the database: the table is JSON, and each block what it always is.

use std::collections::HashMap;

use anyhow::{Context as _, ensure};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio_postgres::Row;

use super::{
    aside, away_or_damaged,
    block::{Block, hex, of_hex},
    undone::Body,
};
use crate::{Action, Caller, Context, Reader, Result, Tx};

/// Fewer bytes than this are not worth a pack.
pub const LARGE: i64 = 16 << 20;
/// Every pack is read whole once in so many days.
const DAYS: i64 = 90;
const ENDS: &[u8; 8] = b"rokapack";
/// The last of a pack: how long the table before it is, and what it is.
const TAIL: u64 = 16;
/// Called so, whatever else is in the same place.
pub const PACK: &str = "pack-";
/// The table of the blocks: what is in it goes into a backup by itself, as all that is old does.
pub const BLOCKS: &str = "roka_cold.block";

/// Why nothing comes from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lacks {
    /// The place does not answer.
    Away,
    /// The place does, and what is asked for is not there.
    Missing,
}

/// The cheaper place, as far as packs are concerned.
pub trait Outside: Send + Sync {
    /// That it answers, and is the one it was.
    fn answers<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, anyhow::Result<()>>;
    /// Over the one that is there, if there is one, whole or not at all.
    fn put<'a>(&'a self, name: &'a str, bytes: Vec<u8>) -> BoxFuture<'a, anyhow::Result<()>>;
    /// So many bytes from there on; fewer where it ends before.
    fn part<'a>(
        &'a self,
        name: &'a str,
        from: u64,
        length: u64,
    ) -> BoxFuture<'a, std::result::Result<Vec<u8>, Lacks>>;
    fn size<'a>(&'a self, name: &'a str) -> BoxFuture<'a, std::result::Result<u64, Lacks>>;
    fn remove<'a>(&'a self, name: &'a str) -> BoxFuture<'a, anyhow::Result<()>>;
    /// All there are, each with its size.
    fn list(&self) -> BoxFuture<'_, anyhow::Result<Vec<(String, u64)>>>;
}

/// The place of packs, where there is one.
pub struct Packs(pub Box<dyn Outside>);

/// A block as it lies in a pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub id: i64,
    pub edition: i32,
    pub start: u64,
    pub length: u64,
    /// SHA-256, in hexadecimal.
    pub sum: String,
    /// Before it was pressed.
    size: usize,
    shapes: Json,
}

pub fn sum_of(bytes: &[u8]) -> Vec<u8> {
    roka_guard::print_of([bytes]).to_vec()
}

fn together(blocks: Vec<(i64, i32, Body)>) -> anyhow::Result<(Vec<u8>, Vec<Line>)> {
    let (mut all, mut lines) = (Vec::new(), Vec::new());
    for (id, edition, body) in blocks {
        lines.push(Line {
            id,
            edition,
            start: all.len() as u64,
            length: body.bytes.len() as u64,
            sum: hex(&body.sum),
            size: body.size,
            shapes: body.shapes,
        });
        all.extend(body.bytes);
    }
    let table = serde_json::to_vec(&lines)?;
    all.extend(&table);
    all.extend((table.len() as u64).to_le_bytes());
    all.extend(ENDS);
    Ok((all, lines))
}

/// Where the table of a pack of this size begins, and how long it is.
fn table_at(size: u64, tail: &[u8]) -> anyhow::Result<(u64, u64)> {
    let length = tail
        .strip_suffix(ENDS.as_slice())
        .context("it is no pack")?;
    let length = u64::from_le_bytes(length.try_into().context("it is no pack")?);
    let start = size.checked_sub(TAIL).and_then(|at| at.checked_sub(length));
    Ok((start.context("it is not whole")?, length))
}

/// The blocks of a pack, each as its table says it is; an error where one is not.
pub fn whole_pack(all: &[u8]) -> anyhow::Result<Vec<Line>> {
    let size = all.len() as u64;
    let part = |from: u64, length: u64| {
        let from = usize::try_from(from).ok()?;
        all.get(from..from.checked_add(usize::try_from(length).ok()?)?)
    };
    let tail = size.checked_sub(TAIL).and_then(|at| part(at, TAIL));
    let (start, length) = table_at(size, tail.context("it is no pack")?)?;
    let table = part(start, length).context("it is not whole")?;
    let lines: Vec<Line> = serde_json::from_slice(table)?;
    for one in &lines {
        let body = part(one.start, one.length).context("it is not whole")?;
        ensure!(
            hex(&sum_of(body)) == one.sum,
            "the block {} in it is not what it was",
            one.id
        );
    }
    Ok(lines)
}

impl Line {
    fn of(&self, all: &[u8]) -> Option<Vec<u8>> {
        let start = usize::try_from(self.start).ok()?;
        let end = start.checked_add(usize::try_from(self.length).ok()?)?;
        all.get(start..end).map(<[u8]>::to_vec)
    }
}

impl From<Lacks> for crate::Error {
    fn from(lacks: Lacks) -> Self {
        away_or_damaged(lacks == Lacks::Missing).into()
    }
}

impl Reader {
    /// The bytes of a block that lies in a pack: as the database says it is there, or as it was written there later, where the database was
    /// put back to an earlier day.
    pub(super) async fn lies_outside(&self, row: &Row) -> Result<Body> {
        let id: i64 = row.try_get("id")?;
        let (name, packed): (String, i32) = (row.try_get("pack")?, row.try_get("packed")?);
        let (start, length): (i64, i32) = (row.try_get("start")?, row.try_get("length")?);
        let said = Body::of(row, Vec::new())?;
        let Ok(packs) = self.context().shared::<Packs>() else {
            return Err(Lacks::Away.into());
        };
        let outside = &packs.0;
        let (start, length) = (start.unsigned_abs(), u64::from(length.unsigned_abs()));
        let bytes = outside.part(&name, start, length).await?;
        if sum_of(&bytes) == said.sum {
            return Ok(Body { bytes, ..said });
        }
        let all = outside.size(&name).await?;
        let tail = all.checked_sub(TAIL).ok_or(Lacks::Missing)?;
        let tail = outside.part(&name, tail, TAIL).await?;
        let wrong = |error: anyhow::Error| {
            tracing::error!(%error, pack = name, block = id, "a pack of what is old cannot be read");
            crate::Error::from(Lacks::Missing)
        };
        let (start, length) = table_at(all, &tail).map_err(wrong)?;
        let table = outside.part(&name, start, length).await?;
        let lines: Vec<Line> = serde_json::from_slice(&table).map_err(|e| wrong(e.into()))?;
        let its = lines.into_iter();
        let mut its = its.filter(|one| one.id == id && one.edition >= packed);
        let its = its
            .next()
            .context("the block is not in it")
            .map_err(wrong)?;
        let bytes = outside.part(&name, its.start, its.length).await?;
        Ok(Body {
            bytes,
            sum: of_hex(&its.sum).context("no sum").map_err(wrong)?,
            size: its.size,
            shapes: its.shapes,
        })
    }
}

/// How a round of it went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PacksWent {
    /// The place does not answer: what is in it stays, and so does what was to go.
    pub away: bool,
    pub written: i64,
    /// So many blocks lie only there from now on.
    pub blocks: i64,
    /// Those of which something is wrong since this round.
    pub wrong: Vec<String>,
}

const ROUND: &str = "roka.packs";

/// Of what a round was to do, that which did not come to anything: for the place, for one pack, or for the database.
enum Not {
    Place(anyhow::Error),
    Pack(anyhow::Error),
    Us(crate::Error),
}
impl From<crate::Error> for Not {
    fn from(error: crate::Error) -> Self {
        Self::Us(error)
    }
}
impl From<tokio_postgres::Error> for Not {
    fn from(error: tokio_postgres::Error) -> Self {
        Self::Us(error.into())
    }
}

struct Round<'a> {
    cx: &'a Context,
    outside: &'a dyn Outside,
}

/// Writes the packs that are to be written, and, where `begins` says how many bytes are worth one, new ones of the blocks that are in none; has what is there and in a backup lie
/// here no more; takes away those that are not needed; and once a day looks whether all are there.
pub async fn follow_packs(
    cx: &Context,
    begins: Option<i64>,
    goes_on: impl Fn() -> bool,
) -> Result<PacksWent> {
    let mut went = PacksWent::default();
    let has: bool = one(cx, "SELECT EXISTS (SELECT FROM roka_cold.pack)", &[]).await?;
    let Ok(packs) = cx.shared::<Packs>() else {
        went.away = has;
        return Ok(went);
    };
    if !has && begins.is_none() {
        return Ok(went);
    }
    let round = Round {
        cx,
        outside: &*packs.0,
    };
    let done = async {
        round.outside.answers(cx).await.map_err(Not::Place)?;
        round.writes(begins, &goes_on, &mut went).await?;
        round.lets_go(&goes_on, &mut went).await?;
        round.takes_away().await?;
        round.looks(&goes_on, &mut went).await
    };
    match done.await {
        Ok(()) => Ok(went),
        Err(Not::Us(error)) => Err(error),
        Err(Not::Place(error) | Not::Pack(error)) => {
            tracing::error!(
                error = format!("{error:#}"),
                "the second place does not take or give what is old"
            );
            went.away = true;
            Ok(went)
        }
    }
}

async fn one<V: for<'a> tokio_postgres::types::FromSql<'a>>(
    cx: &Context,
    sql: &str,
    with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> Result<V> {
    Ok(cx
        .write
        .get()
        .await?
        .query_one(sql, with)
        .await?
        .try_get(0)?)
}

impl Round<'_> {
    async fn does<V: for<'a> tokio_postgres::types::FromSql<'a> + Send>(
        &self,
        sql: &'static str,
        with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> std::result::Result<V, Not> {
        let work = |tx: Tx| async move {
            tx.has_the_turn(true).await?;
            tx.scalar_of(sql, with).await
        };
        let (who, action) = (Caller::system(ROUND), Action::new("old.packs"));
        Ok(self.cx.transaction(&who, &action, work).await?)
    }
    async fn rows(
        &self,
        sql: &str,
        with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> std::result::Result<Vec<Row>, Not> {
        let db = self.cx.write.get().await.map_err(crate::Error::from)?;
        Ok(db.query(sql, with).await?)
    }

    async fn writes(
        &self,
        begins: Option<i64>,
        goes_on: &impl Fn() -> bool,
        went: &mut PacksWent,
    ) -> std::result::Result<(), Not> {
        let mut but: Vec<String> = Vec::new();
        while goes_on() {
            let sql = "SELECT name FROM roka_cold.pack p WHERE (edition = 0 OR renews) AND unwanted_at IS NULL AND name <> ALL ($1) AND EXISTS (SELECT FROM roka_cold.block b WHERE b.pack = p.name) ORDER BY begun_at, name LIMIT 1";
            let next = self.rows(sql, &[&but]).await?;
            let next: Option<String> = match (next.first(), begins) {
                (Some(row), _) => Some(row.try_get(0)?),
                (None, Some(least)) => {
                    let sql = "SELECT roka.cold_pack_begin($1, $2)";
                    self.does(sql, &[&least, &self.cx.now()]).await?
                }
                (None, None) => None,
            };
            let Some(name) = next else { break };
            match self.write(&name).await {
                Ok(()) => went.written += 1,
                // One that cannot be written keeps back no other.
                Err(Not::Pack(error)) => {
                    tracing::error!(
                        error = format!("{error:#}"),
                        pack = name,
                        "a pack of what is old was not written"
                    );
                    but.push(name);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Writes one, new or over the one that is there: all its blocks are here until it was read back whole, and it is in a backup.
    async fn write(&self, name: &str) -> std::result::Result<(), Not> {
        self.back(name).await?;
        let sql = "SELECT id, edition, body, sum, size, shapes FROM roka_cold.block WHERE pack = $1 ORDER BY id";
        let mut blocks = Vec::new();
        for row in self.rows(sql, &[&name]).await? {
            let body: Option<Vec<u8>> = row.try_get("body")?;
            let bytes = body.context("a block of it is not here");
            let body = Body::of(&row, bytes.map_err(Not::Pack)?)?;
            blocks.push((row.try_get("id")?, row.try_get("edition")?, body));
        }
        let (all, lines) = together(blocks).map_err(Not::Pack)?;
        let (size, sum) = (all.len() as u64, sum_of(&all));
        self.outside.put(name, all).await.map_err(Not::Place)?;
        let read = self.whole(name, size).await?;
        let is_it = sum_of(&read) == sum && whole_pack(&read).is_ok_and(|its| its == lines);
        if !is_it {
            return Err(Not::Pack(anyhow::anyhow!(
                "what is read there is not what was written"
            )));
        }
        let ids: Vec<i64> = lines.iter().map(|one| one.id).collect();
        let editions: Vec<i32> = lines.iter().map(|one| one.edition).collect();
        let starts: Vec<i64> = lines.iter().map(|one| one.start.cast_signed()).collect();
        let lengths = lines.iter().map(|one| i32::try_from(one.length));
        let lengths: Vec<i32> = lengths
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| Not::Pack(e.into()))?;
        let sql = "SELECT roka.cold_pack_written($1, $2, $3, $4, $5, $6, $7, $8) IS NULL";
        let now = self.cx.now();
        let with: [&(dyn tokio_postgres::types::ToSql + Sync); 8] = [
            &name,
            &size.cast_signed(),
            &sum,
            &ids,
            &editions,
            &starts,
            &lengths,
            &now,
        ];
        self.does::<bool>(sql, &with).await.map(drop)
    }

    /// Has the blocks of a pack that lie only there lie here too.
    async fn back(&self, name: &str) -> std::result::Result<(), Not> {
        let sql = "SELECT b.id, b.edition, p.size FROM roka_cold.block b JOIN roka_cold.pack p ON p.name = b.pack WHERE b.pack = $1 AND b.body IS NULL";
        let rows = self.rows(sql, &[&name]).await?;
        let Some(first) = rows.first() else {
            return Ok(());
        };
        let size: i64 = first.try_get(2)?;
        let all = self.whole(name, size.unsigned_abs()).await?;
        let lines = whole_pack(&all).map_err(Not::Pack)?;
        let lines: HashMap<i64, &Line> = lines.iter().map(|one| (one.id, one)).collect();
        let (mut ids, mut editions, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
        let (mut shapes, mut bodies): (Vec<&Json>, Vec<Vec<u8>>) = (Vec::new(), Vec::new());
        for row in &rows {
            let (id, edition): (i64, i32) = (row.try_get(0)?, row.try_get(1)?);
            let its = lines.get(&id).filter(|one| one.edition >= edition);
            let its = its.and_then(|one| Some((one, one.of(&all)?)));
            let its = its.context("a block of it is not as it is said to be");
            let (its, body) = its.map_err(Not::Pack)?;
            ids.push(id);
            editions.push(its.edition);
            sizes.push(i32::try_from(its.size).map_err(|e| Not::Pack(e.into()))?);
            shapes.push(&its.shapes);
            bodies.push(body);
        }
        let sql = "SELECT roka.cold_pack_back($1, $2, $3, $4, $5, $6) IS NULL";
        self.does::<bool>(sql, &[&name, &ids, &editions, &sizes, &shapes, &bodies])
            .await
            .map(drop)
    }

    async fn whole(&self, name: &str, size: u64) -> std::result::Result<Vec<u8>, Not> {
        let all = self.outside.part(name, 0, size.max(1)).await;
        all.map_err(|lacks| match lacks {
            Lacks::Away => Not::Place(anyhow::anyhow!("it does not answer")),
            Lacks::Missing => Not::Pack(anyhow::anyhow!("it is not there")),
        })
    }

    async fn lets_go(
        &self,
        goes_on: &impl Fn() -> bool,
        went: &mut PacksWent,
    ) -> std::result::Result<(), Not> {
        let sql = "SELECT name, size FROM roka_cold.pack p WHERE carried = sum AND NOT renews AND wrong IS NULL AND EXISTS (SELECT FROM roka_cold.block b WHERE b.pack = p.name AND b.body IS NOT NULL) ORDER BY begun_at";
        for row in self.rows(sql, &[]).await? {
            if !goes_on() {
                break;
            }
            let (name, size): (String, i64) = (row.try_get(0)?, row.try_get(1)?);
            match self.outside.size(&name).await {
                Ok(there) if there == size.unsigned_abs() => {
                    let sql = "SELECT roka.cold_pack_goes($1)";
                    went.blocks += self.does::<i64>(sql, &[&name]).await?;
                }
                Ok(_) => self.says(&name, None, Some("damaged"), went).await?,
                Err(Lacks::Missing) => self.says(&name, None, Some("missing"), went).await?,
                Err(Lacks::Away) => {
                    return Err(Not::Place(anyhow::anyhow!("it does not answer")));
                }
            }
        }
        Ok(())
    }

    /// Takes away those of which it is written down that nothing in them is needed: once no backup has them any more and some time has gone by, for
    /// a dump that nobody told of may need them; at once where something in them is of somebody who left.
    async fn takes_away(&self) -> std::result::Result<(), Not> {
        let sql = "SELECT roka.cold_packs_unwanted($1) IS NULL";
        self.does::<bool>(sql, &[&self.cx.now()]).await?;
        let sql = "SELECT name FROM roka_cold.pack WHERE unwanted_at IS NOT NULL AND (clears OR edition = 0 OR NOT in_copies AND unwanted_at < $1::timestamptz - interval '90 days')";
        for row in self.rows(sql, &[&self.cx.now()]).await? {
            let name: String = row.try_get(0)?;
            self.outside.remove(&name).await.map_err(Not::Place)?;
            let sql = "SELECT roka.cold_pack_gone($1) IS NULL";
            self.does::<bool>(sql, &[&name]).await?;
        }
        Ok(())
    }

    async fn says(
        &self,
        name: &str,
        is: Option<(u64, Vec<u8>)>,
        wrong: Option<&str>,
        went: &mut PacksWent,
    ) -> std::result::Result<(), Not> {
        let size = is.as_ref().map(|(size, _)| size.cast_signed());
        let sum = is.map(|(_, sum)| sum);
        let now = self.cx.now();
        let sql = "SELECT roka.cold_pack_seen($1, $2, $3, $4, $5)";
        if self
            .does::<bool>(sql, &[&name, &size, &sum, &wrong, &now])
            .await?
        {
            tracing::error!(pack = name, wrong, "a pack of what is old is not as it was");
            went.wrong.push(name.to_owned());
        }
        Ok(())
    }

    /// Once a day: whether each is there and as large as it was; and of some, that all of it is what it was.
    async fn looks(
        &self,
        goes_on: &impl Fn() -> bool,
        went: &mut PacksWent,
    ) -> std::result::Result<(), Not> {
        let sql = "SELECT EXISTS (SELECT FROM roka.old_state WHERE packs_looked_at > $1::timestamptz - interval '20 hours')";
        if one(self.cx, sql, &[&self.cx.now()]).await? {
            return Ok(());
        }
        let there = self.outside.list().await.map_err(Not::Place)?;
        let there: HashMap<String, u64> = there.into_iter().collect();
        let sql = "SELECT name, size, sum, wrong IS NOT NULL AS wrong FROM roka_cold.pack WHERE edition > 0 AND unwanted_at IS NULL ORDER BY proven_at, name";
        let all = self.rows(sql, &[]).await?;
        let proves = all.len().div_ceil(usize::try_from(DAYS).unwrap_or(1));
        for (nth, row) in all.iter().enumerate() {
            let (name, size): (String, i64) = (row.try_get(0)?, row.try_get(1)?);
            let (sum, wrong): (Vec<u8>, bool) = (row.try_get(2)?, row.try_get(3)?);
            // A listing may be of a moment ago: what is not in it is asked for by itself.
            let is_there = match there.get(&name) {
                Some(there) => Some(*there),
                None => match self.outside.size(&name).await {
                    Ok(there) => Some(there),
                    Err(Lacks::Missing) => None,
                    Err(Lacks::Away) => {
                        return Err(Not::Place(anyhow::anyhow!("it does not answer")));
                    }
                },
            };
            let Some(is_there) = is_there else {
                self.says(&name, None, Some("missing"), went).await?;
                continue;
            };
            if is_there != size.unsigned_abs() || wrong || (nth < proves && goes_on()) {
                self.proves(&name, is_there, &sum, went).await?;
            }
        }
        let known = "SELECT name FROM roka_cold.pack";
        let known = self.rows(known, &[]).await?;
        let known = known.iter().map(|row| row.try_get(0));
        let known: std::collections::HashSet<String> =
            known.collect::<std::result::Result<_, _>>()?;
        let unknown = there.keys().filter(|name| !known.contains(*name)).count();
        let db = self.cx.write.get().await.map_err(crate::Error::from)?;
        let sql = "UPDATE roka.old_state SET packs_looked_at = $1, packs_unknown = $2";
        let unknown = i64::try_from(unknown).unwrap_or(i64::MAX);
        db.execute(sql, &[&self.cx.now(), &unknown]).await?;
        Ok(())
    }

    /// Reads one whole. Where the database was put back to an earlier day it may have been written later than is said here, and is as good.
    async fn proves(
        &self,
        name: &str,
        size: u64,
        sum: &[u8],
        went: &mut PacksWent,
    ) -> std::result::Result<(), Not> {
        let all = match self.whole(name, size).await {
            Err(Not::Pack(_)) => return self.says(name, None, Some("missing"), went).await,
            all => all?,
        };
        let is = sum_of(&all);
        match is == sum || self.has_all(name, &all).await? {
            true => self.says(name, Some((size, is)), None, went).await,
            false => self.says(name, None, Some("damaged"), went).await,
        }
    }
    /// Whether every block that lies only in this pack is in these bytes, as it was or as it became later.
    async fn has_all(&self, name: &str, bytes: &[u8]) -> std::result::Result<bool, Not> {
        let Ok(lines) = whole_pack(bytes) else {
            return Ok(false);
        };
        let sql = "SELECT id, packed FROM roka_cold.block WHERE pack = $1 AND body IS NULL";
        for row in self.rows(sql, &[&name]).await? {
            let (id, packed): (i64, i32) = (row.try_get(0)?, row.try_get(1)?);
            if !lines
                .iter()
                .any(|one| one.id == id && one.edition >= packed)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// How it stands with packs.
#[derive(crate::Record, Clone, Copy, Debug)]
pub struct PacksStand {
    pub packs: i64,
    pub size: i64,
    /// Something is wrong with so many.
    pub wrong: i64,
    /// So many there are not written down here.
    pub unknown: i64,
    /// So many blocks are another here than there, for somebody left.
    pub clears: i64,
    pub away: bool,
    /// A backup has had all the packs there were, once.
    pub copied: bool,
}
impl Reader {
    #[doc(hidden)]
    pub async fn packs_stand(&self) -> Result<PacksStand> {
        let sql = "SELECT (SELECT count(*) FROM roka_cold.pack WHERE edition > 0 AND unwanted_at IS NULL) AS packs, (SELECT coalesce(sum(size), 0)::bigint FROM roka_cold.pack WHERE unwanted_at IS NULL) AS size,
              (SELECT count(*) FROM roka_cold.pack WHERE wrong IS NOT NULL) AS wrong, packs_unknown AS unknown,
              (SELECT count(*) FROM roka_cold.block b JOIN roka_cold.pack p ON p.name = b.pack WHERE p.clears AND b.packed IS DISTINCT FROM b.edition) AS clears,
              packs_away AS away, copied_at IS NOT NULL AS copied FROM roka.old_state";
        let row = self.maybe_of(sql, &[]).await?;
        Ok(row.context("nothing is known of what is old")?)
    }
}

/// A pack as it is written down, for what works beside the program on its database, such as backups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackKept {
    pub name: String,
    pub size: u64,
    pub sum: Vec<u8>,
}

/// The packs that are there and needed, in a database; none in one without the tables.
pub async fn packs_kept(db: &tokio_postgres::Client, wrong: bool) -> anyhow::Result<Vec<PackKept>> {
    let there = "SELECT to_regclass('roka_cold.pack') IS NOT NULL";
    if !db.query_one(there, &[]).await?.try_get::<_, bool>(0)? {
        return Ok(Vec::new());
    }
    let sql = "SELECT name, size, sum FROM roka_cold.pack WHERE edition > 0 AND unwanted_at IS NULL AND (wrong IS NOT NULL OR NOT $1) ORDER BY name";
    let rows = db.query(sql, &[&wrong]).await?;
    let each = rows.iter().map(|row| {
        Ok(PackKept {
            name: row.try_get(0)?,
            size: row.try_get::<_, i64>(1)?.unsigned_abs(),
            sum: row.try_get(2)?,
        })
    });
    each.collect()
}

/// All of one as it is there now, whole.
pub async fn pack_there(cx: &Context, name: &str) -> anyhow::Result<Vec<u8>> {
    let packs = cx.shared::<Packs>().map_err(crate::Error::into_anyhow)?;
    let lacks = |lacks| anyhow::anyhow!("the second place: {lacks:?}");
    let size = packs.0.size(name).await.map_err(lacks)?;
    let all = packs.0.part(name, 0, size.max(1)).await.map_err(lacks)?;
    whole_pack(&all)?;
    Ok(all)
}

/// What a whole backup has of them, by name and sum: that here goes with the next round.
pub async fn packs_carried(cx: &Context, all: &[(String, Vec<u8>)]) -> anyhow::Result<()> {
    let (names, sums): (Vec<&str>, Vec<&[u8]>) =
        all.iter().map(|(a, b)| (a.as_str(), b.as_slice())).unzip();
    let sql = "SELECT roka.cold_packs_carried($1, $2, $3)";
    let db = cx.write.get().await?;
    db.query_one(sql, &[&names, &sums, &cx.now()]).await?;
    Ok(())
}
/// These are in the backups that are kept, and no others.
pub async fn packs_in_copies(cx: &Context, names: &[String]) -> anyhow::Result<()> {
    let db = cx.write.get().await?;
    let sql = "SELECT roka.cold_packs_in_copies($1)";
    db.query_one(sql, &[&names]).await?;
    Ok(())
}

/// Puts one that is wrong there right by a copy of it, where the copy has all that is needed of it.
pub async fn mend_pack(cx: &Context, name: &str, bytes: Vec<u8>) -> Result<bool> {
    let packs = cx.shared::<Packs>()?;
    let round = Round {
        cx,
        outside: &*packs.0,
    };
    let (size, sum) = (bytes.len() as u64, sum_of(&bytes));
    let mut went = PacksWent::default();
    let done = async {
        round.outside.answers(cx).await.map_err(Not::Place)?;
        if !round.has_all(name, &bytes).await? {
            return Ok(false);
        }
        round.outside.put(name, bytes).await.map_err(Not::Place)?;
        round.proves(name, size, &sum, &mut went).await?;
        let sql = "SELECT EXISTS (SELECT FROM roka_cold.pack WHERE name = $1 AND wrong IS NULL)";
        Ok(one(cx, sql, &[&name]).await?)
    };
    match done.await {
        Ok(is_right) => Ok(is_right),
        Err(Not::Us(error)) => Err(error),
        Err(Not::Place(error) | Not::Pack(error)) => Err(error.into()),
    }
}

/// Puts what is in a pack into the database, as its owner: where a backup is put back and there is no second place. How many blocks.
pub async fn unpack_into(
    db: &tokio_postgres::Client,
    name: &str,
    bytes: &[u8],
) -> anyhow::Result<u64> {
    db.batch_execute("SET roka.old = 'migrates'").await?;
    let mut n = 0;
    for one in whole_pack(bytes)? {
        let body = one.of(bytes).context("it is not whole")?;
        let size = i32::try_from(one.size)?;
        let sql = "UPDATE roka_cold.block SET body = $2, sum = $3, size = $4, shapes = $5, edition = $6, packed = NULL, pack = NULL WHERE id = $1 AND pack = $7 AND body IS NULL";
        let sum = sum_of(&body);
        n += db
            .execute(
                sql,
                &[
                    &one.id,
                    &body,
                    &sum,
                    &size,
                    &one.shapes,
                    &one.edition,
                    &name,
                ],
            )
            .await?;
    }
    Ok(n)
}
/// Says that nothing lies in packs: once all that did was put into the database. How many blocks lie in none and not here either.
pub async fn no_packs(db: &tokio_postgres::Client) -> anyhow::Result<i64> {
    let sql = "SELECT count(*) FROM roka_cold.block WHERE body IS NULL";
    let left: i64 = db.query_one(sql, &[]).await?.try_get(0)?;
    if left == 0 {
        db.batch_execute("SET roka.old = 'migrates'; UPDATE roka_cold.block SET pack = NULL, start = NULL, length = NULL, packed = NULL WHERE pack IS NOT NULL; DELETE FROM roka_cold.pack")
            .await?;
    }
    Ok(left)
}

/// Undoes some of the blocks that lie in a database, taken by chance: what is wrong with them.
pub async fn try_blocks(db: &tokio_postgres::Client, most: i64) -> anyhow::Result<Vec<String>> {
    let there = "SELECT to_regclass('roka_cold.block') IS NOT NULL";
    if !db.query_one(there, &[]).await?.try_get::<_, bool>(0)? {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, rows, size, sum, body FROM roka_cold.block WHERE body IS NOT NULL ORDER BY random() LIMIT $1";
    let mut wrong = Vec::new();
    for row in db.query(sql, &[&most]).await? {
        let (id, rows, size): (i64, i32, i32) = (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        let (sum, body): (Vec<u8>, Vec<u8>) = (row.try_get(3)?, row.try_get(4)?);
        let undone = aside(move || Block::undo(&body, &sum, usize::try_from(size)?));
        match undone.await {
            Ok(block) if i32::try_from(block.rows()).ok() == Some(rows) => {}
            Ok(block) => wrong.push(format!(
                "the block {id} had {rows} rows and has {}",
                block.rows()
            )),
            Err(error) => wrong.push(format!("the block {id}: {error}")),
        }
    }
    Ok(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn some() -> (Vec<u8>, Vec<Line>) {
        let one = |id: i64, bytes: &[u8]| {
            let body = Body {
                bytes: bytes.to_vec(),
                sum: sum_of(bytes),
                size: 9,
                shapes: json!({"shop.orders": 1}),
            };
            (id, 1, body)
        };
        together(vec![one(3, b"first"), one(4, b"the second")]).unwrap()
    }

    #[test]
    fn a_pack_tells_by_itself_what_is_in_it() {
        let (all, lines) = some();
        assert_eq!(whole_pack(&all).unwrap(), lines);
        assert_eq!(lines[1].of(&all).unwrap(), b"the second");
    }

    #[test]
    fn one_that_is_spoiled_or_broken_off_is_none() {
        let (all, _) = some();
        for at in 0..all.len() {
            assert!(whole_pack(&all[..at]).is_err(), "{at}");
        }
        let mut spoiled = all;
        spoiled[7] ^= 1;
        assert!(whole_pack(&spoiled).is_err());
    }
}
