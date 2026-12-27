//! A large file comes in parts: each is a request of its own, and what broke off goes on where it was, today or in some days, here
//! or at another machine. Which parts are there is asked of where files are kept, and nowhere written down. Where browsers reach the
//! bucket they put the parts there themselves; either way what was put together is looked at before it is anybody's.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::Context as _;
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, TryStreamExt, stream};
use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Context, Id, Record, Refusal, Result, Schema, refuse};
use roka_web::{Json, Path, Streamed, Visit};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    File, Files, TRY_AGAIN, clean,
    cleaning::remove,
    held::at_once,
    kind::HEAD,
    parts::{NoSuchUpload, There},
    place::PART,
    room::{self, PATIENCE},
    sending::{arriving, by_place, head_of, looked_at, no_more_loose, stopped},
    small,
    virus::{AsKept, HeldAs, comes_of, has_virus},
};

/// What is not whole so long after it was begun goes.
pub(crate) const KEPT: SignedDuration = SignedDuration::from_hours(4 * 24);
/// How many one may have at once.
const MOST_UNSENT: usize = 20;
/// How long the address to put a part to oneself is good.
const DIRECT_FOR: Duration = Duration::from_mins(15);
/// Whoever puts parts together and looks at what came of it says so again and again, for some gigabytes take their time; nobody has
/// said so for so long, he is not at it any more.
const GIVEN_UP: SignedDuration = SignedDuration::from_mins(2);
const SAID_EVERY: Duration = Duration::from_secs(30);
/// Whoever says that all is sent waits for so long to hear what became of it; then he asks again.
const WAITED_FOR: Duration = Duration::from_secs(5);

const SIZE: u64 = PART as u64;

fn busy() -> Refusal {
    Refusal::new(409, "file_being_looked_at").again_in(PATIENCE)
}

#[derive(Deserialize, Schema)]
#[schema(name = "SendInParts")]
pub(crate) struct Begin {
    #[check(length = 1..=200)]
    name: String,
    /// How many bytes it has.
    #[check(range = 1..=9_007_199_254_740_991_i64)]
    size: i64,
    /// What whoever sends it knows it by again: the same mark and size go on with the same file.
    #[check(length = 1..=200)]
    mark: String,
}

/// One that is not whole yet: what is still to come.
#[derive(Serialize, Schema)]
#[schema(name = "UnfinishedFile")]
pub(crate) struct Shown {
    id: Id<File>,
    name: String,
    size: i64,
    mark: String,
    /// How many bytes a part has; the last has the rest.
    part_size: i64,
    /// How many parts there are, from 1 on.
    parts: i32,
    /// Those that are kept.
    there: Vec<i32>,
    /// Until when they are kept.
    until: Timestamp,
    /// The parts are put to addresses of the bucket (`POST /api/files/{id}/addresses`); else to `PUT /api/files/{id}/parts/{number}`.
    straight: bool,
}

#[derive(Clone, Record)]
struct Unfinished {
    id: Id<File>,
    name: String,
    said: i64,
    mark: String,
    upload: Option<String>,
    sent_at: Timestamp,
    joining: bool,
}

/// His own that are not whole: `$1` who, `$2` since when one that says nothing more is not at it.
const HIS: &str = "SELECT id, name, said, mark, upload, sent_at, coalesce(looked_at >= $2, false) AS joining FROM roka_files.file WHERE sent_by = $1 AND said IS NOT NULL AND NOT goes";

/// Which parts one of so many bytes has.
#[derive(Clone, Copy)]
struct Cut(u64);

impl Cut {
    fn count(self) -> u16 {
        u16::try_from(self.0.div_ceil(SIZE)).unwrap_or(u16::MAX)
    }
    fn size(self, number: u16) -> Option<u64> {
        if !(1..=self.count()).contains(&number) {
            return None;
        }
        Some(SIZE.min(self.0 - SIZE * (u64::from(number) - 1)))
    }
    /// Those that are there as they have to be, by number.
    fn right(self, there: Vec<There>) -> BTreeMap<u16, There> {
        let right = there.into_iter();
        right
            .filter(|one| self.size(one.number) == Some(one.size))
            .map(|one| (one.number, one))
            .collect()
    }
}

