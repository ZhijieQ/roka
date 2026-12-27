//! What people send, through the program or straight into the bucket. Both ways it is kept as it came, under its last name where
//! no sender reaches it, and then looked at: until its row says how large it is, it is nobody's to have.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::Context as _;
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, TryStreamExt, stream};
use jiff::SignedDuration;
use roka_core::{Account, Context, Error, Id, Record, Refusal, Result, Schema, Tx, refuse};
use roka_web::{Created, Json, Path, Upload, Visit};
use serde::{Deserialize, Serialize};
use tokio_postgres::types::ToSql;

use crate::{
    File, Files, called, clean,
    cleaning::{gone, remove},
    coming,
    kind::HEAD,
    photo,
    room::{self, PATIENCE},
    small,
};

/// Why the bytes of one do not come to their end.
#[derive(Clone, Copy, Debug, thiserror::Error)]
enum Stopped {
    #[error("files: more than one may send")]
    TooLarge,
    #[error("files: the upload broke off")]
    BrokeOff,
    #[error("files: he was the slowest, and there was no room for others")]
    GaveWay,
}

/// The place files are kept in did not take it, or did not give it back.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("files: not kept")]
struct NotKept;

fn by_place<T>(done: anyhow::Result<T>) -> anyhow::Result<T> {
    done.map_err(|why| why.context(NotKept))
}

/// How soon whoever sent it tries again.
const TRY_AGAIN: Duration = Duration::from_secs(5);

/// What stopped is the sender's; all else is ours.
fn stopped(error: Error) -> Error {
    let Error::Failed(why) = &error else {
        return error;
    };
    match why.chain().find_map(|e| e.downcast_ref()) {
        Some(Stopped::TooLarge) => Refusal::new(413, "file_too_large").into(),
        Some(Stopped::BrokeOff) => refuse("upload_broken"),
        Some(Stopped::GaveWay) => Refusal::new(408, "body_too_slow").into(),
        None if why.downcast_ref::<NotKept>().is_some() => {
            tracing::error!(error = format!("{why:#}"), "a file was not kept");
            Refusal::new(503, "file_not_kept")
                .again_in(TRY_AGAIN)
                .into()
        }
        None => error,
    }
}

/// Keeps what was sent, as it comes: what it is, is read from its bytes, not from its name; more than the most one may send
/// is not taken.
pub(crate) async fn upload(visit: Visit, upload: Upload) -> Result<Created<File>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let largest = files.largest as u64;
    let sending = room::enter(&files, account).await?;
    // How much came, once all has: the row says it.
    let size = Arc::new(AtomicU64::new(0));
    let counted = size.clone();
    let from = (upload.body.into_data_stream(), sending);
    let mut sent = Box::pin(stream::try_unfold(from, move |(mut body, sending)| {
        let size = counted.clone();
        async move {
            let some = tokio::select! {
                () = sending.gives_way() => return Err(Stopped::GaveWay.into()),
                some = body.next() => some,
            };
            let Some(some) = some else { return Ok(None) };
            let some = some.map_err(|_| Stopped::BrokeOff)?;
            let all = sending.came(some.len());
            if all > largest {
                return Err(Stopped::TooLarge.into());
            }
            size.store(all, Ordering::Relaxed);
            Ok(Some((some, (body, sending))))
        }
    }));
    let mut head = BytesMut::new();
    while head.len() < HEAD
        && let Some(some) = sent.next().await
    {
        head.extend_from_slice(&some.map_err(|e: anyhow::Error| stopped(e.into()))?);
    }
    let told = files.by_head(&head)?;
    let id = Id::<File>::new(roka_values::made(cx.now()));
    let (name, kind) = (clean(&upload.name), told.unwrap_or("application/zip"));
    // Written down before it is there: whatever becomes of it from here on, what nobody has a use for is found and goes.
    visit
        .transaction_as("files.send", |tx| {
            let (name, files) = (name.clone(), files.clone());
            async move {
                no_more_loose(&tx, account, files.loose).await?;
                tx.execute(
                    "INSERT INTO roka_files.file (id, name, type, sent_by, sent_at) VALUES ($1, $2, $3, $4, $5)",
                    &[&id, &name, &kind, &account, &tx.now()],
                )
                .await?;
                tx.about("file", id);
                Ok(())
            }
        })
        .await?;
    let kept = async {
        let all = stream::iter([Ok(head.freeze())]).chain(sent);
        by_place(files.place.put(&id.to_string(), Box::pin(all)).await)?;
        let file = looked_at(
            &files,
            id,
            name,
            told,
            usize::try_from(size.load(Ordering::Relaxed)).unwrap_or(usize::MAX),
        )
        .await?;
        let db = cx.write.get().await?;
        if db.execute(WHOLE, &file.with()).await? == 0 {
            return Err(Refusal::not_found().into());
        }
        Result::Ok(file)
    };
    match kept.await {
        Ok(kept) => Ok(Created(kept.file)),
        Err(error) => {
            // Nobody waits for the round that would find it.
            if let Err(error) = remove(cx, &files, id.uuid()).await {
                tracing::warn!(%error, file = %id, "what did not come whole is left for later");
            }
            Err(stopped(error))
        }
    }
}

