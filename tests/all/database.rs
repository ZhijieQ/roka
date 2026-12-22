//! Against a PostgreSQL where `TEST_DATABASE_URL` may make roles and databases.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_database::{Batch, File, Mode, Param, Set, Tx, behind, make, migrate, open, single};

/// The login that owns the tables, and the one the program runs as: the same as the tests of the systems use.
const OWNER: &str = "roka_owner";
const RUNS: &str = "roka_app";

/// The addresses of a database as each login reaches it.
struct Logins {
    migrate: String,
    runs: String,
}

fn admin() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:dev@127.0.0.1:54339/postgres".to_owned())
}

/// A database of its own, dropped at the end.
struct Own {
    name: String,
    logins: Logins,
}

impl Own {
    async fn new() -> Self {
        let name = format!("t_{}", uuid::Uuid::new_v4().simple());
        let at = |role: &str| {
            let host = admin()
                .rsplit_once('@')
                .unwrap()
                .1
                .split('/')
                .next()
                .unwrap()
                .to_owned();
            format!("postgres://{role}:dev@{host}/{name}")
        };
        let logins = Logins {
            migrate: at(OWNER),
            runs: at(RUNS),
        };
        make(
            &admin(),
            (&logins.migrate, Some(OWNER)),
            &[(&logins.runs, Some(RUNS), false)],
        )
        .await
        .unwrap();
        Self { name, logins }
    }
    async fn gone(self) {
        let db = single(&admin()).await.unwrap();
        db.batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await
            .unwrap();
    }
}

const ONE: File = File {
    name: "0001_one.sql",
    sql: "CREATE SCHEMA a; CREATE TABLE a.x (n int); GRANT USAGE ON SCHEMA a TO roka_app; GRANT SELECT ON a.x TO roka_app",
};
const INDEX: File = File {
    name: "0002_index.sql",
    sql: "-- no transaction\nCREATE INDEX CONCURRENTLY IF NOT EXISTS x_n ON a.x (n)",
};
const BROKEN: File = File {
    name: "0003_broken.sql",
    sql: "CREATE TABLE a.y (n int); SELECT 1 / 0",
};

#[tokio::test]
async fn runs_each_file_once_and_knows_what_is_missing() {
    let own = Own::new().await;
    let (one, both) = (
        [Set {
            name: "a",
            files: &[ONE],
        }],
        [Set {
            name: "a",
            files: &[ONE, INDEX],
        }],
    );
    let (first, second) = tokio::join!(
        migrate(&own.logins.migrate, &one, &[RUNS]),
        migrate(&own.logins.migrate, &one, &[RUNS])
    );
    first.unwrap();
    second.unwrap();
    let reads = single(&own.logins.runs).await.unwrap();
    assert_eq!(behind(&reads, &one).await.unwrap(), Vec::<String>::new());
    assert_eq!(behind(&reads, &both).await.unwrap(), ["a/0002_index.sql"]);
    migrate(&own.logins.migrate, &both, &[RUNS]).await.unwrap();
    // An older program on newer tables serves on.
    assert!(behind(&reads, &one).await.unwrap().is_empty());
    own.gone().await;
}

#[tokio::test]
async fn a_file_that_breaks_leaves_nothing() {
    let own = Own::new().await;
    let sets = [Set {
        name: "a",
        files: &[ONE, BROKEN],
    }];
    let error = migrate(&own.logins.migrate, &sets, &[RUNS])
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("a/0003_broken.sql"), "{error}");
    let db = single(&own.logins.migrate).await.unwrap();
    let there: bool = db
        .query_one("SELECT to_regclass('a.y') IS NOT NULL", &[])
        .await
        .unwrap()
        .get(0);
    assert!(!there);
    assert_eq!(behind(&db, &sets).await.unwrap(), ["a/0003_broken.sql"]);
    own.gone().await;
}

#[tokio::test]
async fn a_file_changed_after_it_ran_is_refused() {
    let own = Own::new().await;
    migrate(
        &own.logins.migrate,
        &[Set {
            name: "a",
            files: &[ONE],
        }],
        &[RUNS],
    )
    .await
    .unwrap();
    let changed = [Set {
        name: "a",
        files: &[File {
            name: ONE.name,
            sql: "SELECT 1",
        }],
    }];
    let error = migrate(&own.logins.migrate, &changed, &[RUNS])
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("was changed since"), "{error}");
    own.gone().await;
}

