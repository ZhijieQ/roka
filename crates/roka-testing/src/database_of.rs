//! A database for each test: the migrations run once for all tests that have the same; each test gets a copy of what they made.

use std::{cell::RefCell, thread::JoinHandle};

use roka::{App, Tables, core::System};
use sha2::{Digest, Sha256};
use tokio_postgres::Client;
use uuid::Uuid;

/// The logins of the tests: one owns the tables, the other runs the system.
pub(crate) const OWNS: &str = "roka_owner";
pub(crate) const RUNS: &str = "roka_app";

/// Where the databases of the tests are made.
pub fn server() -> String {
    std::env::var("APP_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:dev@127.0.0.1:54339/postgres".to_owned())
}

/// A login's address of a database on the test server.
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

/// A new database with all tables of the system.
pub(crate) async fn new(app: &App, system: System) -> String {
    copy(&pattern(&app.tables(), system).await).await
}

/// The same that stood before this file of a set was written, with what `filled` puts in, and was brought up to date since.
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
    let name = copy(&pattern(&before, system).await).await;
    let (owner, runs) = (address(OWNS, &name), address(RUNS, &name));
    let db = roka_database::single(&owner).await.unwrap();
    db.batch_execute(filled).await.unwrap();
    app.tables().migrate(&owner, &runs, system).await.unwrap();
    name
}

/// A new database with all that is in another, which nobody is on.
pub(crate) async fn copy(of: &str) -> String {
    let copy = format!("test_{}", Uuid::new_v4().simple());
    let sql = format!("CREATE DATABASE {copy} TEMPLATE {of} OWNER {OWNS}");
    at_server().await.batch_execute(&sql).await.unwrap();
    copy
}

/// Nobody is on this database any more, and nobody comes to it: it is there to be copied.
pub(crate) async fn closed(name: &str) {
    let db = at_server().await;
    let shut = format!("ALTER DATABASE {name} WITH ALLOW_CONNECTIONS false");
    db.batch_execute(&shut).await.unwrap();
    // PostgreSQL waits five seconds itself for those told to go before it says that somebody is still there.
    let sql = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1";
    db.execute(sql, &[&name]).await.unwrap();
}

/// A new database without any tables, owned by the login that owns tables.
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

/// The database all copies are made of; it is called after all that is put into it.
async fn pattern(tables: &Tables, system: System) -> String {
    let hash = Sha256::digest(tables.fingerprint(system));
    let name = format!("roka_{}", hex::encode(&hash[..8]));
    let db = at_server().await;
    // Tests of several programs run side by side: one makes it, the others wait. The lock goes with the connection.
    db.execute("SELECT pg_advisory_lock($1)", &[&720_261_216_i64])
        .await
        .unwrap();
    let there = db
        .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&name])
        .await
        .unwrap();
    if there.is_some() {
        return name;
    }
    let half = format!("{name}_half"); // what broke off is not taken for whole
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
    // Whoever migrated has only just gone.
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

/// Throws away what nobody is on: patterns of two days ago and more, and what tests that were killed left a day ago and more.
async fn swept(db: &Client) {
    let sql = "SELECT datname FROM pg_database d WHERE datname ~ '^(roka_[0-9a-f]{16}(_half)?|test_[0-9a-f]{32})$' AND NOT EXISTS (SELECT 1 FROM pg_stat_activity a WHERE a.datname = d.datname) AND (pg_stat_file('base/' || oid || '/PG_VERSION', true)).modification < now() - CASE WHEN datname LIKE 'test%' THEN interval '1 day' ELSE interval '2 days' END";
    for row in db.query(sql, &[]).await.unwrap() {
        let name: String = row.get(0);
        // Somebody may have just come to it: then it stays.
        let _ = db
            .batch_execute(&format!("DROP DATABASE IF EXISTS {name}"))
            .await;
    }
}

/// The database of a test and the folder of its files: they go with the last system on them, and where none ever started.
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

/// The databases a test's thread has being dropped, and the folders of files that go: it waits for the ones and takes away the
/// others when it ends, its runtime gone before. Until then a task may still write a file, which makes its folder anew.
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

/// Drops it, out of the way of the test that ends. It is not waited for here: to drop one, PostgreSQL waits for every connection
/// of the server, and one that is being made by a task of this test would get no further while its runtime stands still, for the
/// sixty seconds it is given to sign in.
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
