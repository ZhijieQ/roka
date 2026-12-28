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

/// Making an index beside those who work waits for everybody who looks at that moment: whoever waits for his turn must not be one.
#[tokio::test]
async fn two_at_once_take_turns_where_an_index_is_made_too() {
    let own = Own::new().await;
    let sets = [Set {
        name: "a",
        files: &[ONE, INDEX],
    }];
    let (first, second) = tokio::join!(
        migrate(&own.logins.migrate, &sets, &[RUNS]),
        migrate(&own.logins.migrate, &sets, &[RUNS])
    );
    first.unwrap();
    second.unwrap();
    own.gone().await;
}

/// An index that broke off stays there and serves nobody, and is no reason not to make it.
#[tokio::test]
async fn an_index_that_broke_off_is_made_anew() {
    const ONLY_ONCE: File = File {
        name: "0002_once.sql",
        sql: "-- no transaction\nCREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS x_once ON a.x (n)",
    };
    let own = Own::new().await;
    let set = |files| [Set { name: "a", files }];
    let first = set(&[ONE]);
    migrate(&own.logins.migrate, &first, &[RUNS]).await.unwrap();
    let db = single(&own.logins.migrate).await.unwrap();
    db.batch_execute("INSERT INTO a.x VALUES (1), (1)")
        .await
        .unwrap();
    let both = set(&[ONE, ONLY_ONCE]);
    migrate(&own.logins.migrate, &both, &[RUNS])
        .await
        .unwrap_err();
    db.batch_execute("DELETE FROM a.x").await.unwrap();
    migrate(&own.logins.migrate, &both, &[RUNS]).await.unwrap();
    let serves = "SELECT indisvalid FROM pg_index WHERE indexrelid = 'a.x_once'::regclass";
    assert!(db.query_one(serves, &[]).await.unwrap().get::<_, bool>(0));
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
    let pool = open(&own.logins.runs, 2).unwrap();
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
    let Err(error) = open("postgres://u:secret-word@[", 1) else {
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

/// A statement that reads something, alone.
fn one(sql: &'static str) -> Batch {
    let mut batch = Batch::default();
    batch.read("one", sql, Vec::new());
    batch
}

/// A database with an open table `a.x`, and a pool of so many connections to it.
async fn with_x(most: usize) -> (Own, roka_database::Pool) {
    let own = Own::new().await;
    let sets = [Set {
        name: "a",
        files: &[OPEN],
    }];
    migrate(&own.logins.migrate, &sets, &[RUNS]).await.unwrap();
    let pool = open(&own.logins.runs, most).unwrap();
    (own, pool)
}

fn insert(n: i32) -> Batch {
    let mut b = Batch::default();
    b.change(
        "insert",
        Some(1),
        "INSERT INTO a.x VALUES ($1)",
        vec![Box::new(n) as Param],
    );
    b
}

/// What a transaction begins with goes with what is sent first, whatever became of that.
#[tokio::test]
async fn a_transaction_whose_first_statement_came_to_nothing_is_one_all_the_same() {
    let (own, pool) = with_x(1).await;
    let nothing = "SELECT n FROM a.not_there";
    // It cannot even be prepared, and nobody minds.
    let tx = Tx::begin(&pool, Mode::Write).await.unwrap();
    assert!(tx.send(one(nothing)).await.is_err());
    tx.send(insert(1)).await.unwrap();
    drop(tx);
    assert_eq!(counted(&pool).await, 0);
    // Nobody waits for it: what it did is not known, so the transaction is not committed.
    let tx = Tx::begin(&pool, Mode::Write).await.unwrap();
    let slow = tx.send(one("SELECT 1 FROM pg_sleep(0.3)"));
    let short = std::time::Duration::from_millis(50);
    assert!(tokio::time::timeout(short, slow).await.is_err());
    assert!(tx.send(insert(2)).await.is_err());
    assert!(tx.commit(insert(3)).await.is_err());
    drop(tx);
    assert_eq!(counted(&pool).await, 0);
    pool.close();
    own.gone().await;
}

/// A batch that goes with the commit, of which one statement was given something that cannot be written for the database: none of it
/// is committed.
#[tokio::test]
async fn what_cannot_be_sent_undoes_the_rest_of_its_commit() {
    let (own, pool) = with_x(1).await;
    let wrong = |mut batch: Batch| {
        let text = vec![Box::new("not a number") as Param];
        batch.change("wrong", None, "INSERT INTO a.x VALUES ($1)", text);
        batch
    };
    let tx = Tx::begin(&pool, Mode::Write).await.unwrap();
    let mut all = wrong(insert(1));
    all.append(insert(2));
    assert!(tx.commit(all).await.is_err());
    drop(tx);
    assert_eq!(counted(&pool).await, 0);
    // The same before the commit, where nobody minds the error.
    let tx = Tx::begin(&pool, Mode::Write).await.unwrap();
    assert!(tx.send(wrong(insert(3))).await.is_err());
    assert!(tx.commit(insert(4)).await.is_err());
    drop(tx);
    assert_eq!(counted(&pool).await, 0);
    // Undone up to where it was well, it goes on.
    let tx = Tx::begin(&pool, Mode::Write).await.unwrap();
    let mut begins = insert(5);
    begins.say("SAVEPOINT here");
    tx.send(begins).await.unwrap();
    assert!(tx.send(wrong(insert(6))).await.is_err());
    let mut back = Batch::default();
    back.say("ROLLBACK TO SAVEPOINT here");
    back.append(insert(7));
    tx.commit(back).await.unwrap();
    drop(tx);
    assert_eq!(counted(&pool).await, 2);
    pool.close();
    own.gone().await;
}

/// Whoever asked for something that takes long goes away: the database is told to leave it, and who comes next does not wait for it.
#[tokio::test]
async fn what_nobody_waits_for_any_more_is_in_nobodys_way() {
    let (own, pool) = with_x(2).await;
    let short = std::time::Duration::from_millis(50);
    let begun = std::time::Instant::now();
    for _ in 0..2 {
        let look = Tx::begin(&pool, Mode::Look).await.unwrap();
        let asks = look.send(one("SELECT 1 FROM pg_sleep(20)"));
        assert!(tokio::time::timeout(short, asks).await.is_err());
    }
    assert_eq!(pool.status().used, 2);
    counted(&pool).await;
    assert!(begun.elapsed().as_secs() < 5, "{:?}", begun.elapsed());
    let looks = single(&own.logins.migrate).await.unwrap();
    let runs = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND state = 'active' AND query LIKE '%pg_sleep(20)%' AND pid <> pg_backend_pid()";
    while looks.query_one(runs, &[]).await.unwrap().get::<_, i64>(0) > 0 {
        assert!(begun.elapsed().as_secs() < 10);
        tokio::time::sleep(short).await;
    }
    // All places are there again.
    while pool.status().used > 0 {
        assert!(begun.elapsed().as_secs() < 15);
        tokio::time::sleep(short).await;
    }
    let (a, b) = (pool.get().await.unwrap(), pool.get().await.unwrap());
    drop((a, b));
    pool.close();
    own.gone().await;
}

/// No place is lost, whoever goes away while he waits, and one cut off is not lent out again.
#[tokio::test]
async fn a_pool_lends_out_as_many_as_it_has_whatever_became_of_them() {
    let (own, pool) = with_x(2).await;
    let (a, b) = (pool.get().await.unwrap(), pool.get().await.unwrap());
    let short = std::time::Duration::from_millis(20);
    for _ in 0..5 {
        assert!(tokio::time::timeout(short, pool.get()).await.is_err());
    }
    let status = pool.status();
    assert_eq!((status.used, status.idle, status.waiting), (2, 0, 0));
    drop(b);
    // The one that comes back goes to who waited first.
    let c = pool.get().await.unwrap();
    let waits = tokio::spawn({
        let pool = pool.clone();
        async move { pool.get().await.map(drop) }
    });
    while pool.status().waiting == 0 {
        tokio::time::sleep(short).await;
    }
    drop(c);
    waits.await.unwrap().unwrap();
    // Cut off by the server, the one lent out as well as the idle one.
    let cut = "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity WHERE usename = current_user AND datname = current_database() AND pid <> pg_backend_pid()";
    let cuts = single(&own.logins.runs).await.unwrap();
    assert_eq!(cuts.query_one(cut, &[]).await.unwrap().get::<_, i64>(0), 2);
    assert!(a.query_one("SELECT 1", &[]).await.is_err());
    drop(a);
    while pool.status().idle > 0 {
        tokio::time::sleep(short).await;
    }
    let all = tokio::join!(pool.get(), pool.get());
    let (a, b) = (all.0.unwrap(), all.1.unwrap());
    a.query_one("SELECT 1", &[]).await.unwrap();
    b.query_one("SELECT 1", &[]).await.unwrap();
    drop((a, b));
    assert_eq!(pool.status().idle, 2);
    pool.close();
    own.gone().await;
}

/// An upgrade gives a table one more column while the older program goes on: what it had prepared goes wrong once and not for ever.
#[tokio::test]
async fn a_statement_whose_table_became_another_is_prepared_anew() {
    let (own, pool) = with_x(1).await;
    let all = "SELECT * FROM a.x";
    roka_database::rows(&pool.get().await.unwrap(), all, &[])
        .await
        .unwrap();
    let owner = single(&own.logins.migrate).await.unwrap();
    let wider = "ALTER TABLE a.x ADD COLUMN more int";
    owner.batch_execute(wider).await.unwrap();
    let db = pool.get().await.unwrap();
    let once = roka_database::rows(&db, all, &[]).await.unwrap_err();
    assert!(roka_database::is_away(&once), "it may be asked again");
    roka_database::rows(&db, all, &[]).await.unwrap();
    drop(db);
    pool.close();
    own.gone().await;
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
    let pool = open(&own.logins.runs, 1).unwrap();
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
    look.send(one("SELECT count(*) FROM a.x")).await.unwrap();
    drop(look);
    write().await.unwrap().commit(insert(6)).await.unwrap();
    assert_eq!(counted(&pool).await, 2);

    // Whoever asks goes away in the middle: the transaction goes with him.
    let gone = async {
        let tx = write().await.unwrap();
        tx.send(insert(7)).await.unwrap();
        tx.send(one("SELECT pg_sleep(5)")).await.unwrap();
        tx.commit(Batch::default()).await.unwrap();
    };
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), gone)
            .await
            .is_err()
    );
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
    let pool = open(&own.logins.runs, 1).unwrap();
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