#[tokio::test]
async fn the_logins_can_do_only_what_was_granted() {
    let own = Own::new().await;
    migrate(
        &own.logins.migrate,
        &[Set {
            name: "a",
            files: &[ONE],
        }],
        &[RUNS],
    )
    .await
    .unwrap();
    let pool = open(&own.logins.runs, 2).await.unwrap();
    let db = pool.get().await.unwrap();
    db.query("SELECT n FROM a.x", &[]).await.unwrap();
    for refused in [
        "INSERT INTO a.x VALUES (1)",
        "CREATE TABLE a.z (n int)",
        "CREATE SCHEMA b",
        "DELETE FROM roka_migrations.ran",
    ] {
        let error = db.batch_execute(refused).await.unwrap_err();
        assert_eq!(error.code().map(|c| c.code()), Some("42501"), "{refused}");
    }
    let limits: Vec<String> = db
        .query("SELECT current_setting(s) FROM unnest(ARRAY['statement_timeout','lock_timeout','TimeZone']) s", &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(limits, ["30s", "10s", "UTC"]);
    drop(db);
    pool.close();
    own.gone().await;
}

#[tokio::test]
async fn an_address_is_not_shown_in_errors() {
    let Err(error) = open("postgres://u:secret-word@[", 1).await else {
        panic!("opened")
    };
    assert!(!error.to_string().contains("secret-word"), "{error}");
}

async fn counted(pool: &roka_database::Pool) -> i64 {
    pool.get()
        .await
        .unwrap()
        .query_one("SELECT count(*) FROM a.x", &[])
        .await
        .unwrap()
        .get(0)
}

const OPEN: File = File {
    name: "0001_open.sql",
    sql: "CREATE SCHEMA a; CREATE TABLE a.x (n int PRIMARY KEY); GRANT USAGE ON SCHEMA a TO roka_app; GRANT ALL ON a.x TO roka_app",
};

/// One connection throughout: whatever a transaction leaves behind would be in the way of the next.
#[tokio::test]
async fn a_transaction_is_all_or_nothing_and_leaves_its_connection_clean() {
    let own = Own::new().await;
    migrate(
        &own.logins.migrate,
        &[Set {
            name: "a",
            files: &[OPEN],
        }],
        &[RUNS],
    )
    .await
    .unwrap();
    let pool = open(&own.logins.runs, 1).await.unwrap();
    let insert = |n: i32| {
        let mut b = Batch::default();
        b.change(
            "insert",
            Some(1),
            "INSERT INTO a.x VALUES ($1)",
            vec![Box::new(n) as Param],
        );
        b
    };
    let write = || Tx::begin(&pool, Mode::Write);

    write().await.unwrap().commit(insert(1)).await.unwrap();
    assert_eq!(counted(&pool).await, 1);

    // Dropped, or never begun: nothing of it stays, and the next one is not inside it.
    let tx = write().await.unwrap();
    tx.send(insert(2)).await.unwrap();
    drop(tx);
    drop(write().await.unwrap());
    assert_eq!(counted(&pool).await, 1);

    // The second fails, though the commit went with it.
    let mut both = insert(3);
    both.change(
        "twice",
        Some(1),
        "INSERT INTO a.x VALUES ($1)",
        vec![Box::new(1) as Param],
    );
    let error = write()
        .await
        .unwrap()
        .commit(both)
        .await
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code().map(|c| c.code()), Some("23505"), "{error}");
    assert_eq!(counted(&pool).await, 1);

    // A change that must touch one row and touches none.
    let mut none = insert(4);
    none.read(
        "change",
        roka_database::sure("UPDATE a.x SET n = 9 WHERE n = $1"),
        vec![Box::new(77) as Param],
    );
    assert!(write().await.unwrap().commit(none).await.is_err());
    assert_eq!(counted(&pool).await, 1);

    // What looks sees one moment, and changes nothing.
    let look = Tx::begin(&pool, Mode::Look).await.unwrap();
    assert!(look.send(insert(5)).await.is_err());
    drop(look);
    let look = Tx::begin(&pool, Mode::Look).await.unwrap();
    look.db()
        .await
        .unwrap()
        .query_one("SELECT count(*) FROM a.x", &[])
        .await
        .unwrap();
    look.done();
    write().await.unwrap().commit(insert(6)).await.unwrap();
    assert_eq!(counted(&pool).await, 2);

    // Whoever asks goes away in the middle: the transaction goes with him.
    let gone = async {
        let tx = write().await.unwrap();
        tx.send(insert(7)).await.unwrap();
        tx.db()
            .await
            .unwrap()
            .batch_execute("SELECT pg_sleep(5)")
            .await
            .unwrap();
        tx.commit(Batch::default()).await.unwrap();
    };
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), gone)
            .await
            .is_err()
    );
    pool.close();
    let pool = open(&own.logins.runs, 1).await.unwrap();
    assert_eq!(counted(&pool).await, 2);
    pool.close();
    own.gone().await;
}

