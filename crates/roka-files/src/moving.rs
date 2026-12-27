//! All that lies in one place files are kept in goes to another, while the system goes on: each is copied, read there again whole and
//! noted. The next run sees to what came, changed or went since, the last one while nothing is kept anew; then the other place is
//! the one that is set. Nothing goes from the first before somebody has it cleared.

use std::{
    collections::{BTreeMap, HashMap},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt, stream};
use roka_database::Client;
use uuid::Uuid;

use crate::{
    Place,
    cold::{copy as copy_one, print},
    place::Lies,
};

/// Lies in the place all goes to, with which move it is.
const MARK: &str = "roka-moved";
const AT_ONCE: usize = 4;
const SAID_EVERY: Duration = Duration::from_secs(30);
const LOCK: i64 = 720_261_227;

/// How a run went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    /// So many are there now, and so many bytes.
    pub there: u64,
    pub bytes: u64,
    /// Of these so many were copied or looked at in this run.
    pub now: u64,
    /// The database knows them, and they are whole in neither place.
    pub lost: Vec<String>,
    /// So many are not in the first place any more, and nothing says whether they were meant to go: they stay.
    pub left: u64,
}

/// What clearing the first place takes away, or would.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub files: u64,
    pub bytes: u64,
    /// So many are in it that were never moved, or are not in the other place and nothing says that they were meant to go: they stay.
    pub others: u64,
}

struct Noted {
    as_was: String,
    size: u64,
}

/// What is sent by its sender himself, and not looked at yet, does not go along: he sends it again.
fn goes(name: &str) -> bool {
    name != MARK && !name.starts_with("direct-")
}

/// Whether the database says of every one that is so called that it is there: then one it does not know was taken away.
fn is_told_of(name: &str) -> bool {
    Uuid::try_parse(name.strip_suffix(".small").unwrap_or(name)).is_ok()
}

async fn all_in(place: &Place) -> Result<BTreeMap<String, Lies>> {
    let all = place.lying("", None).await?.into_iter();
    Ok(all
        .filter(|one| goes(&one.name))
        .map(|one| (one.name.clone(), one))
        .collect())
}

async fn read_mark(place: &Place) -> Result<Option<Uuid>> {
    if place.size(MARK).await?.is_none() {
        return Ok(None);
    }
    let said: Vec<Bytes> = place.get(MARK).await?.try_collect().await?;
    let said = String::from_utf8(said.concat())?;
    Ok(Some(said.trim().parse().with_context(|| {
        format!("{MARK} in {} is not one of ours", place.called())
    })?))
}

async fn noted(db: &Client, which: Uuid) -> Result<HashMap<String, Noted>> {
    let sql = "SELECT name, as_was, size FROM roka_files.moved WHERE move = $1";
    let mut all = HashMap::new();
    for row in db.query(sql, &[&which]).await? {
        let size: i64 = row.try_get(2)?;
        let one = Noted {
            as_was: row.try_get(1)?,
            size: size.unsigned_abs(),
        };
        all.insert(row.try_get(0)?, one);
    }
    Ok(all)
}

