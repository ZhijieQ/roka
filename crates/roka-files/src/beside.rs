//! For what works beside the program on its database, such as backups: which files there are. They ask here and do not read the
//! tables.

use futures_util::TryStreamExt;
use roka_core::Context;
use uuid::Uuid;

/// A file that is whole, as it is kept: under its id, and its small one under [`small_name`] where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub id: Uuid,
    pub size: u64,
    pub small: bool,
    /// It is read from the second place (APP_FILES_COLD).
    pub cold: bool,
}

/// What the small one of a picture is called where the files are.
pub fn small_name(id: Uuid) -> String {
    crate::small(id)
}

/// The files that are whole in this database, by id, without those whose content was taken away; none in one without the tables. One read, for a backup in one moment.
pub async fn kept(db: &roka_database::Client) -> anyhow::Result<Vec<Kept>> {
    let there = "SELECT to_regclass('roka_files.file') IS NOT NULL";
    if !db.query_one(there, &[]).await?.try_get::<_, bool>(0)? {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, size, small IS NOT NULL, coalesce(cold IN ('comes', 'there'), false) FROM roka_files.file WHERE size IS NOT NULL AND NOT goes AND emptied_at IS NULL ORDER BY id";
    let none: [&str; 0] = [];
    let rows = std::pin::pin!(db.query_raw(sql, none).await?);
    rows.map_err(anyhow::Error::from)
        .and_then(async |row| {
            Ok(Kept {
                id: row.try_get(0)?,
                size: row.try_get::<_, i64>(1)?.unsigned_abs(),
                small: row.try_get(2)?,
                cold: row.try_get(3)?,
            })
        })
        .try_collect()
        .await
}

/// Says of all files that they are where all are kept: once they were put back there, and there is no second place.
pub async fn all_in_one(db: &roka_database::Client) -> anyhow::Result<()> {
    let sql = "DO $$ BEGIN IF to_regclass('roka_files.file') IS NOT NULL AND EXISTS (SELECT FROM pg_attribute WHERE attrelid = to_regclass('roka_files.file') AND attname = 'cold') THEN UPDATE roka_files.file SET cold = NULL WHERE cold IS NOT NULL; END IF; END $$";
    Ok(db.batch_execute(sql).await?)
}

/// Whether the file is still there: one nobody used may have gone meanwhile, or what was in it.
pub async fn still(cx: &Context, id: Uuid) -> anyhow::Result<bool> {
    let db = cx.write.get().await?;
    let sql = "SELECT EXISTS (SELECT 1 FROM roka_files.file WHERE id = $1 AND NOT goes AND emptied_at IS NULL)";
    Ok(db.query_one(sql, &[&id]).await?.try_get(0)?)
}