/// A file as it is kept in the end.
struct Whole {
    file: File,
    /// The type of the small one of a picture.
    small: Option<&'static str>,
}

/// Says of the row of one that it is whole.
const WHOLE: &str = "UPDATE roka_files.file SET name = $2, type = $3, size = $4, width = $5, height = $6, small = $7 WHERE id = $1 AND size IS NULL AND NOT goes";

impl Whole {
    fn with(&self) -> [&(dyn ToSql + Sync); 7] {
        let f = &self.file;
        [
            &f.id,
            &f.name,
            &f.r#type,
            &f.size,
            &f.width,
            &f.height,
            &self.small,
        ]
    }
}

/// Looks at what is kept there as it came: what it is, and a picture is made anew, without what it says of where it was taken. It
/// is read whole only when its turn comes: what waits for it takes no memory.
async fn looked_at(
    files: &Files,
    id: Id<File>,
    name: String,
    told: Option<&'static str>,
    size: usize,
) -> Result<Whole> {
    let at = id.to_string();
    let kind = match told {
        Some(kind) => kind,
        None => files.by_inside(&at, size).await?,
    };
    let known = |name: String, kind: &str, size: usize| File {
        id,
        name,
        r#type: kind.to_owned(),
        size: Some(i64::try_from(size).unwrap_or(i64::MAX)),
        width: None,
        height: None,
    };
    let Some((how, format)) = files.photos.zip(photo::format(kind)) else {
        return Ok(Whole {
            file: known(name, kind, size),
            small: None,
        });
    };
    if size > files.largest {
        return Err(Stopped::TooLarge).map_err(|e| anyhow::Error::new(e).into());
    }
    let _one = files.at_once.acquire().await.context("files: picture")?;
    let mut all = Vec::with_capacity(size);
    let mut sent = by_place(files.place.get(&at).await)?;
    while let Some(some) = sent.try_next().await.context("files: read")? {
        all.extend_from_slice(&some);
    }
    let no = |wrong| match wrong {
        photo::Wrong::Broken => Refusal::new(422, "picture_unreadable"),
        photo::Wrong::TooLarge => Refusal::new(413, "file_too_large"),
    };
    let weight = photo::weight(&all, format, how).map_err(no)?;
    let weighs = files.memory.acquire_many(weight).await;
    let _weighs = weighs.context("files: picture")?;
    let kept = tokio::task::spawn_blocking(move || photo::keep(all, format, how)).await;
    let kept = kept.context("files: picture")?.map_err(no)?;
    let name = if kept.kind == kind {
        name
    } else {
        called(&name, kept.kind)
    };
    let mut file = known(name, kept.kind, kept.bytes.len());
    file.width = i32::try_from(kept.width).ok();
    file.height = i32::try_from(kept.height).ok();
    let little = small(id.uuid());
    by_place(tokio::try_join!(
        files.place.put(&at, crate::whole(kept.bytes)),
        files.place.put(&little, crate::whole(kept.small)),
    ))?;
    Ok(Whole {
        file,
        small: Some(kept.small_kind),
    })
}

/// What one has here that no record has yet is no more than so many bytes: whoever sends on and on fills the disk for all.
async fn no_more_loose(tx: &Tx, account: Id<Account>, most: usize) -> Result<()> {
    let sql = "SELECT coalesce(sum(size), 0)::bigint FROM roka_files.file WHERE sent_by = $1 AND record_id IS NULL AND NOT kept AND NOT goes";
    let has: i64 = tx.scalar(sql, &[&account]).await?;
    if usize::try_from(has).unwrap_or_default() >= most {
        return Err(Refusal::new(429, "too_many_loose").into());
    }
    Ok(())
}

