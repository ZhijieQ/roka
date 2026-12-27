//! What the system itself keeps: what it made or fetched.

use std::sync::Arc;

use bytes::Bytes;
use futures_util::{TryStreamExt, stream};
use roka_core::{Account, Context, Error, Id, Result, refuse};

use crate::{
    File, Files, MADE, clean,
    virus::{Held, is_whole, quiet},
};

/// Keeps bytes the system itself made or fetched (an export, a report it drew, a picture it was given the address of) as a file of
/// `by`, of the type it says: loose, as one just sent is, until a transaction attaches it to a record ([`Attach`]); one that is
/// not attached goes after a day. Not looked at as a picture: kept as it is. Only of a type that is taken ([`Files::types`]) or
/// that the system writes ([`MADE`]): `file_type_not_kept` otherwise.
///
/// The bytes come as a stream and go on as they come: an export of gigabytes is never whole in memory. What the system makes has
/// no upper size ([`Files::largest`] is for what people send); the store keeps it whole or not at all.
///
/// What it was given from outside goes by [`fetched`].
pub async fn keep<S>(
    cx: &Context,
    by: Id<Account>,
    name: &str,
    r#type: &'static str,
    bytes: S,
) -> Result<File>
where
    S: futures_util::Stream<Item = anyhow::Result<Bytes>> + Send + Unpin,
{
    put(cx, by, (name, r#type), bytes, false).await
}

/// The same of bytes that came from another system or an address somebody gave: they are checked for viruses as what people send is, and
/// until then nobody has them ([`File::held`]).
pub async fn fetched<S>(
    cx: &Context,
    by: Id<Account>,
    name: &str,
    r#type: &'static str,
    bytes: S,
) -> Result<File>
where
    S: futures_util::Stream<Item = anyhow::Result<Bytes>> + Send + Unpin,
{
    put(cx, by, (name, r#type), bytes, true).await
}

async fn put<S>(
    cx: &Context,
    by: Id<Account>,
    (name, r#type): (&str, &'static str),
    bytes: S,
    outside: bool,
) -> Result<File>
where
    S: futures_util::Stream<Item = anyhow::Result<Bytes>> + Send + Unpin,
{
    let files: Arc<Files> = cx.shared()?;
    if !files.types.contains(&r#type) && !MADE.contains(&r#type) {
        return Err(refuse("file_type_not_kept"));
    }
    let mut file = File {
        id: Id::new(roka_values::made(cx.now())),
        name: clean(name),
        r#type: r#type.to_owned(),
        size: None,
        width: None,
        height: None,
        held: None,
    };
    // Written down before it is there, as an upload is: whatever becomes of it, what nobody has a use for goes.
    let caller = roka_core::Caller::system("files.keep");
    cx.transaction(&caller, &roka_core::Action::new("files.keep"), |tx| {
        let file = file.clone();
        async move {
            tx.execute(
                "INSERT INTO roka_files.file (id, name, type, sent_by, sent_at, kept, outside) VALUES ($1, $2, $3, $4, $5, true, $6)",
                &[&file.id, &file.name, &file.r#type, &by, &tx.now(), &outside],
            )
            .await?;
            tx.about("file", file.id);
            Ok(())
        }
    })
    .await?;
    let id = file.id.uuid();
    let counted = std::sync::atomic::AtomicU64::new(0);
    let counting = bytes.inspect_ok(|some| {
        counted.fetch_add(some.len() as u64, std::sync::atomic::Ordering::Relaxed);
    });
    files.place.put(&id.to_string(), counting).await?;
    let size = i64::try_from(counted.into_inner()).unwrap_or(i64::MAX);
    file.size = Some(size);
    let whole = "UPDATE roka_files.file SET size = $2 WHERE id = $1";
    if outside && files.scans() {
        cx.transaction(&caller, &quiet("files.keep"), |tx| async move {
            tx.execute(whole, &[&id, &size]).await?;
            is_whole(&tx, id, size, false).await
        })
        .await?;
        file.held = Some(Held::checking());
    } else {
        let db = cx.write.get().await?;
        db.execute(whole, &[&id, &size]).await?;
    }
    Ok(file)
}

/// Bytes that are whole already, as the stream [`keep`] takes.
pub fn whole(
    bytes: impl Into<Bytes>,
) -> impl futures_util::Stream<Item = anyhow::Result<Bytes>> + Send + Unpin {
    stream::iter([Ok(bytes.into())])
}

/// Pages made one after the other (an export read from the database a page at a time), as the stream [`keep`] takes: `next` is
/// asked for the page after `from` when the store is ready for it, and says what comes after that page, or that there is none.
/// Only one page is in memory at a time.
pub fn pages<S, F, Fut>(
    from: S,
    next: F,
) -> impl futures_util::Stream<Item = anyhow::Result<Bytes>> + Send + Unpin
where
    S: Send + 'static,
    F: FnMut(S) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Option<(Bytes, S)>>> + Send + 'static,
{
    let mut next = next;
    Box::pin(stream::try_unfold(from, move |at| {
        let page = next(at);
        async move { page.await.map_err(Error::into_anyhow) }
    }))
}
