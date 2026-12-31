use std::{cell::RefCell, thread::JoinHandle};

use roka::{App, Tables, core::System};
use sha2::{Digest, Sha256};
use tokio_postgres::{Client, error::SqlState};
use uuid::Uuid;

pub(crate) const OWNS: &str = "roka_owner";
pub(crate) const RUNS: &str = "roka_app";

/// Where the databases of the tests are made.
pub fn server() -> String {
    std::env::var("APP_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:dev@127.0.0.1:54339/postgres".to_owned())
}

pub(crate) fn address(login: &str, name: &str) -> String {
    let server = server();
    let host = server
        .rsplit_once('@')
        .map_or(server.as_str(), |(_, rest)| rest);
    let host = host.split('/').next().unwrap_or_default();
    format!("postgres://{login}:dev@{host}/{name}")
}

async fn at_server() -> Client {
    roka_database::single(&server()).await.unwrap_or_else(|e| {
        panic!("the database of the tests is not there (APP_TEST_DATABASE_URL): {e}")
    })
}

pub(crate) async fn new(app: &App, system: System) -> String {
    copy_of(&app.tables(), system).await
}

pub(crate) async fn upgraded(
    app: &App,
    system: System,
    (set, file): (&'static str, &'static str),
    filled: &str,
) -> String {
    let before = app.tables().before(set, file);
    let files = |tables: &Tables| {
        tables
            .sets()
            .iter()
            .map(|one| one.files.len())
            .sum::<usize>()
    };
    assert!(
        files(&before) < files(&app.tables()),
        "there is no migration {set}/{file}"
    );
    let name = copy_of(&before, system).await;
    let (owner, runs) = (address(OWNS, &name), address(RUNS, &name));
    let db = roka_database::single(&owner).await.unwrap();
    db.batch_execute(filled).await.unwrap();
    app.tables().migrate(&owner, &runs, system).await.unwrap();
    name
}

async fn copy_of(tables: &Tables, system: System) -> String {
    loop {
        match copied(&pattern(tables, system).await).await {
            Ok(copy) => return copy,
            Err(e) if e.code() == Some(&SqlState::UNDEFINED_DATABASE) => {}
            Err(e) => panic!("no copy of the tables: {e:?}"),
        }
    }
}

pub(crate) async fn copy(of: &str) -> String {
    copied(of).await.unwrap()
}

async fn said_on(db: &Client, name: &str) -> Option<String> {
    let sql = "SELECT shobj_description(oid, 'pg_database') FROM pg_database WHERE datname = $1";
    let row = db.query_opt(sql, &[&name]).await.unwrap()?;
    row.get(0)
}

pub(crate) async fn once<F>(name: &str, whose: &str, makes: impl FnOnce() -> F) -> (String, String)
where
    F: Future<Output = (Made, String)>,
{
    let db = at_server().await;
    let mut makes = Some(makes);
    loop {
        if let Some(said) = said_on(&db, name).await {
            match copied(name).await {
                Ok(copy) => return (copy, said[whose.len()..].to_owned()),
                Err(e) if e.code() == Some(&SqlState::UNDEFINED_DATABASE) => {}
                Err(e) => panic!("no copy of what the tests begin with: {e:?}"),
            }
        }
        let its = "SELECT pg_advisory_lock(hashtextextended($1, 0))";
        db.execute(its, &[&name]).await.unwrap();
        if said_on(&db, name).await.is_none() {
            let makes = makes
                .take()
                .expect("what the tests begin with goes away as soon as it is made");
            let (made, said) = makes().await;
            let old = "SELECT datname::text FROM pg_database WHERE starts_with(shobj_description(oid, 'pg_database'), $1)";
            for row in db.query(old, &[&whose]).await.unwrap() {
                let old: String = row.get(0);
                let _ = db
                    .batch_execute(&format!("DROP DATABASE IF EXISTS {old}"))
                    .await;
            }
            let said = format!("{whose}{said}").replace('\'', "''");
            let named = format!(
                "COMMENT ON DATABASE {0} IS '{said}'; ALTER DATABASE {0} RENAME TO {name}",
                made.0
            );
            db.batch_execute(&named).await.unwrap();
            swept(&db).await;
        }
        let its = "SELECT pg_advisory_unlock(hashtextextended($1, 0))";
        db.execute(its, &[&name]).await.unwrap();
    }
}

async fn copied(of: &str) -> Result<String, tokio_postgres::Error> {
    let copy = format!("test_{}", Uuid::new_v4().simple());
    let sql = format!("CREATE DATABASE {copy} TEMPLATE {of} OWNER {OWNS}");
    at_server().await.batch_execute(&sql).await?;
    Ok(copy)
}