/// Takes away what he sent himself and no record has: he chose another, or none.
pub(crate) async fn let_go(visit: Visit, Path(id): Path<Id<File>>) -> Result<()> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    visit
        .transaction(|tx| async move {
            let sql = "UPDATE roka_files.file SET goes = true, sent_at = '-infinity' WHERE id = $1 AND sent_by = $2 AND record_id IS NULL AND NOT kept AND NOT goes";
            if tx.execute(sql, &[&id, &tx.account()?]).await? == 0 {
                return Err(Refusal::not_found().into());
            }
            tx.about("file", id);
            Ok(())
        })
        .await?;
    if let Err(error) = gone(cx, &files, id.uuid()).await {
        tracing::warn!(error = format!("{error:#}"), file = %id, "what was let go of is left for later");
    }
    Ok(())
}

/// How many put straight to the bucket one may have at once that are not looked at yet.
const MOST_UNSENT: i64 = 5;

/// How long the address to put a file to oneself is good.
const DIRECT_FOR: Duration = Duration::from_mins(15);

#[derive(Deserialize, Schema)]
#[schema(name = "SendDirectly")]
pub(crate) struct Direct {
    #[check(length = 1..=200)]
    name: String,
}

/// Where the sender puts it himself.
#[derive(Serialize, Schema)]
pub(crate) struct PutThere {
    id: Id<File>,
    /// `PUT` the bytes here, within fifteen minutes; then `POST /api/files/{id}/sent`.
    url: String,
}

/// Lets a large file go straight to the bucket, past the program: an address of the bucket to put it to, good a short while. Not
/// for a folder.
pub(crate) async fn direct(tx: Tx, Json(asked): Json<Direct>) -> Result<Json<PutThere>> {
    let files: Arc<Files> = tx.shared()?;
    let id = tx.new_id::<File>();
    let url = files
        .place
        .put_by_sender(&coming(id.uuid()), DIRECT_FOR)
        .ok_or_else(|| Refusal::new(503, "direct_upload_unavailable"))?;
    no_more_loose(&tx, tx.account()?, files.loose_direct).await?;
    // The bucket takes what it is sent to such an address whatever its size: a few at a time.
    let good_since =
        tx.now() - SignedDuration::try_from(DIRECT_FOR).map_err(anyhow::Error::from)?;
    let unsent: i64 = tx
        .scalar(
            "SELECT count(*) FROM roka_files.file WHERE sent_by = $1 AND size IS NULL AND type = '' AND sent_at > $2",
            &[&tx.account()?, &good_since],
        )
        .await?;
    if unsent >= MOST_UNSENT {
        return Err(Refusal::new(429, "too_many_unsent").into());
    }
    tx.execute(
        "INSERT INTO roka_files.file (id, name, type, sent_by, sent_at) VALUES ($1, $2, '', $3, $4)",
        &[&id, &clean(&asked.name), &tx.account()?, &tx.now()],
    )
    .await?;
    tx.about("file", id);
    Ok(Json(PutThere {
        id,
        url: url.to_string(),
    }))
}

/// Whoever looks at what was put into the bucket says so again and again, for some gigabytes take their time; nobody has said so for
/// so long, he is not at it any more.
const GIVEN_UP: SignedDuration = SignedDuration::from_mins(2);
const SAID_EVERY: Duration = Duration::from_secs(30);
/// Whoever says that it is there waits for so long to hear what became of it; then he asks again.
const WAITED_FOR: Duration = Duration::from_secs(5);

/// One put into the bucket by its sender, as he finds it when he says that it is there.
#[derive(Record)]
struct Found {
    id: Id<File>,
    name: String,
    r#type: String,
    size: Option<i64>,
    width: Option<i32>,
    height: Option<i32>,
    mine: bool,
}