impl Unfinished {
    fn cut(&self) -> Cut {
        Cut(self.said.unsigned_abs())
    }
    fn part(&self, number: i32) -> Result<(u16, u64)> {
        let number = u16::try_from(number).ok();
        let one = number.and_then(|number| Some((number, self.cut().size(number)?)));
        one.ok_or_else(|| refuse("part_unknown"))
    }
}

/// His, as it is now; what is being put together takes nothing more.
async fn open(cx: &Context, account: Id<Account>, id: Id<File>) -> Result<Unfinished> {
    let one = {
        let db = cx.write.get().await?;
        let sql = format!("{HIS} AND id = $3");
        let row = db
            .query_opt(&sql, &[&account, &(cx.now() - GIVEN_UP), &id])
            .await?;
        <Unfinished as Record>::read(&row.ok_or_else(Refusal::not_found)?)?
    };
    if one.joining {
        return Err(busy().into());
    }
    Ok(one)
}

/// How far one is.
enum Stands {
    Coming {
        upload: Option<String>,
        there: Vec<There>,
    },
    /// They were put together, and whoever did so came no further.
    Joined,
}

async fn stands(
    cx: &Context,
    files: &Files,
    (id, said, upload): (Id<File>, u64, Option<String>),
) -> anyhow::Result<Stands> {
    let at = id.to_string();
    if let Some(there) = by_place(files.place.parts(&at, upload.as_deref()).await)? {
        return Ok(Stands::Coming { upload, there });
    }
    if by_place(files.place.size(&at).await)? == Some(said) {
        return Ok(Stands::Joined);
    }
    Ok(Stands::Coming {
        upload: anew(cx, files, id, upload).await?,
        there: Vec::new(),
    })
}

/// The bucket knows of no parts (it let go of them, or it is another by now): it is told that some come. Of two who say so at once
/// one is heard, and both go on with that.
async fn anew(
    cx: &Context,
    files: &Files,
    id: Id<File>,
    before: Option<String>,
) -> anyhow::Result<Option<String>> {
    let at = id.to_string();
    let Some(new) = by_place(files.place.begin(&at).await)? else {
        return Ok(None);
    };
    let (has, is) = {
        let db = cx.write.get().await?;
        let sql = "UPDATE roka_files.file SET upload = $2 WHERE id = $1 AND said IS NOT NULL AND NOT goes AND upload IS NOT DISTINCT FROM $3";
        let has = db.execute(sql, &[&id, &new, &before]).await? > 0;
        let sql = "SELECT upload FROM roka_files.file WHERE id = $1";
        let row = db.query_opt(sql, &[&id]).await?;
        let is: Option<String> = row.map_or(Ok(None), |row| row.try_get(0))?;
        (has, is)
    };
    if has {
        return Ok(Some(new));
    }
    if let Err(error) = files.place.let_parts_go(&at, Some(&new)).await {
        tracing::warn!(error = format!("{error:#}"), file = %id, "what was begun twice is still in the store");
    }
    Ok(is)
}

async fn shown(cx: &Context, files: &Files, one: Unfinished) -> Result<Shown> {
    let cut = one.cut();
    let all = || (1..=i32::from(cut.count())).collect();
    let there = if one.joining {
        all()
    } else {
        let is = (one.id, one.said.unsigned_abs(), one.upload.clone());
        match stands(cx, files, is).await.map_err(|e| stopped(e.into()))? {
            Stands::Joined => all(),
            Stands::Coming { there, .. } => cut.right(there).into_keys().map(i32::from).collect(),
        }
    };
    Ok(Shown {
        id: one.id,
        name: one.name,
        size: one.said,
        mark: one.mark,
        part_size: i64::try_from(PART).unwrap_or(i64::MAX),
        parts: i32::from(cut.count()),
        there,
        until: one.sent_at + KEPT,
        straight: files.place.put_to_by_browsers().is_some(),
    })
}