/// One at a time: a run whose terminal went away may still be at it.
async fn alone(db: &Client, say: impl Fn(&str)) -> Result<()> {
    let sql = "SELECT pg_try_advisory_lock($1)";
    let mut said = false;
    while !db.query_one(sql, &[&LOCK]).await?.try_get::<_, bool>(0)? {
        if !said {
            say("another run is at it: waiting until it is done");
            said = true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

/// The files the database has whole: what has to be there.
pub type Known = Vec<(String, u64)>;

/// Copies what is in `from` and not yet in `to`. `back`: `to` is where all was before, and what is in it is looked at, not refused.
/// `db` is a connection of its own: while it lasts, no other run begins.
pub async fn copy(
    db: &Client,
    (from, to): (&Place, &Place),
    back: bool,
    known: &Known,
    say: impl Fn(&str),
) -> Result<Copied> {
    ensure!(
        !from.meets(to),
        "it is where they are already, or one is in the other"
    );
    alone(db, &say).await?;
    let which = match read_mark(to).await? {
        Some(which) => which,
        None => {
            ensure!(
                back || to.is_empty().await?,
                "{} is not empty: are the files of another system in it?",
                to.called()
            );
            let which = Uuid::new_v4();
            to.put(MARK, crate::whole(which.to_string().into_bytes()))
                .await?;
            which
        }
    };
    let noted = noted(db, which).await?;
    let (first, there) = (all_in(from).await?, all_in(to).await?);

    ensure!(
        !first.is_empty() || noted.is_empty(),
        "nothing is in {} any more, and nothing is taken away in {}: is its disk there? If all of it was meant to go, empty the other place and begin again",
        from.called(),
        to.called()
    );
    let sizes: HashMap<&str, u64> = known
        .iter()
        .map(|(name, size)| (name.as_str(), *size))
        .collect();
    let mut left = 0;
    for name in noted.keys().filter(|name| !first.contains_key(*name)) {
        let of = name.strip_suffix(".small").unwrap_or(name);
        if sizes.contains_key(of) {
            continue;
        }
        if !is_told_of(name) {
            left += u64::from(there.contains_key(name));
            continue;
        }
        to.remove(name).await?;
        let gone = "DELETE FROM roka_files.moved WHERE move = $1 AND name = $2";
        db.execute(gone, &[&which, &name]).await?;
    }
    let is_done = |one: &&Lies| {
        let is_there = there.get(&one.name).map(|t| t.size);
        if let Some(size) = sizes.get(one.name.as_str())
            && one.size != *size
            && is_there == Some(*size)
        {
            return true;
        }
        let noted = noted.get(&one.name);
        noted.is_some_and(|n| n.as_was == one.as_is) && is_there == Some(one.size)
    };
    let to_do: Vec<&Lies> = first.values().filter(|one| !is_done(one)).collect();
    let bytes: u64 = to_do
        .iter()
        .filter(|one| !there.contains_key(&one.name))
        .map(|one| one.size)
        .sum();
    if let Some(room) = to.has_room()? {
        ensure!(
            bytes < room,
            "{} more bytes are to go to {}, and it has room for {room}",
            bytes,
            to.called()
        );
    }

    let begun = Instant::now();
    let (done, said) = (AtomicU64::new(0), AtomicU64::new(0));
    let all = to_do.len();
    stream::iter(to_do)
        .map(|one| {
            let there = there.get(&one.name);
            let (done, said, say) = (&done, &said, &say);
            async move {
                let is_there = there.is_some_and(|t| t.size == one.size)
                    && print(from, &one.name).await? == print(to, &one.name).await?;
                if !is_there && let Err(error) = copy_one(from, to, &one.name, None).await {
                    // Whoever has no use for it any more took it away meanwhile.
                    if from.size(&one.name).await?.is_none() {
                        return Ok(());
                    }
                    return Err(error.context(format!("{} was not copied", one.name)));
                }
                let size = to.size(&one.name).await?;
                let size = size.with_context(|| format!("{} is not there", one.name))?;
                let sql = "INSERT INTO roka_files.moved (move, name, as_was, size) VALUES ($1, $2, $3, $4) ON CONFLICT (move, name) DO UPDATE SET as_was = excluded.as_was, size = excluded.size";
                let kept = i64::try_from(size)?;
                db.execute(sql, &[&which, &one.name, &one.as_is, &kept])
                    .await?;
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                let turn = begun.elapsed().as_secs() / SAID_EVERY.as_secs();
                if said.fetch_max(turn, Ordering::Relaxed) < turn {
                    say(&format!("{n} of {all}"));
                }
                Ok::<_, anyhow::Error>(())
            }
        })
        .buffer_unordered(AT_ONCE)
        .try_collect::<()>()
        .await?;

    let there = all_in(to).await?;
    let mut went = Copied {
        now: done.into_inner(),
        left,
        ..Copied::default()
    };
    for one in there.values() {
        went.there += 1;
        went.bytes += one.size;
    }
    for (name, size) in known {
        let is_whole = there.get(name).is_some_and(|one| one.size == *size);
        if !is_whole && from.size(name).await? != Some(*size) {
            went.lost.push(name.clone());
        }
    }
    let noted = self::noted(db, which).await?;
    for one in first.values() {
        let is_there = there.get(&one.name).map(|t| t.size);
        if is_there.is_some() && is_there == sizes.get(one.name.as_str()).copied() {
            continue;
        }
        if is_there != noted.get(&one.name).map(|n| n.size) || is_there.is_none() {
            ensure!(
                from.size(&one.name).await?.is_none(),
                "{} is not whole in {}",
                one.name,
                to.called()
            );
        }
    }
    Ok(went)
}

/// Takes away from `was` what is in `now`, where all was copied to, and what the system took away there since; `really`: else it only
/// says what that would be.
pub async fn clear(
    db: &Client,
    (was, now): (&Place, &Place),
    known: &Known,
    really: bool,
    say: impl Fn(&str),
) -> Result<Cleared> {
    ensure!(!was.meets(now), "both are the same place");
    alone(db, &say).await?;
    let which = read_mark(now).await?;
    let which = which.with_context(|| {
        format!(
            "nothing says that files were copied to {}: is it the place, and its disk there?",
            now.called()
        )
    })?;
    let (noted, here) = (noted(db, which).await?, all_in(now).await?);
    let not = known
        .iter()
        .filter(|(name, size)| here.get(name).map(|one| one.size) != Some(*size));
    let not: Vec<&str> = not.map(|(name, _)| name.as_str()).collect();
    ensure!(
        not.is_empty(),
        "{} are not whole in {}, and nothing is taken away: {}",
        not.len(),
        now.called(),
        not.iter().take(20).copied().collect::<Vec<_>>().join(", ")
    );
    let mut went = Cleared::default();
    let mut names = Vec::new();
    for one in was.lying("", None).await? {
        let is_gone = noted.contains_key(&one.name) && is_told_of(&one.name);
        let is_ours = !goes(&one.name) || here.contains_key(&one.name) || is_gone;
        if is_ours {
            went.files += 1;
            went.bytes += one.size;
            names.push(one.name);
        } else {
            went.others += 1;
        }
    }
    if !really {
        return Ok(went);
    }
    stream::iter(&names)
        .map(|name| was.remove(name))
        .buffer_unordered(AT_ONCE)
        .try_collect::<()>()
        .await?;
    let sql = "DELETE FROM roka_files.moved WHERE move = $1";
    db.execute(sql, &[&which]).await?;
    now.remove(MARK).await?;
    Ok(went)
}
