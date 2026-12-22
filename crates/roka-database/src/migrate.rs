use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tokio_postgres::{GenericClient, error::SqlState};

use crate::{Doing, Error, Result, open};

/// One SQL file of a [`Set`], put into the program when it is built.
#[derive(Clone, Copy, Debug)]
pub struct File {
    pub name: &'static str,
    pub sql: &'static str,
}

/// The migrations of one part of the program. Sets run in order: a module after those it needs.
#[derive(Clone, Copy, Debug)]
pub struct Set {
    pub name: &'static str,
    pub files: &'static [File],
}

/// The first line of a file whose statements cannot run in a transaction (an index made CONCURRENTLY). It has one
/// statement and is written so that it can be run again: breaking off in it leaves no record that it ran.
const ALONE: &str = "-- no transaction";

/// Where what ran is kept: it goes into a database before the first migration. Who keeps copies of migrated databases names
/// them after it as well as after the migrations.
pub const KEPT: &str = "SET client_min_messages = warning;
     CREATE SCHEMA IF NOT EXISTS roka_migrations;
     CREATE TABLE IF NOT EXISTS roka_migrations.ran (
       part text NOT NULL, name text NOT NULL, hash text NOT NULL, at timestamptz NOT NULL DEFAULT now(),
       PRIMARY KEY (part, name)
     )";

/// Runs what has not run yet, each file in a transaction with the record that it ran. Two programs doing so at once take
/// turns. While the program goes on beside it, a file that finds a table in use lets go of all it holds and is run again. `runs` are the logins of the running program: they may read how far the migrations are.
pub async fn migrate(url: &str, sets: &[Set], runs: &[&str]) -> Result<()> {
    let mut db = open::single(url).await?;
    let doing = || "migrate".to_owned();
    // The lock goes with the connection.
    db.execute("SELECT pg_advisory_lock($1)", &[&720_261_214_i64])
        .await
        .doing(doing)?;
    db.batch_execute(KEPT).await.doing(doing)?;
    for (set, file) in pending(&db, sets).await? {
        let what = || format!("migrate {}/{}", set.name, file.name);
        if file.sql.lines().next().map(str::trim_end) == Some(ALONE) {
            db.batch_execute(file.sql).await.doing(what)?;
            record(&db, set, file).await.doing(what)?;
        } else {
            let begun = Instant::now();
            while !ran_through(&mut db, set, file).await.doing(what)? {
                if begun.elapsed() > GIVEN_UP {
                    return Err(Error::Wrong(format!(
                        "migrate {}/{}: a table it changes was in use all the time; nothing of the file is done, run it again",
                        set.name, file.name
                    )));
                }
                tokio::time::sleep(BETWEEN).await;
            }
        }
    }
    // The running program reads how far the migrations are before it serves (behind), and changes nothing of them.
    for role in runs {
        let grant = "SELECT format('GRANT USAGE ON SCHEMA roka_migrations TO %1$I; GRANT SELECT ON roka_migrations.ran TO %1$I', $1::text)";
        let grant: String = db
            .query_one(grant, &[role])
            .await
            .and_then(|r| r.try_get(0))
            .doing(doing)?;
        db.batch_execute(&grant).await.doing(doing)?;
    }
    Ok(())
}

/// So long one file waits for a table somebody works with: whoever comes after it waits behind it.
const WAITS: &str = "SET LOCAL lock_timeout = '3s'";
/// So long the others have the table before it asks again.
const BETWEEN: Duration = Duration::from_secs(1);
const GIVEN_UP: Duration = Duration::from_mins(5);

/// Runs a file and writes down that it ran, both or neither: false where a table it changes was in use.
async fn ran_through(
    db: &mut tokio_postgres::Client,
    set: &Set,
    file: &File,
) -> std::result::Result<bool, tokio_postgres::Error> {
    let tx = db.transaction().await?;
    let ran = async {
        tx.batch_execute(WAITS).await?;
        tx.batch_execute(file.sql).await?;
        record(&tx, set, file).await
    };
    match ran.await {
        Ok(_) => tx.commit().await.map(|()| true),
        Err(e) if e.code() == Some(&SqlState::LOCK_NOT_AVAILABLE) => {
            tx.rollback().await.map(|()| false)
        }
        Err(e) => Err(e),
    }
}

/// Says what this program needs and the database has not run: a program does not serve on
/// tables older than it expects. Newer ones are fine: an upgrade migrates before the old program stops.
pub async fn behind(db: &impl GenericClient, sets: &[Set]) -> Result<Vec<String>> {
    Ok(pending(db, sets)
        .await?
        .into_iter()
        .map(|(set, file)| format!("{}/{}", set.name, file.name))
        .collect())
}

/// What has run, `part/file`.
pub async fn ran(db: &impl GenericClient) -> Result<Vec<String>> {
    let sql = "SELECT part || '/' || name FROM roka_migrations.ran ORDER BY at, 1";
    let rows = db.query(sql, &[]).await;
    let rows = rows.doing(|| "migrations".to_owned())?;
    let one = |row: &tokio_postgres::Row| row.try_get(0).doing(|| "migrations".to_owned());
    rows.iter().map(one).collect()
}

/// What has not run, in order. A file that ran and reads differently now is an error: deployments would come to differ
/// without anybody knowing.
async fn pending<'a>(db: &impl GenericClient, sets: &'a [Set]) -> Result<Vec<(&'a Set, &'a File)>> {
    let there: bool = db
        .query_one("SELECT to_regclass('roka_migrations.ran') IS NOT NULL", &[])
        .await
        .and_then(|row| row.try_get(0))
        .doing(|| "migrations".to_owned())?;
    let mut ran = HashMap::new();
    if there {
        let rows = db
            .query("SELECT part, name, hash FROM roka_migrations.ran", &[])
            .await
            .doing(|| "migrations".to_owned())?;
        for row in rows {
            let read = || "migrations".to_owned();
            let part: String = row.try_get(0).doing(read)?;
            let name: String = row.try_get(1).doing(read)?;
            let hash: String = row.try_get(2).doing(read)?;
            ran.insert((part, name), hash);
        }
    }
    let mut pending = Vec::new();
    for set in sets {
        for file in set.files {
            match ran.get(&(set.name.to_owned(), file.name.to_owned())) {
                None => pending.push((set, file)),
                Some(hash) if *hash == hash_of(file) => {}
                Some(_) => {
                    return Err(Error::Wrong(format!(
                        "migrations: {}/{} has run and was changed since: write a new file",
                        set.name, file.name
                    )));
                }
            }
        }
    }
    Ok(pending)
}

async fn record(
    db: &impl GenericClient,
    set: &Set,
    file: &File,
) -> std::result::Result<u64, tokio_postgres::Error> {
    db.execute(
        "INSERT INTO roka_migrations.ran (part, name, hash) VALUES ($1, $2, $3)",
        &[&set.name, &file.name, &hash_of(file)],
    )
    .await
}

fn hash_of(file: &File) -> String {
    hex::encode(Sha256::digest(file.sql.as_bytes()))
}