/// A migration that changes a table somebody reads for long stands before all who come after it only for a moment at a time.
#[tokio::test]
async fn a_migration_that_waits_for_a_table_lets_the_others_in() {
    const WIDER: File = File {
        name: "0002_wider.sql",
        sql: "ALTER TABLE a.x ADD COLUMN more int",
    };
    let own = Own::new().await;
    let set = |files| [Set { name: "a", files }];
    migrate(&own.logins.migrate, &set(&[ONE]), &[RUNS])
        .await
        .unwrap();
    let reads = single(&own.logins.runs).await.unwrap();
    reads
        .batch_execute("BEGIN; SELECT count(*) FROM a.x")
        .await
        .unwrap();
    let url = own.logins.migrate.clone();
    let migrates = tokio::spawn(async move { migrate(&url, &set(&[ONE, WIDER]), &[RUNS]).await });
    // It has asked for the table.
    let looks = single(&own.logins.migrate).await.unwrap();
    let waits =
        "SELECT EXISTS (SELECT FROM pg_locks WHERE NOT granted AND relation = 'a.x'::regclass)";
    while !looks.query_one(waits, &[]).await.unwrap().get::<_, bool>(0) {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let next = single(&own.logins.runs).await.unwrap();
    let begun = std::time::Instant::now();
    next.query("SELECT count(*) FROM a.x", &[]).await.unwrap();
    assert!(begun.elapsed().as_secs() < 8, "{:?}", begun.elapsed());
    assert!(!migrates.is_finished());
    reads.batch_execute("COMMIT").await.unwrap();
    migrates.await.unwrap().unwrap();
    let wider = "SELECT count(more) FROM a.x";
    looks.query_one(wider, &[]).await.unwrap();
    own.gone().await;
}

/// A list narrowed in ever other ways is ever another statement: the database keeps so many of them and no more.
#[tokio::test]
async fn a_connection_keeps_so_many_statements_and_no_more() {
    let own = Own::new().await;
    migrate(
        &own.logins.migrate,
        &[Set {
            name: "a",
            files: &[ONE],
        }],
        &[RUNS],
    )
    .await
    .unwrap();
    let pool = open(&own.logins.runs, 1).await.unwrap();
    let db = pool.get().await.unwrap();
    let often = "SELECT n FROM a.x WHERE n = 0";
    for nth in 0..1200 {
        roka_database::rows(&db, often, &[]).await.unwrap();
        let other = format!("SELECT n FROM a.x WHERE n = {nth} AND n > 0");
        roka_database::rows(&db, &other, &[]).await.unwrap();
    }
    let kept = "SELECT count(*), bool_or(statement = $1) FROM pg_prepared_statements";
    let row = db.query_one(kept, &[&often]).await.unwrap();
    assert!(row.get::<_, i64>(0) <= 501, "{}", row.get::<_, i64>(0));
    // The one used all the time is not among those that made room.
    assert!(row.get::<_, bool>(1));
    drop(db);
    pool.close();
    own.gone().await;
}
