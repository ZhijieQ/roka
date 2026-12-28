use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use tokio_postgres::{Client, GenericClient, error::SqlState};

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

/// What a file does that keeps others waiting for as long as a table is large.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holds {
    /// `shop/0004_paid.sql`
    pub file: String,
    /// The one they wait for.
    pub table: String,
    /// All of it is written anew: nobody reads it meanwhile. Otherwise nobody writes to it.
    pub anew: bool,
    /// What is read whole meanwhile.
    pub read: Vec<String>,
}

impl std::fmt::Display for Holds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            file, table, read, ..
        } = self;
        if self.anew {
            return write!(
                f,
                "{file}: all of {table} is written anew, and nobody reads or writes it meanwhile"
            );
        }
        write!(
            f,
            "{file}: nobody writes to {table} while {} is read whole: let the reading be a file of its own (NOT VALID, then VALIDATE; an index CONCURRENTLY)",
            read.join(", ")
        )
    }
}

/// What a file does that the program before it cannot work with, while it runs beside or takes its place again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Apart {
    pub file: String,
    pub what: String,
}

impl std::fmt::Display for Apart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}, and the program before may go by it: let that be a version later, with a line `-- let go … since <the last file of the version that let go of it>`",
            self.file, self.what
        )
    }
}

/// What files that ran on tables with nothing in them were seen to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tried {
    pub holds: Vec<Holds>,
    pub apart: Vec<Apart>,
}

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
/// new. A line `-- may lock shop.stores: why` in a file lets that be. And which of them take away what the program before goes by: a line
/// `-- let go shop.stores.code since shop/0004_paid.sql` says that no program does that has this file.
pub async fn what_blocks(url: &str, sets: &[Set], released: &[&str]) -> Result<Tried> {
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
        released: Some(known),
        ..Watch::default()
    };
    all_through(url, sets, &[], Some(&mut watch), None).await?;
    Ok(watch.found)
}

/// Writes down in a copy with nothing in it how far the database it was made from is.
pub async fn ran_as_in(from: &Client, copy: &Client) -> Result<()> {
    let doing = || "copy how far the migrations are".to_owned();
    let sql = "SELECT coalesce(json_agg(r), '[]')::text FROM roka_migrations.ran r";
    let ran: String = from
        .query_one(sql, &[])
        .await
        .and_then(|row| row.try_get(0))
        .doing(doing)?;
    let sql = "INSERT INTO roka_migrations.ran
               SELECT * FROM json_populate_recordset(NULL::roka_migrations.ran, $1::text::json) ON CONFLICT DO NOTHING";
    copy.execute(sql, &[&ran]).await.doing(doing)?;
    Ok(())
}

/// Migrates a copy that has the tables of a database and nothing in them, and says of each file that had not run there what
/// [`what_blocks`] would, whatever the file lets be: how long it takes is for who knows how large the tables are.
pub async fn tried(url: &str, sets: &[Set], watches: Option<&dyn Watches>) -> Result<Tried> {
    let mut watch = Watch::default();
    all_through(url, sets, &[], Some(&mut watch), watches).await?;
    Ok(watch.found)
}

#[derive(Default)]
struct Watch<'a> {
    /// Of each set the last file that is installed somewhere; none: all that runs is looked at.
    released: Option<HashMap<&'a str, usize>>,
    /// The files the program before has.
    had: HashSet<String>,
    /// What that program finds in the database.
    knows: HashSet<String>,
    found: Tried,
}