/// What was put to the bucket is looked at as what is sent through the program is: how large, what it is. What may not be kept
/// goes. Said twice, one looks at it: the other hears that it is being looked at, or what came of it.
pub(crate) async fn sent(visit: Visit, Path(id): Path<Id<File>>) -> Result<Json<File>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let now = cx.now();
    let found = {
        let db = cx.write.get().await?;
        let mine = "WITH mine AS (UPDATE roka_files.file SET looked_at = $3 WHERE id = $1 AND sent_by = $2 AND size IS NULL AND type = '' AND NOT goes AND (looked_at IS NULL OR looked_at < $4) RETURNING id)
            SELECT id, name, type, size, width, height, EXISTS (SELECT FROM mine) AS mine FROM roka_files.file WHERE id = $1 AND sent_by = $2 AND NOT goes AND (size IS NOT NULL OR type = '')";
        let row = db
            .query_opt(mine, &[&id, &account, &now, &(now - GIVEN_UP)])
            .await?
            .ok_or_else(Refusal::not_found)?;
        <Found as Record>::read(&row)?
    };
    if found.size.is_some() {
        return Ok(Json(File {
            id,
            name: found.name,
            r#type: found.r#type,
            size: found.size,
            width: found.width,
            height: found.height,
        }));
    }
    let busy = || Refusal::new(409, "file_being_looked_at").again_in(PATIENCE);
    if !found.mine {
        return Err(busy().into());
    }
    let looks = tokio::spawn(looks_at(visit.clone(), files, id, found.name));
    match visit.aside(tokio::time::timeout(WAITED_FOR, looks)).await {
        Ok(done) => done.context("files: looking")?.map(Json),
        Err(_) => Err(busy().into()),
    }
}

/// Goes on though whoever asked has gone.
async fn looks_at(visit: Visit, files: Arc<Files>, id: Id<File>, name: String) -> Result<File> {
    let cx = visit.context();
    let looked = {
        let mut looked = std::pin::pin!(put_there(&visit, &files, id, name));
        loop {
            if let Ok(looked) = tokio::time::timeout(SAID_EVERY, &mut looked).await {
                break looked;
            }
            let still = "UPDATE roka_files.file SET looked_at = $2 WHERE id = $1 AND size IS NULL";
            let db = cx.write.get().await?;
            db.execute(still, &[&id, &cx.now()]).await?;
        }
    };
    match looked {
        Ok(file) => {
            // What is left where he put it is nobody's: the next round finds it too.
            if let Err(error) = files.place.remove(&coming(id.uuid())).await {
                tracing::warn!(error = format!("{error:#}"), file = %id, "what was looked at is left where it was put");
            }
            Ok(file)
        }
        Err(error) => {
            let error = stopped(error);
            let never = error
                .refusal()
                .is_some_and(|no| no.code != "file_not_sent" && no.status != 404 && !no.passes);
            let left = if never {
                remove(cx, &files, id.uuid()).await
            } else {
                again(cx, id).await
            };
            if let Err(error) = left {
                tracing::warn!(%error, file = %id, "what may not be kept is left for later");
            }
            Err(error)
        }
    }
}

/// Whoever says again that it is there may look at it at once.
async fn again(cx: &Context, id: Id<File>) -> anyhow::Result<()> {
    let db = cx.write.get().await?;
    let sql = "UPDATE roka_files.file SET looked_at = NULL WHERE id = $1 AND size IS NULL";
    db.execute(sql, &[&id]).await?;
    Ok(())
}

async fn put_there(visit: &Visit, files: &Files, id: Id<File>, name: String) -> Result<File> {
    let (put_to, at) = (coming(id.uuid()), id.to_string());
    let largest = files.largest_direct;
    let fits = |size: u64| {
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        if size > largest {
            return Err(anyhow::Error::new(Stopped::TooLarge));
        }
        Ok(size)
    };
    let put = by_place(files.place.size(&put_to).await)?;
    fits(put.ok_or_else(|| refuse("file_not_sent"))?)?;
    // From where the sender reaches it to where he does not: what is looked at is what is kept, whatever he puts there meanwhile.
    by_place(files.place.copy(&put_to, &at).await)?;
    let size = files.place.size(&at).await?;
    let size = fits(size.context("files: what was copied is not there")?)?;
    let last = u64::try_from(HEAD).unwrap_or(u64::MAX) - 1;
    let head = files.place.get_part(&at, 0, last).await?;
    let head: Vec<Bytes> = head.try_collect().await.context("files: read")?;
    let told = files.by_head(&head.concat())?;
    let kept = looked_at(files, id, name, told, size).await?;
    let kept = &kept;
    visit
        .transaction_as("files.sent", |tx| async move {
            if tx.execute(WHOLE, &kept.with()).await? == 0 {
                return Err(Refusal::not_found().into());
            }
            tx.about("file", id);
            Ok(())
        })
        .await?;
    Ok(kept.file.clone())
}