/// Begins one, or goes on with the one he began before.
pub(crate) async fn begin(visit: Visit, Json(asked): Json<Begin>) -> Result<Json<Shown>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let size = asked.size.unsigned_abs();
    if size > files.largest as u64 {
        return Err(Refusal::new(413, "file_too_large").into());
    }
    let room = files.place.has_room()?;
    let asked = &asked;
    let one = visit
        .transaction_as("files.begin", |tx| {
            let files = files.clone();
            async move {
                let (account, since) = (tx.account()?, tx.now() - GIVEN_UP);
                let same = format!("{HIS} AND mark = $3 AND said = $4");
                let same = async || {
                    tx.maybe::<Unfinished>(&same, &[&account, &since, &asked.mark, &asked.size])
                        .await
                };
                if let Some(one) = same().await? {
                    return Ok(one);
                }
                let has: i64 = tx
                    .scalar(
                        "SELECT count(*) FROM roka_files.file WHERE sent_by = $1 AND said IS NOT NULL AND NOT goes",
                        &[&account],
                    )
                    .await?;
                if usize::try_from(has).unwrap_or_default() >= MOST_UNSENT {
                    return Err(Refusal::new(429, "too_many_unsent").into());
                }
                no_more_loose(&tx, &files, account, size).await?;
                // For a while both are there: the parts, and what they are put together to.
                if room.is_some_and(|room| room / 2 < size) {
                    tracing::error!(size, room, "there is no room for a file that is to come");
                    let no = Refusal::new(503, "file_not_kept");
                    return Err(no.again_in(TRY_AGAIN).into());
                }
                let id = tx.new_id::<File>();
                tx.execute(
                    "INSERT INTO roka_files.file (id, name, type, sent_by, sent_at, said, mark) VALUES ($1, $2, '', $3, $4, $5, $6) ON CONFLICT (sent_by, mark, said) WHERE said IS NOT NULL AND NOT goes DO NOTHING",
                    &[&id, &clean(&asked.name), &account, &tx.now(), &asked.size, &asked.mark],
                )
                .await?;
                let one = same().await?.ok_or_else(Refusal::not_found)?;
                tx.about("file", one.id);
                Ok(one)
            }
        })
        .await?;
    shown(cx, &files, one).await.map(Json)
}

/// His that are not whole, the first begun first.
pub(crate) async fn unfinished(visit: Visit) -> Result<Json<Vec<Shown>>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let rows = {
        let db = cx.write.get().await?;
        let sql = format!("{HIS} ORDER BY sent_at, id");
        db.query(&sql, &[&account, &(cx.now() - GIVEN_UP)]).await?
    };
    let all: Vec<Unfinished> = rows
        .iter()
        .map(<Unfinished as Record>::read)
        .collect::<std::result::Result<_, _>>()?;
    let files = &files;
    let all = stream::iter(all).map(|one| shown(cx, files, one));
    all.buffered(4).try_collect().await.map(Json)
}

#[derive(Deserialize, Schema)]
#[schema(name = "PartOfFile")]
pub(crate) struct At {
    id: Id<File>,
    number: i32,
}

/// Keeps one part. The first says what the file is, where its beginning tells.
pub(crate) async fn part(
    visit: Visit,
    Path(At { id, number }): Path<At>,
    Streamed(body): Streamed,
) -> Result<()> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let one = open(cx, account, id).await?;
    let (number, size) = one.part(number)?;
    let at = id.to_string();
    let not_kept = |error: anyhow::Error| stopped(error.into());
    // Whoever puts them together takes the room for parts away first: where he came in between, it is not made anew.
    if by_place(files.place.ready(&at).await).map_err(not_kept)?
        && let Err(no) = open(cx, account, id).await
    {
        files.place.not_ready(&at).await;
        return Err(no);
    }
    let upload = match one.upload {
        None => anew(cx, &files, id, None).await.map_err(not_kept)?,
        there => there,
    };
    let sending = room::enter(&files, account).await?;
    let (mut sent, _) = arriving(body, sending, size..=size);
    let mut head = BytesMut::new();
    if number == 1 {
        head = head_of(&mut sent).await?;
        if let Err(no) = files.by_head(&head) {
            remove(cx, &files, id.uuid()).await?;
            return Err(no);
        }
    }
    let all = Box::pin(stream::iter([Ok(head.freeze())]).chain(sent));
    let put = files.place.put_part(&at, upload.as_deref(), number, all);
    let Err(error) = put.await else {
        return Ok(());
    };
    if error.downcast_ref::<NoSuchUpload>().is_some() {
        let is = (id, one.said.unsigned_abs(), upload);
        if let Stands::Joined = stands(cx, &files, is).await.map_err(not_kept)? {
            return Err(busy().into());
        }
    }
    by_place(Err(error)).map_err(not_kept)
}