impl Watch<'_> {
    fn looks_at(&self, set: &Set, file: &File) -> bool {
        let Some(released) = &self.released else {
            return true;
        };
        let nth = set.files.iter().position(|one| one.name == file.name);
        released.get(set.name).is_some_and(|last| nth > Some(*last))
    }

    async fn begins(&mut self, db: &Client, sets: &[Set], pending: &[(&Set, &File)]) -> Result<()> {
        for set in sets {
            for file in set.files {
                let ran = !pending
                    .iter()
                    .any(|(of, one)| of.name == set.name && one.name == file.name);
                if ran || (self.released.is_some() && !self.looks_at(set, file)) {
                    self.had.insert(format!("{}/{}", set.name, file.name));
                }
            }
        }
        let doing = || "look at what there is".to_owned();
        self.knows
            .extend(structure(db).await.doing(doing)?.into_keys());
        Ok(())
    }

    fn saw(&mut self, set: &Set, file: &File, before: &Structure, after: &Structure) -> Result<()> {
        if !self.looks_at(set, file) {
            self.knows.extend(after.keys().cloned());
            return Ok(());
        }
        let name = format!("{}/{}", set.name, file.name);
        let let_go = let_go(&name, file.sql)?;
        let let_go = |what: &str| {
            let_go
                .iter()
                .any(|(one, since)| *one == what && self.had.contains(*since))
        };
        let apart = apart(before, after, &self.knows, let_go);
        let said = file.sql.lines().filter_map(|l| l.strip_prefix(NOT_BESIDE));
        let said = said.map(|why| why.trim().to_owned());
        let all = apart.into_iter().chain(said).map(|what| Apart {
            file: name.clone(),
            what,
        });
        self.found.apart.extend(all.collect::<Vec<_>>());
        Ok(())
    }
}

/// So a file says what of it nobody sees in the tables: the same column means something else from now on.
const NOT_BESIDE: &str = "-- not beside the program before:";

/// `-- let go shop.stores.code since shop/0004_paid.sql`
fn let_go<'a>(file: &str, sql: &'a str) -> Result<Vec<(&'a str, &'a str)>> {
    let lines = sql.lines().filter_map(|l| l.strip_prefix("-- let go "));
    let said = |line: &'a str| {
        let (what, since) = line.rsplit_once(" since ").ok_or_else(|| {
            Error::Wrong(format!(
                "{file}: `-- let go {line}` does not say since which file: … since shop/0004_paid.sql"
            ))
        })?;
        Ok((what.trim(), since.trim()))
    };
    lines.map(said).collect()
}

/// By what SQL calls it: what it is, and whether nothing may be put in without it.
type Structure = BTreeMap<String, (String, bool)>;

async fn structure(
    db: &impl GenericClient,
) -> std::result::Result<Structure, tokio_postgres::Error> {
    let sql = "WITH own AS (SELECT oid, nspname FROM pg_namespace WHERE nspname !~ '^(pg_|information_schema)'),
        rel AS (SELECT c.oid, format('%s.%s', o.nspname, c.relname) AS name, c.relkind IN ('r', 'p') AS filled
          FROM pg_class c JOIN own o ON o.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'v', 'm', 'S'))
      SELECT name, 'there', false FROM rel
      UNION ALL SELECT rel.name || '.' || a.attname, format_type(a.atttypid, a.atttypmod),
          filled AND a.attnotnull AND NOT a.atthasdef AND a.attidentity = '' AND t.typdefault IS NULL
        FROM rel JOIN pg_attribute a ON a.attrelid = rel.oid AND a.attnum > 0 AND NOT a.attisdropped JOIN pg_type t ON t.oid = a.atttypid
      UNION ALL SELECT format('%s.%s(%s)', o.nspname, p.proname, pg_get_function_identity_arguments(p.oid)), pg_get_function_result(p.oid), false
        FROM pg_proc p JOIN own o ON o.oid = p.pronamespace
      UNION ALL SELECT DISTINCT format('%s (%s)%s', rel.name,
            (SELECT string_agg(pg_get_indexdef(i.indexrelid, k, true), ', ' ORDER BY k) FROM generate_series(1, i.indnkeyatts) k),
            ' where ' || pg_get_expr(i.indpred, i.indrelid)), 'one of each', false
        FROM pg_index i JOIN rel ON rel.oid = i.indrelid WHERE i.indisunique AND i.indisvalid";
    let rows = db.query(sql, &[]).await?;
    let one = |row: &tokio_postgres::Row| {
        let is: Option<String> = row.try_get(1)?;
        Ok((
            row.try_get(0)?,
            (is.unwrap_or_default(), row.try_get::<_, bool>(2)?),
        ))
    };
    rows.iter().map(one).collect()
}

