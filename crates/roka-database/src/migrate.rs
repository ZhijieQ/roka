use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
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

/// Looks at what the files do while they run.
pub trait Watches: Sync {
    /// Before the first of those that have not run.
    fn before<'a>(&'a self, db: &'a tokio_postgres::Client) -> BoxFuture<'a, Result<()>>;
    /// Behind each that runs in a transaction, in the same: with an error nothing of the file is done.
    fn ran<'a>(
        &'a self,
        db: &'a tokio_postgres::Transaction<'a>,
        sql: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
}

/// The oldest PostgreSQL the statements of Roka are written for.
const OLDEST: i32 = 16;

/// Refuses a database that is too old: otherwise the first statement it does not know would say it, in the middle of something.
pub(crate) async fn new_enough(db: &impl GenericClient) -> Result<()> {
    let sql =
        "SELECT current_setting('server_version_num')::integer, current_setting('server_version')";
    let doing = || "ask the version of the database".to_owned();
    let row = db.query_one(sql, &[]).await.doing(doing)?;
    let (number, said): (i32, String) =
        (row.try_get(0).doing(doing)?, row.try_get(1).doing(doing)?);
    too_old(number, &said).map_or(Ok(()), |why| Err(Error::Wrong(why)))
}

fn too_old(number: i32, said: &str) -> Option<String> {
    (number / 10_000 < OLDEST).then(|| {
        format!("the database is PostgreSQL {said}, and this program needs {OLDEST} or later: nothing was done")
    })
}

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
    all_through(url, sets, runs, None, None).await
}
/// The same, and somebody looks at what each file does before it is committed.
pub async fn migrate_watched(
    url: &str,
    sets: &[Set],
    runs: &[&str],
    watches: &dyn Watches,
) -> Result<()> {
    all_through(url, sets, runs, None, Some(watches)).await
}

/// Runs them all on an empty database, and says which of them would hold up whoever works with a table that is there already and
/// has grown: where nobody can write to a table while one is read whole, or all of it is written anew. Seen by what the database
/// did, not by what the file says; nothing need be in the tables. `released` are the last file of each set that is installed
/// somewhere, `shop/0004_paid.sql`: what comes after them is looked at, and of a set that is not named nothing, for its tables are
/// new. A line `-- may lock shop.stores: why` in a file lets that be.
pub async fn what_blocks(url: &str, sets: &[Set], released: &[&str]) -> Result<Vec<String>> {
    let of = |last: &&str| {
        let (set, file) = last.split_once('/')?;
        let set = sets.iter().find(|one| one.name == set)?;
        let nth = set.files.iter().position(|one| one.name == file)?;
        Some((set.name, nth))
    };
    let mut known = HashMap::new();
    for last in released {
        let (set, nth) =
            of(last).ok_or_else(|| Error::Wrong(format!("there is no migration {last}")))?;
        known.insert(set, nth);
    }
    let mut watch = Watch {
        released: known,
        found: Vec::new(),
    };
    all_through(url, sets, &[], Some(&mut watch), None).await?;
    Ok(watch.found)
}

struct Watch<'a> {
    /// Of each set the last file that is installed somewhere.
    released: HashMap<&'a str, usize>,
    found: Vec<String>,
}

