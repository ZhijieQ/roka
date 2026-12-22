//! What nobody has a use for goes.

use std::sync::Arc;

use futures_util::{StreamExt, stream};
use jiff::SignedDuration;
use roka_core::{Context, Result};
use uuid::Uuid;

use crate::{Files, coming, small};

/// How many are taken away at once: each waits for the store.
const AT_ONCE: usize = 4;

/// What nothing has a day after it was sent goes: all of it, and past one that cannot.
pub(crate) async fn clean_up(cx: Context) -> Result<()> {
    let files: Arc<Files> = cx.shared()?;
    let before = cx.now() - SignedDuration::from_hours(24);
    let rows = {
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let sql = "SELECT id FROM roka_files.file WHERE record_id IS NULL AND sent_at < $1 ORDER BY sent_at";
        db.query(sql, &[&before]).await?
    };
    let ids: Vec<Uuid> = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<std::result::Result<_, _>>()?;
    stream::iter(ids)
        .for_each_concurrent(AT_ONCE, |id| {
            let (cx, files) = (&cx, &files);
            async move {
                if let Err(error) = remove(cx, files, id).await {
                    tracing::error!(error = format!("{error:#}"), file = %id, "what nothing has does not go");
                }
            }
        })
        .await;
    // What was put to the address of one that was looked at already, or is gone, is nobody's.
    let put: Vec<Uuid> = files
        .place
        .list("direct-")
        .await?
        .into_iter()
        .filter_map(|(name, _)| name.strip_prefix("direct-")?.parse().ok())
        .collect();
    if !put.is_empty() {
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        let sql = "SELECT id FROM unnest($1::uuid[]) AS put (id) WHERE NOT EXISTS (SELECT FROM roka_files.file f WHERE f.id = put.id AND f.size IS NULL)";
        for row in db.query(sql, &[&put]).await? {
            let name = coming(row.try_get(0)?);
            if let Err(error) = files.place.remove(&name).await {
                tracing::error!(
                    error = format!("{error:#}"),
                    name,
                    "what nothing has does not go"
                );
            }
        }
    }
    files.place.sweep().await?;
    Ok(())
}

/// The row first, and for good only once the bytes are gone: what would attach it waits, and then does not find it; and what could
/// not be removed is found again.
pub(crate) async fn remove(cx: &Context, files: &Files, id: Uuid) -> anyhow::Result<()> {
    let tx = roka_database::Tx::begin(&cx.write, roka_database::Mode::Write).await?;
    let mut batch = roka_database::Batch::default();
    let sql = "DELETE FROM roka_files.file WHERE id = $1 AND record_id IS NULL RETURNING id";
    batch.read("files", sql, vec![Box::new(id)]);
    let gone = tx.send(batch).await?.pop().map(roka_database::Got::rows);
    if gone.is_some_and(|rows| !rows.is_empty()) {
        files.place.remove(&small(id)).await?;
        files.place.remove(&coming(id)).await?;
        files.place.remove(&id.to_string()).await?;
    }
    tx.commit(roka_database::Batch::default()).await?;
    Ok(())
}
