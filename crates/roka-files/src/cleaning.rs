//! What nobody has a use for goes.

use std::sync::Arc;

use anyhow::Context as _;
use futures_util::{StreamExt, stream};
use jiff::SignedDuration;
use roka_core::{Context, Due, Result};
use uuid::Uuid;

use crate::{Files, coming, small};

/// How many are taken away at once: each waits for the store.
const AT_ONCE: usize = 4;

/// What nothing has a day after it was sent goes: all of it, and past one that cannot.
pub(crate) async fn clean_up(due: Due) -> Result<()> {
    let cx = due.context();
    let files: Arc<Files> = cx.shared()?;
    let before = cx.now() - SignedDuration::from_hours(24);
    let rows = {
        let db = cx.write.get().await?;
        let sql = "SELECT id FROM roka_files.file WHERE record_id IS NULL AND sent_at < $1 ORDER BY sent_at";
        db.query(sql, &[&before]).await?
    };
    let ids: Vec<Uuid> = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<std::result::Result<_, _>>()?;
    stream::iter(ids)
        .for_each_concurrent(AT_ONCE, |id| {
            let files = &files;
            async move {
                if let Err(error) = remove(cx, files, id).await {
                    tracing::error!(error = format!("{error:#}"), file = %id, "what nothing has does not go");
                }
            }
        })
        .await;
    files.place.sweep().await?;
    if !files.place.is_put_to() {
        return Ok(());
    }
    // What was put to the address of one that was looked at already, or is gone, is nobody's.
    let put: Vec<Uuid> = files
        .place
        .list("direct-")
        .await?
        .into_iter()
        .filter_map(|(name, _)| name.strip_prefix("direct-")?.parse().ok())
        .collect();
    if !put.is_empty() {
        let db = cx.write.get().await?;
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
    Ok(())
}

/// First its row says that it goes: from then on nobody finds it or attaches it. Then its bytes go, while no connection is held;
/// then its row. What could not be removed is found again by the next round.
pub(crate) async fn remove(cx: &Context, files: &Files, id: Uuid) -> anyhow::Result<()> {
    let goes = "UPDATE roka_files.file SET goes = true, sent_at = '-infinity' WHERE id = $1 AND record_id IS NULL";
    if cx.write.get().await?.execute(goes, &[&id]).await? == 0 {
        return Ok(());
    }
    gone(cx, files, id).await
}

/// Takes away one whose row says that it goes.
pub(crate) async fn gone(cx: &Context, files: &Files, id: Uuid) -> anyhow::Result<()> {
    let cold = "SELECT cold IS NOT NULL FROM roka_files.file WHERE id = $1 AND goes";
    let row = cx.write.get().await?.query_opt(cold, &[&id]).await?;
    if row.map_or(Ok(false), |row| row.try_get(0))? {
        let cold = files
            .cold()
            .context("the second place of files is not set")?;
        cold.remove(&small(id)).await?;
        cold.remove(&id.to_string()).await?;
    }
    files.place.remove(&coming(id)).await?;
    let before = [&files.was, &files.cold_was];
    for place in before.into_iter().flatten().chain([&files.place]) {
        place.remove(&small(id)).await?;
        place.remove(&id.to_string()).await?;
    }
    let gone = "DELETE FROM roka_files.file WHERE id = $1 AND goes";
    cx.write.get().await?.execute(gone, &[&id]).await?;
    Ok(())
}
