//! What nobody has a use for goes.

use std::sync::Arc;

use anyhow::Context as _;
use futures_util::{StreamExt, stream};
use jiff::SignedDuration;
use roka_core::{Context, Due, Result};
use uuid::Uuid;

use crate::{Files, held, small, unfinished::KEPT};

/// How many are taken away at once: each waits for the store.
const AT_ONCE: usize = 4;

/// What nothing has a day after it was sent goes, and what is still not whole some days after it was begun: all of it, and past one
/// that cannot. So does the content of what had a virus long enough.
pub(crate) async fn clean_up(due: Due) -> Result<()> {
    let cx = due.context();
    let files: Arc<Files> = cx.shared()?;
    let (before, begun) = (cx.now() - SignedDuration::from_hours(24), cx.now() - KEPT);
    held::clean_up(&due, &files).await?;
    let rows = {
        let db = cx.write.get().await?;
        let sql = "SELECT id FROM roka_files.file WHERE record_id IS NULL AND sent_at < $1 AND (said IS NULL OR sent_at < $2) ORDER BY sent_at";
        db.query(sql, &[&before, &begun]).await?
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
    for place in [Some(&files.place), files.was.as_ref()]
        .into_iter()
        .flatten()
    {
        place.sweep().await?;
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
    let row = {
        let sql = "SELECT cold IS NOT NULL, upload FROM roka_files.file WHERE id = $1 AND goes";
        let row = cx.write.get().await?.query_opt(sql, &[&id]).await?;
        row.map(|row| anyhow::Ok((row.try_get(0)?, row.try_get(1)?)))
    };
    let (is_cold, upload): (bool, Option<String>) = row.transpose()?.unwrap_or_default();
    bytes_go(files, id, is_cold, upload.as_deref()).await?;
    let gone = "DELETE FROM roka_files.file WHERE id = $1 AND goes";
    cx.write.get().await?.execute(gone, &[&id]).await?;
    Ok(())
}

/// Takes the bytes of one away, wherever they are.
pub(crate) async fn bytes_go(
    files: &Files,
    id: Uuid,
    is_cold: bool,
    upload: Option<&str>,
) -> anyhow::Result<()> {
    if is_cold {
        let cold = files
            .cold()
            .context("the second place of files is not set")?;
        cold.remove(&small(id)).await?;
        cold.remove(&id.to_string()).await?;
    }
    let before = [&files.was, &files.cold_was];
    for place in before.into_iter().flatten().chain([&files.place]) {
        place.let_parts_go(&id.to_string(), upload).await?;
        place.remove(&small(id)).await?;
        place.remove(&id.to_string()).await?;
    }
    Ok(())
}