/// What of the things the program before knows is not as it was.
fn apart(
    before: &Structure,
    after: &Structure,
    knows: &HashSet<String>,
    let_go: impl Fn(&str) -> bool,
) -> Vec<String> {
    let of = |name: &str| {
        if let Some((table, _)) = name.split_once(" (").filter(|(one, _)| !one.contains('(')) {
            return Some(table.to_owned());
        }
        let whole = name.split_once('(').map_or(name, |(all, _)| all);
        let (at, _) = whole.match_indices('.').nth(1)?;
        Some(name[..at].to_owned())
    };
    let mut all = Vec::new();
    for (name, (was, _)) in before {
        if !knows.contains(name) || let_go(name) {
            continue;
        }
        match after.get(name) {
            None if of(name).is_some_and(|table| !after.contains_key(&table)) => {}
            None => all.push(format!("{name} is gone")),
            Some((is, _)) if is != was => all.push(format!("{name} is {is} and was {was}")),
            Some(_) => {}
        }
    }
    for (name, (_, filled)) in after {
        let was = before.get(name).is_some_and(|(_, filled)| *filled);
        if *filled && !was && of(name).is_some_and(|table| knows.contains(&table)) && !let_go(name)
        {
            all.push(format!("{name} has to be filled"));
        }
    }
    all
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
    if let Some(watch) = watch.as_deref_mut() {
        watch.begins(&db, sets, &pending).await?;
    }
    if let Some(watches) = watches.filter(|_| !pending.is_empty()) {
        watches.before(&db).await?;
    }
    for (set, file) in pending {
        let what = || format!("migrate {}/{}", set.name, file.name);
        if file.sql.lines().next().map(str::trim_end) == Some(ALONE) {
            without_broken(&db, file).await.doing(what)?;
            let before = match watch {
                Some(_) => Some(structure(&db).await.doing(what)?),
                None => None,
            };
            db.batch_execute(file.sql).await.doing(what)?;
            if let (Some(watch), Some(before)) = (watch.as_deref_mut(), before) {
                watch.saw(set, file, &before, &structure(&db).await.doing(what)?)?;
            }
            record(&db, set, file).await.doing(what)?;
        } else {
            let mut looks = watch.as_deref_mut();
            let begun = Instant::now();
            while !ran_through(&mut db, set, file, looks.as_deref_mut(), watches).await? {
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
    looks: Option<&mut Watch<'_>>,
    watches: Option<&dyn Watches>,
) -> Result<bool> {
    let doing = || format!("migrate {}/{}", set.name, file.name);
    let tx = db.transaction().await.doing(doing)?;
    let ran = async {
        tx.batch_execute(WAITS).await.doing(doing)?;
        if let Some(watch) = looks {
            let was = structure(&tx).await.doing(doing)?;
            let before = tables(&tx).await.doing(doing)?;
            tx.batch_execute(file.sql).await.doing(doing)?;
            let after = tables(&tx).await.doing(doing)?;
            watch.saw(set, file, &was, &structure(&tx).await.doing(doing)?)?;
            if watch.looks_at(set, file) {
                let lets_be =
                    |held: &Holds| watch.released.is_some() && lets_be(file.sql, &held.table);
                let name = format!("{}/{}", set.name, file.name);
                let mut held = holds(&name, &before, &after);
                held.retain(|one| !lets_be(one));
                watch.found.holds.extend(held);
            }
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

/// Whether a file says of a table that it may be locked, and why.
fn lets_be(sql: &str, table: &str) -> bool {
    let mut lines = sql.lines().filter_map(|l| l.strip_prefix("-- may lock "));
    lines.any(|l| {
        l.split_once(':')
            .is_some_and(|(named, why)| named == table && !why.trim().is_empty())
    })
}

/// What of the tables that were there before a file would hold others up for as long as they are large.
fn holds(file: &str, before: &HashMap<u32, Stands>, after: &HashMap<u32, Stands>) -> Vec<Holds> {
    let mut there: Vec<_> = before
        .iter()
        .filter_map(|(oid, was)| Some((was, after.get(oid)?)))
        .collect();
    there.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    let read = there.iter().filter(|(was, is)| is.read > was.read);
    let read: Vec<String> = read.map(|(_, is)| is.name.clone()).collect();
    let held = there.into_iter().filter_map(|(was, is)| {
        let anew = was.lies != is.lies;
        (anew || (is.held && !read.is_empty())).then(|| Holds {
            file: file.to_owned(),
            table: was.name.clone(),
            anew,
            read: if anew { Vec::new() } else { read.clone() },
        })
    });
    held.collect()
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