async fn all_through(
    url: &str,
    sets: &[Set],
    runs: &[&str],
    mut watch: Option<&mut Watch<'_>>,
    watches: Option<&dyn Watches>,
) -> Result<()> {
    let mut db = open::single(url).await?;
    new_enough(&db).await?;
    let doing = || "migrate".to_owned();
    db.batch_execute("SET roka.old = 'migrates'")
        .await
        .doing(doing)?;
    // The lock goes with the connection. Asked for again and again: one who waits for it within a statement is himself waited for by
    // an index made CONCURRENTLY, which is of whom he waits for.
    let turn = "SELECT pg_try_advisory_lock($1)";
    while !db
        .query_one(turn, &[&720_261_214_i64])
        .await
        .and_then(|row| row.try_get::<_, bool>(0))
        .doing(doing)?
    {
        tokio::time::sleep(TURNS).await;
    }
    db.batch_execute(KEPT).await.doing(doing)?;
    let pending = pending(&db, sets).await?;
    if let Some(watches) = watches.filter(|_| !pending.is_empty()) {
        watches.before(&db).await?;
    }
    for (set, file) in pending {
        let what = || format!("migrate {}/{}", set.name, file.name);
        if file.sql.lines().next().map(str::trim_end) == Some(ALONE) {
            without_broken(&db, file).await.doing(what)?;
            db.batch_execute(file.sql).await.doing(what)?;
            record(&db, set, file).await.doing(what)?;
        } else {
            let nth = set.files.iter().position(|one| one.name == file.name);
            let mut found = match watch.as_deref_mut() {
                Some(w)
                    if w.released
                        .get(set.name)
                        .is_some_and(|last| nth > Some(*last)) =>
                {
                    Some(&mut w.found)
                }
                _ => None,
            };
            let begun = Instant::now();
            while !ran_through(&mut db, set, file, found.as_deref_mut(), watches).await? {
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

/// An index made CONCURRENTLY that broke off is there and serves nobody, and `IF NOT EXISTS` would leave it so: those the file names
/// are taken away before it runs.
async fn without_broken(
    db: &impl GenericClient,
    file: &File,
) -> std::result::Result<(), tokio_postgres::Error> {
    let sql = "SELECT c.relname::text, format('DROP INDEX CONCURRENTLY IF EXISTS %I.%I', n.nspname, c.relname)
      FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_namespace n ON n.oid = c.relnamespace
      WHERE NOT i.indisvalid AND c.relkind = 'i'";
    for row in db.query(sql, &[]).await? {
        let (name, gone): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let mut words = file.sql.split(|c: char| !c.is_alphanumeric() && c != '_');
        if words.any(|word| word == name) {
            db.batch_execute(&gone).await?;
        }
    }
    Ok(())
}

/// So long between two times it is asked whether the other program has done migrating.
const TURNS: Duration = Duration::from_millis(200);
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
    found: Option<&mut Vec<String>>,
    watches: Option<&dyn Watches>,
) -> Result<bool> {
    let doing = || format!("migrate {}/{}", set.name, file.name);
    let tx = db.transaction().await.doing(doing)?;
    let ran = async {
        tx.batch_execute(WAITS).await.doing(doing)?;
        if let Some(found) = found {
            let before = tables(&tx).await.doing(doing)?;
            tx.batch_execute(file.sql).await.doing(doing)?;
            let after = tables(&tx).await.doing(doing)?;
            let told = blocked(&before, &after, file.sql);
            found.extend(told.map(|why| format!("{}/{}: {why}", set.name, file.name)));
        } else {
            tx.batch_execute(file.sql).await.doing(doing)?;
        }
        if let Some(watches) = watches {
            watches.ran(&tx, file.sql).await.map_err(|error| {
                if let Error::Wrong(why) = error {
                    return Error::Wrong(format!("{}: {why}", doing()));
                }
                error
            })?;
        }
        record(&tx, set, file).await.doing(doing).map(drop)
    };
    match ran.await {
        Ok(()) => tx.commit().await.doing(doing).map(|()| true),
        Err(error)
            if error
                .db()
                .is_some_and(|db| *db.code() == SqlState::LOCK_NOT_AVAILABLE) =>
        {
            tx.rollback().await.doing(doing).map(|()| false)
        }
        Err(error) => Err(error),
    }
}

/// Says what this program needs and the database has not run: a program does not serve on
/// tables older than it expects. Newer ones are fine: an upgrade migrates before the old program stops.
pub async fn behind(db: &impl GenericClient, sets: &[Set]) -> Result<Vec<String>> {
    new_enough(db).await?;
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

/// What has run of these sets that this program does not have: a later one has been here, and it is being replaced.
pub async fn ahead(db: &impl GenericClient, sets: &[Set]) -> Result<Vec<String>> {
    let there = ran(db).await?.into_iter();
    let ours = |one: &String| {
        let known = |set: &Set| {
            let name = one.strip_prefix(set.name)?.strip_prefix('/')?;
            Some(set.files.iter().any(|file| file.name == name))
        };
        sets.iter().find_map(known) == Some(false)
    };
    Ok(there.filter(ours).collect())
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
                        "migrations: {}/{} has run on this database and was changed since: write a new file for the change. Where it was rewritten on purpose, before anything was delivered, make the database anew",
                        set.name, file.name
                    )));
                }
            }
        }
    }
    Ok(pending)
}