/// Each a file of its own, on tables with nothing in them: seen is what the database does.
#[tokio::test]
async fn a_migration_that_would_hold_up_a_large_table_is_told() {
    const FILES: &[File] = &[
        File {
            name: "00.sql",
            sql: "CREATE SCHEMA a; CREATE TABLE a.x (id int PRIMARY KEY, n int, t text); CREATE TABLE a.y (id int PRIMARY KEY)",
        },
        File {
            name: "01.sql",
            sql: "ALTER TABLE a.x ALTER t SET NOT NULL",
        },
        File {
            name: "02.sql",
            sql: "ALTER TABLE a.x ADD COLUMN c int, DROP COLUMN t; CREATE TABLE a.z (x int REFERENCES a.x); CREATE INDEX ON a.z (x)",
        },
        File {
            name: "03.sql",
            sql: "ALTER TABLE a.x ALTER n TYPE bigint",
        },
        File {
            name: "04.sql",
            sql: "CREATE INDEX ON a.x (n)",
        },
        File {
            name: "05.sql",
            sql: "ALTER TABLE a.x ADD CHECK (n > 0)",
        },
        File {
            name: "06.sql",
            sql: "ALTER TABLE a.x ADD CONSTRAINT x_c CHECK (c > 0) NOT VALID, ADD FOREIGN KEY (c) REFERENCES a.y NOT VALID",
        },
        File {
            name: "07.sql",
            sql: "ALTER TABLE a.x VALIDATE CONSTRAINT x_c",
        },
        File {
            name: "08.sql",
            sql: "UPDATE a.x SET c = 1",
        },
        File {
            name: "09.sql",
            sql: "-- may lock a.y: it holds the few kinds there are\nALTER TABLE a.y ADD CHECK (id > 0)",
        },
        File {
            name: "10.sql",
            sql: "ALTER TABLE a.y ADD COLUMN n int; UPDATE a.x SET c = 2",
        },
    ];
    let own = Own::new().await;
    let sets = [Set {
        name: "a",
        files: FILES,
    }];
    let found = roka_database::what_blocks(&own.logins.migrate, &sets, &["a/01.sql"])
        .await
        .unwrap();
    let apart: Vec<_> = found
        .apart
        .iter()
        .map(|one| (one.file.as_str(), one.what.as_str()))
        .collect();
    assert_eq!(
        apart,
        [
            ("a/02.sql", "a.x.t is gone"),
            ("a/03.sql", "a.x.n is bigint and was integer"),
        ]
    );
    let found: Vec<String> = found.holds.iter().map(ToString::to_string).collect();
    let files: Vec<&str> = found
        .iter()
        .filter_map(|f| f.split_once(':'))
        .map(|f| f.0)
        .collect();
    assert_eq!(
        files,
        ["a/03.sql", "a/04.sql", "a/05.sql", "a/10.sql"],
        "{found:#?}"
    );
    assert!(
        found[0].contains("all of a.x is written anew"),
        "{found:#?}"
    );
    assert!(
        found[3].contains("nobody writes to a.y while a.x is read whole"),
        "{found:#?}"
    );
    own.gone().await;
    let own = Own::new().await;
    let had = [Set {
        name: "a",
        files: &FILES[..9],
    }];
    let copy = Own::new().await;
    for one in [&own, &copy] {
        let done = roka_database::migrate(&one.logins.migrate, &had, &[]).await;
        done.unwrap();
    }
    let from = roka_database::single(&own.logins.migrate).await.unwrap();
    let to = roka_database::single(&copy.logins.migrate).await.unwrap();
    to.batch_execute("TRUNCATE roka_migrations.ran")
        .await
        .unwrap();
    roka_database::ran_as_in(&from, &to).await.unwrap();
    let held = roka_database::tried(&copy.logins.migrate, &sets, None).await;
    let held = held.unwrap();
    copy.gone().await;
    let held: Vec<_> = held
        .holds
        .iter()
        .map(|one| (one.file.as_str(), one.table.as_str()))
        .collect();
    assert_eq!(held, [("a/09.sql", "a.y"), ("a/10.sql", "a.y")]);
    own.gone().await;
}