#[derive(Deserialize, Schema)]
#[schema(name = "PartsToPut")]
pub(crate) struct Which {
    #[check(items = 1..=20)]
    parts: Vec<i32>,
}

/// Where the sender puts a part himself.
#[derive(Serialize, Schema)]
pub(crate) struct PartAddress {
    number: i32,
    /// `PUT` the bytes of the part here, within fifteen minutes.
    url: String,
}

/// Addresses of the bucket to put parts to, past the program.
pub(crate) async fn addresses(
    visit: Visit,
    Path(id): Path<Id<File>>,
    Json(asked): Json<Which>,
) -> Result<Json<Vec<PartAddress>>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let one = open(cx, visit.caller().account()?, id).await?;
    let numbers = asked.parts.iter().map(|&number| Ok(one.part(number)?.0));
    let numbers: Vec<u16> = numbers.collect::<Result<_>>()?;
    let upload = match one.upload {
        None => anew(cx, &files, id, None)
            .await
            .map_err(|e| stopped(e.into()))?,
        there => there,
    };
    let at = id.to_string();
    let address = |number| {
        let upload = upload.as_deref()?;
        let url = files
            .place
            .part_by_browser(&at, upload, number, DIRECT_FOR)?;
        Some(PartAddress {
            number: i32::from(number),
            url: url.to_string(),
        })
    };
    let all: Option<Vec<_>> = numbers.into_iter().map(address).collect();
    Ok(Json(all.ok_or_else(Refusal::not_found)?))
}

/// One as he finds it when he says that all of it is sent.
#[derive(Record)]
struct Found {
    id: Id<File>,
    name: String,
    r#type: String,
    size: Option<i64>,
    width: Option<i32>,
    height: Option<i32>,
    said: Option<i64>,
    upload: Option<String>,
    mine: bool,
    held: Option<HeldAs>,
    held_by: Option<String>,
}

/// The parts are put together, and what came of it is looked at as what is sent in one go is. What may not be kept goes. Said twice,
/// one is at it: the other hears that somebody is, or what came of it.
pub(crate) async fn sent(visit: Visit, Path(id): Path<Id<File>>) -> Result<Json<File>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let now = cx.now();
    let found = {
        let db = cx.write.get().await?;
        let mine = "WITH mine AS (UPDATE roka_files.file SET looked_at = $3 WHERE id = $1 AND sent_by = $2 AND said IS NOT NULL AND NOT goes AND (looked_at IS NULL OR looked_at < $4) RETURNING id)
            SELECT id, name, type, size, width, height, said, upload, EXISTS (SELECT FROM mine) AS mine, held, held_by FROM roka_files.file WHERE id = $1 AND sent_by = $2 AND NOT goes AND (size IS NOT NULL OR said IS NOT NULL)";
        let row = db
            .query_opt(mine, &[&id, &account, &now, &(now - GIVEN_UP)])
            .await?
            .ok_or_else(Refusal::not_found)?;
        <Found as Record>::read(&row)?
    };
    let Some(said) = found.said else {
        let kept = AsKept {
            is: found.held,
            what: found.held_by,
            gone_at: None,
        };
        let held = match kept.is {
            // Said again, as he was told to: it was found meanwhile.
            Some(HeldAs::Virus) => return Err(has_virus(kept.what.unwrap_or_default())),
            Some(_) => files.held(&visit.reader().await?, kept).await?,
            None => None,
        };
        return Ok(Json(File {
            id: found.id,
            name: found.name,
            r#type: found.r#type,
            size: found.size,
            width: found.width,
            height: found.height,
            held,
        }));
    };
    if !found.mine {
        return Err(busy().into());
    }
    let is = (id, said.unsigned_abs(), found.upload);
    let looks = tokio::spawn(looks_at(visit.clone(), files, is, found.name));
    match visit.aside(tokio::time::timeout(WAITED_FOR, looks)).await {
        Ok(done) => done.context("files: looking")?.map(Json),
        Err(_) => Err(busy().into()),
    }
}

