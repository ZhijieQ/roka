//! The bytes of what old records have can lie in a second place, a cheaper one: they go there once the record is so old that it is pressed,
//! and come back once it is worked with again.
//! One goes at a time: written there, read again whole, and only a round later taken away here.

use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use bytes::Bytes;
use futures_util::TryStreamExt;
use jiff::Timestamp;
use roka_core::{Context, Refusal, Result, WarmLink, hot_side, warm_side};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Coming, Files, Place, small};

/// Lies in the second place once something did: where it is missing though files are there, that is not the disk it was.
const MARK: &str = "roka-cold";
/// Asked of the database in one go.
const TOGETHER: i64 = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    There,
    Back,
}

/// How a round of it went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Went {
    pub there: i64,
    pub back: i64,
    /// The second place does not answer, or takes nothing: what is in it stays, and so does what was to go.
    pub away: bool,
}

/// How it stands with the second place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stands {
    pub is_set: bool,
    /// So many are read from it.
    pub there: i64,
}

pub(crate) fn away() -> Refusal {
    Refusal::new(503, "file_away").again_in(crate::TRY_AGAIN)
}

impl Files {
    /// The second place: for the files of what is old.
    pub fn set_cold(&mut self, at: &str) -> anyhow::Result<()> {
        let cold = Place::open_later(at)?;
        anyhow::ensure!(
            !cold.meets(&self.place),
            "the files of what is old would be kept where all are: give them a place of their own"
        );
        self.cold = Some(cold);
        Ok(())
    }
    /// Where they were before they were copied to where they are ([`crate::moving`]), until that is cleared: what goes, goes there too,
    /// and what is not found is looked for there.
    pub fn set_was(&mut self, all: Option<&str>, cold: Option<&str>) -> anyhow::Result<()> {
        self.was = all.map(Place::open_later).transpose()?;
        self.cold_was = cold.map(Place::open_later).transpose()?;
        Ok(())
    }
    /// The places set so, each by the setting of the one that was put in its stead.
    pub fn before(&self) -> impl Iterator<Item = (&'static str, &Place)> {
        let both = [("APP_FILES", &self.was), ("APP_FILES_COLD", &self.cold_was)];
        both.into_iter()
            .filter_map(|(name, place)| Some((name, place.as_ref()?)))
    }
    pub fn cold(&self) -> Option<&Place> {
        self.cold.as_ref()
    }

    /// The bytes of one, from where it is; `part`: from and to, both in it. Where the database was put back to an earlier day it may
    /// be in the other place than is said.
    pub(crate) async fn coming(
        &self,
        name: &str,
        is_cold: bool,
        part: Option<(u64, u64)>,
    ) -> Result<Coming> {
        let get = async |place: &Place| match part {
            Some((from, to)) => place.get_part(name, from, to).await,
            None => place.get(name).await,
        };
        let all = [Some(&self.place), self.was.as_ref()];
        let cold = [self.cold.as_ref(), self.cold_was.as_ref()];
        let places = if is_cold { [cold, all] } else { [all, cold] };
        let mut first = None;
        for place in places.into_iter().flatten().flatten() {
            match get(place).await {
                Ok(coming) => {
                    if let Some(error) = first {
                        let place = place.called();
                        tracing::warn!(%error, file = name, place, "a file is read from where it is not said to be");
                    }
                    return Ok(coming);
                }
                Err(error) => first = first.or(Some(format!("{error:#}"))),
            }
        }
        let error = first.unwrap_or_default();
        let mut gone = !is_cold || self.cold.is_some();
        for place in places.into_iter().flatten().flatten() {
            gone = gone && place.has_lost(name).await;
        }
        if gone {
            return Err(anyhow::anyhow!("files: {name} is lost: {error}").into());
        }
        tracing::error!(
            error,
            file = name,
            "the place this file is in does not answer"
        );
        Err(away().into())
    }
}

/// How many are in the second place, and whether there is one.
pub async fn stands(cx: &Context) -> Result<Stands> {
    let files: Arc<Files> = cx.shared()?;
    let sql = "SELECT count(*) FROM roka_files.file WHERE cold IN ('comes', 'there')";
    let db = cx.write.get().await?;
    Ok(Stands {
        is_set: files.cold.is_some(),
        there: db.query_one(sql, &[]).await?.try_get(0)?,
    })
}

/// Which records of a table are not old: those beside it, and in blocks, are.
fn hot(table: &str) -> String {
    format!(
        "EXISTS (SELECT FROM {} AS h WHERE h.id = f.record_id)",
        hot_side(table)
    )
}