pub(crate) async fn closed(name: &str) {
    let db = at_server().await;
    let shut = format!("ALTER DATABASE {name} WITH ALLOW_CONNECTIONS false");
    db.batch_execute(&shut).await.unwrap();
    let sql = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1";
    db.execute(sql, &[&name]).await.unwrap();
}

pub(crate) async fn blank() -> String {
    let name = format!("test_{}", Uuid::new_v4().simple());
    let sql = format!("CREATE DATABASE {name} OWNER {OWNS}");
    at_server().await.batch_execute(&sql).await.unwrap();
    name
}

/// That no migration after those named keeps people from a table that has grown, or takes away what the program before goes by: `released` are the last file of each module that
/// is installed somewhere, `shop/00004_paid.sql`. What would is all said at once ([`roka_database::what_blocks`]).
pub async fn migrations_block_nobody(app: &App, released: &[&str]) {
    let name = blank().await;
    let found =
        roka_database::what_blocks(&address(OWNS, &name), &app.tables().sets(), released).await;
    gone(name);
    let found = found.unwrap_or_else(|e| panic!("the migrations do not run through: {e}"));
    let holds = found.holds.iter().map(ToString::to_string);
    let apart = found.apart.iter().map(ToString::to_string);
    let found: Vec<String> = holds.chain(apart).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

async fn pattern(tables: &Tables, system: System) -> String {
    let hash = Sha256::digest(tables.fingerprint(system));
    let name = format!("roka_{}", hex::encode(&hash[..8]));
    let db = at_server().await;
    if is_there(&db, &name).await {
        return name;
    }
    let its = i64::from_be_bytes(hash[..8].try_into().unwrap());
    db.execute("SELECT pg_advisory_lock($1)", &[&its])
        .await
        .unwrap();
    if is_there(&db, &name).await {
        return name;
    }
    let half = format!("{name}_half");
    db.batch_execute(&format!("DROP DATABASE IF EXISTS {half} WITH (FORCE)"))
        .await
        .unwrap();
    let (owner, runs) = (address(OWNS, &half), address(RUNS, &half));
    roka_database::make(
        &server(),
        (&owner, Some(OWNS)),
        &[(&runs, Some(RUNS), false)],
    )
    .await
    .unwrap();
    tables.migrate(&owner, &runs, system).await.unwrap();
    db.execute(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1",
        &[&half],
    )
    .await
    .unwrap();
    db.batch_execute(&format!("ALTER DATABASE {half} RENAME TO {name}"))
        .await
        .unwrap();
    swept(&db).await;
    name
}

async fn is_there(db: &Client, name: &str) -> bool {
    let sql = "SELECT 1 FROM pg_database WHERE datname = $1";
    db.query_opt(sql, &[&name]).await.unwrap().is_some()
}

async fn swept(db: &Client) {
    let sql = "SELECT datname FROM (SELECT datname, made, made < now() - CASE WHEN datname LIKE 'test%' THEN interval '1 day' ELSE interval '2 days' END AS old, datname LIKE 'roka%' AND row_number() OVER (PARTITION BY left(datname, 4) ORDER BY made DESC) > 200 AS many FROM (SELECT d.oid, datname, (pg_stat_file('base/' || oid || '/PG_VERSION', true)).modification AS made FROM pg_database d WHERE datname ~ '^(roka_[0-9a-f]{16}(_half)?|test_[0-9a-f]{32})$') a) d WHERE (old OR many) AND NOT EXISTS (SELECT 1 FROM pg_stat_activity a WHERE a.datname = d.datname) ORDER BY made LIMIT 20";
    for row in db.query(sql, &[]).await.unwrap() {
        let name: String = row.get(0);
        let _ = db
            .batch_execute(&format!("DROP DATABASE IF EXISTS {name}"))
            .await;
    }
}

pub(crate) struct Made(pub String);

impl Made {
    pub fn files(&self) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("roka-files-{}", self.0))
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        gone(self.0.clone());
        GOING.with(|going| going.files.borrow_mut().push(self.files()));
    }
}

#[derive(Default)]
struct Going {
    databases: RefCell<Vec<JoinHandle<()>>>,
    files: RefCell<Vec<std::path::PathBuf>>,
}

impl Drop for Going {
    fn drop(&mut self) {
        for one in self.databases.take() {
            let _ = one.join();
        }
        for folder in self.files.take() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

thread_local! {
    static GOING: Going = Going::default();
}

pub(crate) fn gone(name: String) {
    let dropped = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let sql = format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)");
            let _ = at_server().await.batch_execute(&sql).await;
        });
    });
    GOING.with(|going| going.databases.borrow_mut().push(dropped));
}