/// How a table stands: where it lies, how often this connection has read it whole, and whether it keeps others from writing to it.
struct Stands {
    name: String,
    lies: u32,
    read: i64,
    held: bool,
}

/// All tables, by what the database knows them by.
async fn tables(
    db: &impl GenericClient,
) -> std::result::Result<HashMap<u32, Stands>, tokio_postgres::Error> {
    let sql = "SELECT c.oid, c.oid::regclass::text, c.relfilenode, pg_stat_get_xact_numscans(c.oid),
        EXISTS (SELECT FROM pg_locks l WHERE l.relation = c.oid AND l.pid = pg_backend_pid() AND l.granted
          AND l.mode IN ('ShareLock', 'ShareRowExclusiveLock', 'ExclusiveLock', 'AccessExclusiveLock'))
      FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
      WHERE c.relkind = 'r' AND n.nspname !~ '^(pg_|information_schema)'";
    let rows = db.query(sql, &[]).await?;
    let one = |row: &tokio_postgres::Row| {
        let stands = Stands {
            name: row.try_get(1)?,
            lies: row.try_get(2)?,
            read: row.try_get(3)?,
            held: row.try_get(4)?,
        };
        Ok((row.try_get(0)?, stands))
    };
    rows.iter().map(one).collect()
}

/// What of the tables that were there before a file would hold others up for as long as they are large.
fn blocked<'a>(
    before: &'a HashMap<u32, Stands>,
    after: &'a HashMap<u32, Stands>,
    sql: &'a str,
) -> impl Iterator<Item = String> + 'a {
    let let_be = move |name: &str| {
        let mut lines = sql.lines().filter_map(|l| l.strip_prefix("-- may lock "));
        lines.any(|l| {
            l.split_once(':')
                .is_some_and(|(table, why)| table == name && !why.trim().is_empty())
        })
    };
    let mut there: Vec<_> = before
        .iter()
        .filter_map(|(oid, was)| Some((was, after.get(oid)?)))
        .collect();
    there.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    let read: Vec<&str> = there
        .iter()
        .filter(|(was, is)| is.read > was.read)
        .map(|(_, is)| is.name.as_str())
        .collect();
    let read = read.join(", ");
    there.into_iter().filter_map(move |(was, is)| {
        if was.lies != is.lies {
            (!let_be(&was.name)).then(|| {
                format!(
                    "all of {} is written anew, and nobody reads or writes it meanwhile",
                    was.name
                )
            })
        } else if is.held && !read.is_empty() {
            (!let_be(&was.name)).then(|| {
                format!(
                    "nobody writes to {} while {read} is read whole: let the reading be a file of its own (NOT VALID, then VALIDATE; an index CONCURRENTLY)",
                    was.name
                )
            })
        } else {
            None
        }
    })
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
    hex::encode(aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        file.sql.as_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_that_is_too_old_is_told() {
        let told = too_old(150_004, "15.4 (Debian 15.4-1)");
        assert!(
            told.is_some_and(|why| why.contains("PostgreSQL 15.4") && why.contains("16 or later"))
        );
        assert_eq!(too_old(160_000, "16.0"), None);
        assert_eq!(too_old(180_001, "18.1"), None);
    }
}