/// Of a row that was put aside, `its`, that it is ripe: that what it belongs to was done with before this.
fn is_ripe(links: &[WarmLink], one: &WarmLink, its: &str, before: Timestamp) -> Option<String> {
    if let Some(moment) = &one.moment {
        return Some(format!("{its}.{moment} < '{before}'"));
    }
    let up = links
        .iter()
        .find(|up| up.kind == one.kind && Some(up.nth) == one.under)?;
    let (above, via) = (format!("{its}u"), one.via.as_ref()?);
    let ripe = is_ripe(links, up, &above, before)?;
    let beside = warm_side(&up.table);
    Some(format!(
        "EXISTS (SELECT FROM {beside} AS {above} WHERE {above}.id = {its}.{via} AND {ripe})"
    ))
}

/// Has the files follow their records: those of records that are not old come back, and those of records of these kinds that were done with
/// before then go; for as long as there is time.
pub async fn follow(
    cx: &Context,
    ripe: &BTreeMap<&'static str, Timestamp>,
    until: Instant,
) -> Result<Went> {
    let goes = !ripe.is_empty();
    let files: Arc<Files> = cx.shared()?;
    let mut went = Went::default();
    let Some(cold) = &files.cold else {
        return Ok(went);
    };
    let some_there = some_there(cx).await?;
    let compared = files.compared.load(Ordering::Relaxed);
    if !some_there && !goes && compared {
        return Ok(went);
    }
    if let Err(error) = is_that(cold, some_there).await {
        tracing::error!(
            error = format!("{error:#}"),
            "the second place of files is away"
        );
        went.away = true;
        return Ok(went);
    }
    let links = cx.kinds.warm_links();
    let (mut is_hot, mut is_ripe_now) = (Vec::new(), Vec::new());
    for kind in cx.kinds.all().filter(|kind| !kind.shown_only) {
        is_hot.push(format!(
            "(f.kind = '{}' AND {})",
            kind.name,
            hot(kind.table)
        ));
        let its = links.iter().find(|link| {
            let among = link.among.as_deref().and_then(|among| among.get(1));
            link.table == kind.table && among.is_none_or(|among| among == kind.name)
        });
        let Some(its) = its else { continue };
        let Some(before) = ripe.get(its.kind.as_str()) else {
            continue;
        };
        let beside = warm_side(kind.table);
        let db = cx.write.get().await?;
        let there = "SELECT to_regclass($1) IS NOT NULL";
        if !db
            .query_one(there, &[&beside])
            .await?
            .try_get::<_, bool>(0)?
        {
            continue;
        }
        let Some(ripe) = is_ripe(&links, its, "w", *before) else {
            continue;
        };
        // One that is in neither lies in a block.
        is_ripe_now.push(format!(
            "(f.kind = '{}' AND NOT {} AND NOT EXISTS (SELECT FROM {beside} AS w WHERE w.id = f.record_id AND NOT ({ripe})))",
            kind.name,
            hot(kind.table)
        ));
    }
    let any = |all: Vec<String>| match all.is_empty() {
        true => "false".to_owned(),
        false => all.join(" OR "),
    };
    let (is_hot, is_ripe_now) = (any(is_hot), any(is_ripe_now));
    let mover = Mover {
        cx,
        files: &files,
        cold,
    };
    let done = async {
        if !compared {
            mover.compare().await?;
            files.compared.store(true, Ordering::Relaxed);
        }
        mover.finish(&is_hot, until).await?;
        went.back = mover.each(Goes::Back, &is_hot, until).await?;
        if goes {
            went.there = mover.each(Goes::There, &is_ripe_now, until).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    if let Err(error) = done.await {
        let error = roka_core::Error::from(error);
        if error.is_database_away() {
            return Err(error);
        }
        tracing::error!(%error, "a file of what is old was not moved");
        went.away = true;
    }
    Ok(went)
}

/// Says of a place that it is the second one, before anything is put there.
pub async fn mark(cold: &Place) -> anyhow::Result<()> {
    cold.put(MARK, crate::whole(b"files of what is old\n".to_vec()))
        .await
}

/// Whether anything was ever put there: files, or packs of what is pressed.
pub(crate) async fn some_there(cx: &Context) -> anyhow::Result<bool> {
    let sql = "SELECT EXISTS (SELECT FROM roka_files.file WHERE cold IN ('comes', 'there')) OR EXISTS (SELECT FROM roka_cold.pack WHERE edition > 0)";
    Ok(cx
        .write
        .get()
        .await?
        .query_one(sql, &[])
        .await?
        .try_get(0)?)
}
pub(crate) async fn is_marked(cold: &Place) -> bool {
    matches!(cold.size(MARK).await, Ok(Some(_)))
}

/// That it is there, and the one it was.
pub(crate) async fn is_that(cold: &Place, some_there: bool) -> anyhow::Result<()> {
    let marked = cold.size(MARK).await?.is_some();
    if some_there {
        anyhow::ensure!(
            marked,
            "it is not the place the files were put to: is its disk there?"
        );
    } else if !marked {
        anyhow::ensure!(cold.is_there(), "it is not there");
        mark(cold).await?;
    }
    Ok(())
}

fn whole_as(row: &tokio_postgres::Row) -> anyhow::Result<(Uuid, (u64, bool))> {
    let size: i64 = row.try_get(1)?;
    Ok((row.try_get(0)?, (size.unsigned_abs(), row.try_get(2)?)))
}

async fn is_whole(place: &Place, id: Uuid, (size, has_small): (u64, bool)) -> anyhow::Result<bool> {
    Ok(place.size(&id.to_string()).await? == Some(size)
        && (!has_small || place.size(&small(id)).await?.is_some()))
}

struct Mover<'a> {
    cx: &'a Context,
    files: &'a Files,
    cold: &'a Place,
}

impl Mover<'_> {
    /// The database may have been put back to an earlier day and the files not: what is said of each is put right.
    async fn compare(&self) -> anyhow::Result<()> {
        let there = self.cold.list("").await?;
        let there: HashSet<Uuid> = there
            .iter()
            .filter_map(|(name, _)| name.parse().ok())
            .collect();
        let ids: Vec<Uuid> = there.iter().copied().collect();
        let here = "SELECT id, size, small IS NOT NULL FROM roka_files.file WHERE id = ANY ($1) AND cold IS NULL AND size IS NOT NULL AND NOT goes AND emptied_at IS NULL";
        for some in ids.chunks(1000) {
            for row in self.cx.write.get().await?.query(here, &[&some]).await? {
                let (id, one) = whole_as(&row)?;
                if !is_whole(&self.files.place, id, one).await?
                    && is_whole(self.cold, id, one).await?
                {
                    self.says(id, None, Some("there")).await?;
                }
            }
        }
        let gone = "SELECT id, size, small IS NOT NULL FROM roka_files.file WHERE cold = 'there' AND NOT goes AND emptied_at IS NULL";
        for row in self.cx.write.get().await?.query(gone, &[]).await? {
            let (id, one) = whole_as(&row)?;
            if !there.contains(&id) && is_whole(&self.files.place, id, one).await? {
                self.says(id, Some("there"), None).await?;
            }
        }
        Ok(())
    }

    /// Takes away the ones that are there twice, once the others can still be read: those of the rounds before.
    async fn finish(&self, is_hot: &str, until: Instant) -> anyhow::Result<()> {
        let sql = "SELECT id, size, small IS NOT NULL, cold = 'comes' FROM roka_files.file WHERE cold IN ('comes', 'leaves') AND emptied_at IS NULL ORDER BY id";
        let all = self.cx.write.get().await?.query(sql, &[]).await?;
        for row in all {
            if Instant::now() >= until {
                return Ok(());
            }
            let (id, size): (Uuid, i64) = (row.try_get(0)?, row.try_get(1)?);
            let (has_small, comes): (bool, bool) = (row.try_get(2)?, row.try_get(3)?);
            if comes && self.is_hot(id, is_hot).await? {
                self.says(id, Some("comes"), Some("leaves")).await?;
                continue;
            }
            let (kept, other) = match comes {
                true => (self.cold, &self.files.place),
                false => (&self.files.place, self.cold),
            };
            let (was, is, before) = match comes {
                true => ("comes", Some("there"), None),
                false => ("leaves", None, Some("there")),
            };
            let one = (size.unsigned_abs(), has_small);
            if !is_whole(kept, id, one).await? {
                tracing::error!(file = %id, "a file that was moved is not whole there any more");
                if is_whole(other, id, one).await? {
                    self.says(id, Some(was), before).await?;
                }
                continue;
            }
            other.remove(&small(id)).await?;
            other.remove(&id.to_string()).await?;
            self.says(id, Some(was), is).await?;
        }
        Ok(())
    }

    async fn is_hot(&self, id: Uuid, is_hot: &str) -> anyhow::Result<bool> {
        let sql = format!(
            "SELECT EXISTS (SELECT FROM roka_files.file AS f WHERE f.id = $1 AND ({is_hot}))"
        );
        Ok(self
            .cx
            .write
            .get()
            .await?
            .query_one(&sql, &[&id])
            .await?
            .try_get(0)?)
    }

    async fn says(&self, id: Uuid, was: Option<&str>, is: Option<&str>) -> anyhow::Result<bool> {
        let sql = "UPDATE roka_files.file SET cold = $3 WHERE id = $1 AND cold IS NOT DISTINCT FROM $2 AND NOT goes AND emptied_at IS NULL";
        let db = self.cx.write.get().await?;
        Ok(db.execute(sql, &[&id, &was, &is]).await? == 1)
    }

    async fn each(&self, goes: Goes, which: &str, until: Instant) -> anyhow::Result<i64> {
        let which = match goes {
            Goes::There => format!("f.cold IS NULL AND f.record_id IS NOT NULL AND ({which})"),
            Goes::Back => format!("f.cold = 'there' AND ({which})"),
        };
        let sql = format!(
            "SELECT f.id, f.size, f.small IS NOT NULL FROM roka_files.file AS f WHERE {which} AND f.size IS NOT NULL AND NOT f.goes AND f.emptied_at IS NULL AND ($1::uuid IS NULL OR f.id > $1) ORDER BY f.id LIMIT {TOGETHER}"
        );
        let (mut moved, mut failed, mut after) = (0, 0, None::<Uuid>);
        loop {
            let some = self.cx.write.get().await?.query(&sql, &[&after]).await?;
            if some.is_empty() {
                return Ok(moved);
            }
            for row in some {
                if Instant::now() >= until {
                    return Ok(moved);
                }
                let (id, size, has_small): (Uuid, i64, bool) =
                    (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
                after = Some(id);
                match self.one(goes, id, (size.unsigned_abs(), has_small)).await {
                    Ok(is_moved) => moved += i64::from(is_moved),
                    // One that cannot keeps back no other; where none can, it is the place.
                    Err(error) if failed < 2 => {
                        failed += 1;
                        tracing::error!(error = format!("{error:#}"), file = %id, "a file of what is old was not moved");
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

impl Mover<'_> {
    async fn one(
        &self,
        goes: Goes,
        id: Uuid,
        (size, has_small): (u64, bool),
    ) -> anyhow::Result<bool> {
        let (from, to, was, is) = match goes {
            Goes::There => (&self.files.place, self.cold, None, "comes"),
            Goes::Back => (self.cold, &self.files.place, Some("there"), "leaves"),
        };
        if has_small {
            copy(from, to, &small(id), None).await?;
        }
        copy(from, to, &id.to_string(), Some(size)).await?;
        if self.says(id, was, Some(is)).await? {
            return Ok(true);
        }
        let still = "SELECT EXISTS (SELECT FROM roka_files.file WHERE id = $1 AND NOT goes AND emptied_at IS NULL)";
        let db = self.cx.write.get().await?;
        if db.query_one(still, &[&id]).await?.try_get(0)? {
            return Ok(false); // Another round has seen to it.
        }
        drop(db);
        // Somebody took it away meanwhile.
        to.remove(&small(id)).await?;
        to.remove(&id.to_string()).await?;
        Ok(false)
    }
}

/// Writes one there, and reads it again whole: it is what it was.
pub(crate) async fn copy(
    from: &Place,
    to: &Place,
    name: &str,
    size: Option<u64>,
) -> anyhow::Result<()> {
    let mut read = Print::default();
    let sent = from.get(name).await?.map_err(anyhow::Error::from);
    to.put(name, Box::pin(sent.inspect_ok(|some| read.add(some))))
        .await?;
    let (read, again) = (read.done(), print(to, name).await?);
    if read != again || size.is_some_and(|size| size != read.0) {
        to.remove(name).await?;
        anyhow::bail!("the file {name} is not the same where it was put");
    }
    Ok(())
}

/// How long what is there is, and its sum.
pub(crate) async fn print(place: &Place, name: &str) -> anyhow::Result<(u64, Vec<u8>)> {
    let mut all = Print::default();
    let mut coming = place.get(name).await?;
    while let Some(some) = coming.try_next().await? {
        all.add(&some);
    }
    Ok(all.done())
}

#[derive(Default)]
struct Print(u64, Sha256);
impl Print {
    fn add(&mut self, some: &Bytes) {
        self.0 += some.len() as u64;
        self.1.update(some);
    }
    fn done(self) -> (u64, Vec<u8>) {
        (self.0, self.1.finalize().to_vec())
    }
}
