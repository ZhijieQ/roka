//! Seals anew by the first key what an older one sealed: the second step of changing keys.

use roka_core::Context;
use roka_guard::Place;
use uuid::Uuid;

/// How many rows a transaction seals anew.
const AT_ONCE: i64 = 200;

/// What became of one place.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resealed {
    pub rows: u64,
    /// Those that no key there is opens: they are left as they are.
    pub shut: Vec<Uuid>,
}

/// Seals anew, a few hundred rows a transaction, all of a place that the first key did not seal; rows somebody holds just then
/// are taken on the next round. Stopped half way, it goes on from there when it is run again.
pub async fn rewrap(cx: &Context, place: &Place) -> anyhow::Result<Resealed> {
    let keys = &cx.keys;
    let first = keys.begins();
    let mut done = Resealed::default();
    loop {
        let mut db = cx.write.get().await?;
        let tx = db.transaction().await?;
        let sql = format!(
            "SELECT {id}, {column} FROM {table} WHERE {column} IS NOT NULL AND substring({column} FROM 1 FOR $1) <> $2 AND NOT ({id} = ANY ($3)) ORDER BY {id} LIMIT {AT_ONCE} FOR UPDATE SKIP LOCKED",
            id = place.id,
            column = place.column,
            table = place.table
        );
        let length = i32::try_from(first.len())?;
        let rows = tx.query(&sql, &[&length, &first, &done.shut]).await?;
        if rows.is_empty() {
            tx.commit().await?;
            return Ok(done);
        }
        let update = format!(
            "UPDATE {} SET {} = $2 WHERE {} = $1",
            place.table, place.column, place.id
        );
        for row in &rows {
            let (id, sealed): (Uuid, Vec<u8>) = (row.try_get(0)?, row.try_get(1)?);
            match keys.open(place, id, &sealed) {
                Ok(plain) => {
                    tx.execute(&update, &[&id, &keys.seal(place, id, &plain)?])
                        .await?;
                    done.rows += 1;
                }
                Err(error) => {
                    tracing::error!(%error, %place, %id, "sealed by no key there is");
                    done.shut.push(id);
                }
            }
        }
        tx.commit().await?;
    }
}

/// How many rows of a place are sealed by another key than the first.
pub async fn sealed_by_older(cx: &Context, place: &Place) -> anyhow::Result<i64> {
    let first = cx.keys.begins();
    let db = cx.write.get().await?;
    let sql = format!(
        "SELECT count(*) FROM {table} WHERE {column} IS NOT NULL AND substring({column} FROM 1 FOR $1) <> $2",
        column = place.column,
        table = place.table
    );
    Ok(db
        .query_one(&sql, &[&i32::try_from(first.len())?, &first])
        .await?
        .try_get(0)?)
}