#[tokio::test]
async fn what_the_program_before_goes_by_is_told_when_it_goes() {
    const FILES: &[File] = &[
        File {
            name: "00.sql",
            sql: "CREATE SCHEMA a;
                  CREATE TABLE a.x (id int PRIMARY KEY, n int NOT NULL, t text, old text, older text);
                  CREATE TABLE a.y (id int, UNIQUE (id));
                  CREATE FUNCTION a.f(n int) RETURNS int LANGUAGE sql AS 'SELECT n'",
        },
        File {
            name: "01.sql",
            sql: "ALTER TABLE a.x ALTER n SET DEFAULT 0",
        },
        File {
            name: "02.sql",
            sql: "-- let go a.x.older since a/01.sql
                  ALTER TABLE a.x DROP COLUMN older, ADD COLUMN c int, ADD COLUMN d int NOT NULL DEFAULT 0;
                  CREATE TABLE a.z (id int NOT NULL)",
        },
        File {
            name: "03.sql",
            sql: "-- let go a.x.old since a/02.sql
-- let go a.x.n since a/01.sql
ALTER TABLE a.x DROP COLUMN old, DROP COLUMN n, ADD COLUMN e int NOT NULL, ALTER t SET NOT NULL",
        },
        File {
            name: "04.sql",
            sql: "-- not beside the program before: a.x.c counts from one
DROP FUNCTION a.f(int); ALTER TABLE a.y DROP CONSTRAINT y_id_key; DROP TABLE a.z",
        },
    ];
    let sets = [Set {
        name: "a",
        files: FILES,
    }];
    let own = Own::new().await;
    let told = async |released: &str| {
        let found = roka_database::what_blocks(&own.logins.migrate, &sets, &[released]).await;
        let found = found.unwrap().apart.into_iter();
        let found = found.map(|one| format!("{}: {}", one.file, one.what));
        let anew = roka_database::single(&own.logins.migrate).await.unwrap();
        anew.batch_execute("DROP SCHEMA a CASCADE; TRUNCATE roka_migrations.ran")
            .await
            .unwrap();
        found.collect::<Vec<_>>()
    };
    let last = [
        "a/03.sql: a.x.e has to be filled",
        "a/03.sql: a.x.t has to be filled",
        "a/04.sql: a.f(n integer) is gone",
        "a/04.sql: a.y (id) is gone",
    ];
    let beside = "a/04.sql: a.x.c counts from one";
    let of_two = [&last[..], &["a/04.sql: a.z is gone", beside]].concat();
    assert_eq!(told("a/02.sql").await, of_two);
    let of_one = [&["a/03.sql: a.x.old is gone"], &last[..], &[beside]].concat();
    assert_eq!(told("a/01.sql").await, of_one);
    own.gone().await;
}
