//! What people send in one go. It is kept as it came and then looked at, as what comes in parts is ([`crate::unfinished`]): until its
//! row says how large it is, it is nobody's to have.

use std::{
    ops::RangeInclusive,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Context as _;
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, TryStreamExt, stream, stream::BoxStream};
use jiff::Timestamp;
use roka_core::{Account, Error, Id, Refusal, Result, Tx, refuse};
use roka_web::{Body, Created, Path, Upload, Visit};
use tokio_postgres::types::ToSql;

use crate::{
    File, Files, called, clean,
    cleaning::{gone, remove},
    kind::HEAD,
    parts::Joining,
    photo,
    room::{self, PATIENCE, Sending},
    small,
    virus::{self, comes_of, quiet},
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

pub(crate) fn by_place<T>(done: anyhow::Result<T>) -> anyhow::Result<T> {
    done.map_err(|why| why.context(NotKept))
}

/// What stopped is the sender's; all else is ours.
pub(crate) fn stopped(error: Error) -> Error {
    let Error::Failed(why) = &error else {
        return error;
    };
    if why.downcast_ref::<Joining>().is_some() {
        return Refusal::new(409, "file_being_looked_at")
            .again_in(PATIENCE)
            .into();
    }
    match why.chain().find_map(|e| e.downcast_ref()) {
        Some(Stopped::TooLarge) => Refusal::new(413, "file_too_large").into(),
        Some(Stopped::BrokeOff) => refuse("upload_broken"),
        Some(Stopped::GaveWay) => Refusal::new(408, "body_too_slow").into(),
        None if why.downcast_ref::<NotKept>().is_some() => {
            tracing::error!(error = format!("{why:#}"), "a file was not kept");
            Refusal::new(503, "file_not_kept")
                .again_in(crate::TRY_AGAIN)
                .into()
        }
        None => error,
    }
}

/// What a sender sends, as it comes: so many bytes at least and at most. Counted too: once all came, how many.
pub(crate) fn arriving(
    body: Body,
    sending: Sending,
    size: RangeInclusive<u64>,
) -> (BoxStream<'static, anyhow::Result<Bytes>>, Arc<AtomicU64>) {
    let came = Arc::new(AtomicU64::new(0));
    let counted = came.clone();
    let from = (body.into_data_stream(), sending);
    let sent = stream::try_unfold(from, move |(mut body, sending)| {
        let (came, size) = (counted.clone(), size.clone());
        async move {
            let some = tokio::select! {
                () = sending.gives_way() => return Err(Stopped::GaveWay.into()),
                some = body.next() => some,
            };
            let Some(some) = some else {
                if came.load(Ordering::Relaxed) < *size.start() {
                    return Err(Stopped::BrokeOff.into());
                }
                return Ok(None);
            };
            let some = some.map_err(|_| Stopped::BrokeOff)?;
            let all = sending.came(some.len());
            if all > *size.end() {
                let exact = size.start() == size.end();
                return Err(if exact {
                    Stopped::BrokeOff
                } else {
                    Stopped::TooLarge
                }
                .into());
            }
            came.store(all, Ordering::Relaxed);
            Ok(Some((some, (body, sending))))
        }
    });
    (sent.boxed(), came)
}

/// As much of the beginning as says what a file is.
pub(crate) async fn head_of(
    sent: &mut BoxStream<'static, anyhow::Result<Bytes>>,
) -> Result<BytesMut> {
    let mut head = BytesMut::new();
    while head.len() < HEAD
        && let Some(some) = sent.next().await
    {
        head.extend_from_slice(&some.map_err(|e| stopped(e.into()))?);
    }
    Ok(head)
}

/// Keeps what was sent, as it comes: what it is, is read from its bytes, not from its name; more than the most one may send
/// is not taken.
pub(crate) async fn upload(visit: Visit, upload: Upload) -> Result<Created<File>> {
    let cx = visit.context();
    let files: Arc<Files> = cx.shared()?;
    let account = visit.caller().account()?;
    let sending = room::enter(&files, account).await?;
    // How much came, once all has: the row says it.
    let (mut sent, size) = arriving(upload.body, sending, 0..=files.in_one() as u64);
    let head = head_of(&mut sent).await?;
    let told = files.by_head(&head)?;
    let id = Id::<File>::new(roka_values::made(cx.now()));
    let (name, kind) = (clean(&upload.name), told.unwrap_or("application/zip"));
    // Written down before it is there: whatever becomes of it from here on, what nobody has a use for is found and goes.
    visit
        .transaction_as("files.send", |tx| {
            let (name, files) = (name.clone(), files.clone());
            async move {
                no_more_loose(&tx, &files, account, 0).await?;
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
        let mut whole = looked_at(
            &files,
            (id, cx.now()),
            name,
            told,
            usize::try_from(size.load(Ordering::Relaxed)).unwrap_or(usize::MAX),
        )
        .await?;
        if files.scans() {
            let is = &whole;
            let is_worth = cx
                .transaction(visit.caller(), &quiet("files.send"), |tx| async move {
                    is.is_whole(&tx, true).await
                })
                .await?;
            comes_of(&visit, &files, &mut whole.file, is_worth).await?;
        } else {
            let db = cx.write.get().await?;
            if db.execute(WHOLE, &whole.with()).await? == 0 {
                return Err(Refusal::not_found().into());
            }
        }
        Result::Ok(whole)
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
pub(crate) struct Whole {
    pub file: File,
    /// Since when it is there, and nothing has it.
    at: Timestamp,
    /// The type of the small one of a picture.
    small: Option<&'static str>,
}

/// Says of the row of one that it is whole.
const WHOLE: &str = "UPDATE roka_files.file SET name = $2, type = $3, size = $4, width = $5, height = $6, small = $7, sent_at = $8, said = NULL, mark = NULL, upload = NULL WHERE id = $1 AND size IS NULL AND NOT goes";

impl Whole {
    /// Says so of its row, and has it checked for viruses where that is done. Whether what comes of that is worth waiting for.
    pub(crate) async fn is_whole(&self, tx: &Tx, scans: bool) -> Result<bool> {
        if tx.execute(WHOLE, &self.with()).await? == 0 {
            return Err(Refusal::not_found().into());
        }
        if !scans {
            return Ok(false);
        }
        let size = self.file.size.unwrap_or_default();
        virus::is_whole(tx, self.file.id.uuid(), size, true).await
    }
    fn with(&self) -> [&(dyn ToSql + Sync); 8] {
        let f = &self.file;
        [
            &f.id,
            &f.name,
            &f.r#type,
            &f.size,
            &f.width,
            &f.height,
            &self.small,
            &self.at,
        ]
    }
}

/// Looks at what is kept there as it came: what it is, and a picture is made anew, without what it says of where it was taken. It
/// is read whole only when its turn comes: what waits for it takes no memory.
pub(crate) async fn looked_at(
    files: &Files,
    (id, at_time): (Id<File>, Timestamp),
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
        held: None,
    };
    let Some((how, format)) = files.photos.zip(photo::format(kind)) else {
        return Ok(Whole {
            file: known(name, kind, size),
            at: at_time,
            small: None,
        });
    };
    if size > files.in_one() {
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
        at: at_time,
        small: Some(kept.small_kind),
    })
}

/// What one has here that no record has yet, with so many bytes more, is no more than one may have: whoever sends on and on fills the
/// disk for all. What is not whole counts as large as he said it will be.
pub(crate) async fn no_more_loose(
    tx: &Tx,
    files: &Files,
    account: Id<Account>,
    more: u64,
) -> Result<()> {
    let sql = "SELECT coalesce(sum(coalesce(size, said)), 0)::bigint FROM roka_files.file WHERE sent_by = $1 AND record_id IS NULL AND NOT kept AND NOT goes AND emptied_at IS NULL";
    let has: i64 = tx.scalar(sql, &[&account]).await?;
    let has = u64::try_from(has).unwrap_or_default();
    let most = if tx.caller().guest {
        files.loose_of_guests
    } else {
        files.loose
    } as u64;
    if has >= most || has + more > most {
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