/// Goes on though whoever asked has gone.
async fn looks_at(
    visit: Visit,
    files: Arc<Files>,
    is: (Id<File>, u64, Option<String>),
    name: String,
) -> Result<File> {
    let (cx, id) = (visit.context(), is.0);
    let looked = {
        let mut looked = std::pin::pin!(put_together(&visit, &files, is, name));
        loop {
            if let Ok(looked) = tokio::time::timeout(SAID_EVERY, &mut looked).await {
                break looked;
            }
            let still = "UPDATE roka_files.file SET looked_at = $2 WHERE id = $1 AND size IS NULL";
            let db = cx.write.get().await?;
            db.execute(still, &[&id, &cx.now()]).await?;
        }
    };
    let error = match looked {
        Ok(file) => return Ok(file),
        Err(error) => stopped(error),
    };
    let left = match error.refusal() {
        // He let go of it meanwhile: its row knows nothing of what was put together since.
        Some(no) if no.status == 404 => bytes_go(&files, id.uuid()).await,
        // He may ask again what became of it.
        Some(no) if no.code == "file_has_virus" => at_once(cx, &files, id).await,
        Some(no) if !no.passes => remove(cx, &files, id.uuid()).await,
        _ => again(cx, id).await,
    };
    if let Err(error) = left {
        tracing::warn!(error = format!("{error:#}"), file = %id, "what may not be kept is left for later");
    }
    Err(error)
}

async fn bytes_go(files: &Files, id: Uuid) -> anyhow::Result<()> {
    files.place.remove(&small(id)).await?;
    files.place.remove(&id.to_string()).await
}

/// Whoever says again that it is there may look at it at once.
async fn again(cx: &Context, id: Id<File>) -> anyhow::Result<()> {
    let db = cx.write.get().await?;
    let sql = "UPDATE roka_files.file SET looked_at = NULL WHERE id = $1 AND size IS NULL";
    db.execute(sql, &[&id]).await?;
    Ok(())
}

async fn put_together(
    visit: &Visit,
    files: &Files,
    is: (Id<File>, u64, Option<String>),
    name: String,
) -> Result<File> {
    let (cx, id, said) = (visit.context(), is.0, is.1);
    let at = id.to_string();
    if let Stands::Coming { upload, there } = stands(cx, files, is).await? {
        let cut = Cut(said);
        let there = cut.right(there);
        let missing: Vec<u16> = (1..=cut.count())
            .filter(|number| !there.contains_key(number))
            .collect();
        if !missing.is_empty() {
            let no = Refusal::new(422, "parts_missing").passing();
            return Err(no.about(missing)?.into());
        }
        let all = there.into_values().collect();
        by_place(files.place.join(&at, upload.as_deref(), all).await)?;
    }
    let last = u64::try_from(HEAD).unwrap_or(u64::MAX) - 1;
    let head = by_place(files.place.get_part(&at, 0, last).await)?;
    let head: Vec<Bytes> = head.try_collect().await.context("files: read")?;
    let told = files.by_head(&head.concat())?;
    let size = usize::try_from(said).unwrap_or(usize::MAX);
    let mut whole = looked_at(files, (id, cx.now()), name, told, size).await?;
    let is = &whole;
    let is_worth = visit
        .transaction_as("files.sent", |tx| async move {
            tx.about("file", id);
            is.is_whole(&tx, files.scans()).await
        })
        .await?;
    if files.scans() {
        comes_of(visit, files, &mut whole.file, is_worth).await?;
    }
    Ok(whole.file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_part_has_the_rest() {
        for (size, count, last) in [
            (1, 1, 1),
            (SIZE, 1, SIZE),
            (SIZE + 1, 2, 1),
            (3 * SIZE - 1, 3, SIZE - 1),
        ] {
            let cut = Cut(size);
            assert_eq!(
                (cut.count(), cut.size(count)),
                (count, Some(last)),
                "{size}"
            );
            assert_eq!((cut.size(0), cut.size(count + 1)), (None, None), "{size}");
            let all: u64 = (1..=count).filter_map(|n| cut.size(n)).sum();
            assert_eq!(all, size);
        }
    }
}
