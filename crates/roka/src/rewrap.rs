//! Seals anew by the first key what an older one sealed: the second step of changing keys.

use roka_core::{Behind, Context, Error};
use roka_database::{Ask, Batch, Got, Mode, Param, Tx};
use roka_guard::{MARK, Place};
use uuid::Uuid;

use crate::Program;

/// How many rows a transaction seals anew.
const AT_ONCE: i64 = 200;

/// What became of one place.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resealed {
    pub rows: u64,
    /// Those that no key there is opens: they are left as they are.
    pub shut: Vec<Uuid>,
}

impl Program {
    /// Seals anew by the first key what older ones sealed, wherever something is kept sealed.
    pub async fn seal_anew(&self) -> anyhow::Result<Vec<(Place, Resealed)>> {
        let mut all = Vec::new();
        for place in self.cx.keys.places() {
            let done = rewrap(&self.cx, &place).await?;
            all.push((place, done));
        }
        // What is pressed is written anew a block at a time; one in which something stays shut is not begun again.
        let mut left: Vec<i64> = Vec::new();
        while let Some((id, block)) = Behind::Keys
            .write_next(&self.cx, &left)
            .await
            .map_err(Error::into_anyhow)?
        {
            add(&mut all, &block);
            if !block.shut.is_empty() {
                tracing::error!(
                    block = id,
                    "something in a block is sealed by no key there is"
                );
                left.push(id);
            }
        }
        let mut left: Vec<Uuid> = Vec::new();
        while let Some((id, one)) = roka_core::seal_deleted(&self.cx, &left)
            .await
            .map_err(Error::into_anyhow)?
        {
            add(&mut all, &one);
            if !one.shut.is_empty() {
                tracing::error!(%id, "something that was deleted is sealed by no key there is");
                left.push(id);
            }
        }
        Ok(all)
    }

    /// How many values are sealed by another key than the first, and how many blocks have any in them.
    pub async fn sealed_by_older(&self) -> anyhow::Result<(i64, i64)> {
        let mut older = 0;
        for place in self.cx.keys.places() {
            older += sealed_by_older(&self.cx, &place).await?;
        }
        let behind = Behind::Keys.count(&self.cx).await;
        Ok((older, behind.map_err(Error::into_anyhow)?))
    }
}

fn add(all: &mut [(Place, Resealed)], block: &roka_core::Resealed) {
    for (place, done) in all {
        let its = block.done.iter().filter(|(at, _)| at == place);
        done.rows += its.map(|(_, n)| n).sum::<u64>();
        let shut = block.shut.iter().filter(|(at, _)| at == place);
        done.shut.extend(shut.map(|(_, id)| *id));
    }
}

/// Seals anew, a few hundred rows a transaction, all of a place that the first key did not seal; rows somebody holds just then
/// are taken on the next round. Stopped half way, it goes on from there when it is run again.
async fn rewrap(cx: &Context, place: &Place) -> anyhow::Result<Resealed> {
    let keys = &cx.keys;
    let first = keys.begins();
    let mut done = Resealed::default();
    loop {
        let tx = Tx::begin(&cx.write, Mode::Write).await?;
        let sql = format!(
            "SELECT {id}, {column} FROM {table} WHERE {column} IS NOT NULL AND substring({column} FROM 1 FOR $1) <> $2 AND NOT ({id} = ANY ($3)) ORDER BY {id} LIMIT {AT_ONCE} FOR UPDATE SKIP LOCKED",
            id = place.id,
            column = place.column,
            table = place.table
        );
        let mut turn = Batch::default();
        turn.read("nothing moves", roka_core::NOTHING_MOVES, Vec::new());
        let length = i32::try_from(first.len())?;
        let ask = Ask {
            sql: &sql,
            with: &[&length, &first, &done.shut],
            rows: true,
        };
        let rows = tx.ask(turn, ask).await?.pop();
        let rows = rows.map(Got::rows).unwrap_or_default();
        if rows.is_empty() {
            return Ok(done);
        }
        let mark = match place.marked {
            true => format!(", {}{MARK} = $3", place.column),
            false => String::new(),
        };
        let update = format!(
            "UPDATE {} SET {} = $2{mark} WHERE {} = $1",
            place.table, place.column, place.id
        );
        let mut last = Batch::default();
        let old_too = "SELECT set_config('roka.old', 'forgets', true)";
        last.read("what is old too", old_too, Vec::new());
        for row in &rows {
            let (id, sealed): (Uuid, Vec<u8>) = (row.try_get(0)?, row.try_get(1)?);
            match keys.open(place, id, &sealed) {
                Ok(plain) => {
                    let mut with: Vec<Param> =
                        vec![Box::new(id), Box::new(keys.seal(place, id, &plain)?)];
                    if place.marked {
                        with.push(Box::new(keys.mark(place, &String::from_utf8_lossy(&plain))));
                    }
                    last.change("seal anew", Some(1), update.clone(), with);
                    done.rows += 1;
                }
                Err(error) => {
                    tracing::error!(%error, %place, %id, "sealed by no key there is");
                    done.shut.push(id);
                }
            }
        }
        tx.commit(last).await?;
    }
}

/// How many rows of a place are sealed by another key than the first.
async fn sealed_by_older(cx: &Context, place: &Place) -> anyhow::Result<i64> {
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
