//! What an instance keeps in memory (settings, working days, caches) and how it hears that it changed: what began to look before
//! a change must not have it kept as it was before, a word that could not be told is told later, and an instance that hears
//! nothing says that it is not ready.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::{
    cache::{Cache as _, Cached},
    core::{Action, Caller, Events, Said},
    prelude::*,
};
use roka_testing::{TestApp, json};

const MOST: Setting<i32> = Setting::new("things.most", "Most things", || 3);

struct Amount;
impl Cached for Amount {
    type Value = i32;
    const NAME: &'static str = "things.amount";
}

/// Read once and kept: the setting as the database has it.
async fn amount(db: &Reader) -> Result<i32> {
    db.cached::<Amount, _, _>("all", || async {
        let set: Option<i32> = db
            .scalar(
                "SELECT (SELECT value::int FROM roka.setting WHERE name = 'things.most')",
                &[],
            )
            .await?;
        Ok(set.unwrap_or(3))
    })
    .await
}

async fn forget(tx: Tx) -> Result<()> {
    use roka::cache::Forget as _;
    tx.forget::<Amount>("all")
}

fn app() -> App {
    let routes = [post("/api/forget", SIGNED_IN, forget)];
    App::new("things", "0.1.0").module(Module::new("things").setting(&MOST).routes(routes))
}

/// The settings and the working days were altered with SQL: nothing of them that is in memory counts any more.
async fn altered_by_hand(app: &TestApp) {
    let sql = "UPDATE roka.in_memory SET settings = gen_random_uuid(), work_days = gen_random_uuid() RETURNING 1";
    app.sql::<i32>(sql, &[]).await;
}

async fn looks(app: &TestApp) -> Reader {
    let (caller, action) = (Caller::system("test"), Action::new("test"));
    let db = Reader::begin(app.context(), caller, action).await.unwrap();
    // It sees the moment of its first question throughout.
    let _: i32 = db.scalar("SELECT 1", &[]).await.unwrap();
    db
}

#[tokio::test]
async fn who_began_to_look_before_a_change_does_not_have_it_kept_as_it_was() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    let friday = "2027-01-08".parse().unwrap();
    let first = looks(&app).await;
    assert_eq!(first.setting(&MOST, None).await.unwrap(), 3);
    assert!(first.is_working(friday, None).await.unwrap());
    assert_eq!(amount(&first).await.unwrap(), 3);
    let before = looks(&app).await;
    let mut heard = app.context().events.listen();
    admin
        .put("/api/settings/things.most", json!({"value": 5}))
        .await
        .ok();
    admin
        .put("/api/work-days/2027-01-08", json!({"working": false}))
        .await
        .ok();
    admin.post("/api/forget", json!({})).await.ok();
    // The last word of all three has come: nothing after this has what is kept forgotten again.
    let last = Topic::new("cache.things.amount/all");
    while !matches!(heard.recv().await.unwrap(), Said::Changed(topics) if topics.contains(&last)) {}
    // It sees what was, and so it should.
    assert_eq!(before.setting(&MOST, None).await.unwrap(), 3);
    assert!(before.is_working(friday, None).await.unwrap());
    assert_eq!(amount(&before).await.unwrap(), 3);
    let now = looks(&app).await;
    assert_eq!(now.setting(&MOST, None).await.unwrap(), 5);
    assert!(!now.is_working(friday, None).await.unwrap());
    assert_eq!(amount(&now).await.unwrap(), 5);
}

/// Changes the setting and a day, reads all that is kept in memory, and is refused: nothing of it stands.
async fn refused(tx: Tx) -> Result<()> {
    tx.execute(
        "INSERT INTO roka.setting (name, value, changed_at) VALUES ('things.most', '9', now())",
        &[],
    )
    .await?;
    tx.execute(
        "INSERT INTO roka.work_day (day, working, changed_at) VALUES ('2027-01-08', false, now())",
        &[],
    )
    .await?;
    let friday = tx.scalar("SELECT date '2027-01-08'", &[]).await?;
    let seen = (
        tx.setting(&MOST, None).await?,
        tx.is_working(friday, None).await?,
        amount(&tx).await?,
    );
    check(seen == (9, false, 9), "saw_no_change")?;
    Err(refuse("saw_all_changed"))
}

/// What an instance keeps is what was committed: a transaction that saw its own changes and was undone leaves nothing of them.
#[tokio::test]
async fn what_an_undone_transaction_read_is_not_kept() {
    let app = TestApp::start(
        App::new("things", "0.1.0").module(
            Module::new("things")
                .setting(&MOST)
                .routes([post("/api/refused", SIGNED_IN, refused).refuses(&["saw_all_changed"])]),
        ),
        &[],
    )
    .await;
    let bob = app.person("bob").await;
    altered_by_hand(&app).await;
    bob.post("/api/refused", json!({}))
        .await
        .refused(422, "saw_all_changed");
    let now = looks(&app).await;
    assert_eq!(now.setting(&MOST, None).await.unwrap(), 3);
    assert!(
        now.is_working("2027-01-08".parse().unwrap(), None)
            .await
            .unwrap()
    );
    assert_eq!(amount(&now).await.unwrap(), 3);
}

/// What was set when the program took something else counts as not set: what the system says is usual counts, not what Roka or the
/// module says.
#[tokio::test]
async fn what_is_set_and_fits_no_more_is_as_the_system_has_it_where_nobody_set_it() {
    let app = TestApp::start(app().usual(&MOST, 4), &[]).await;
    app.sql::<i32>(
        "INSERT INTO roka.setting (name, value, changed_at) VALUES ('things.most', '\"many\"', now()) RETURNING 1",
        &[],
    )
    .await;
    altered_by_hand(&app).await;
    assert_eq!(looks(&app).await.setting(&MOST, None).await.unwrap(), 4);
}

#[tokio::test]
async fn a_change_that_could_not_be_read_at_once_is_read_by_the_next() {
    let app = TestApp::start(app(), &[]).await;
    assert_eq!(looks(&app).await.setting(&MOST, None).await.unwrap(), 3);
    app.admin()
        .await
        .put("/api/settings/things.most", json!({"value": 5}))
        .await
        .ok();
    let broken = looks(&app).await;
    assert!(broken.execute_nothing().await.is_err());
    assert!(broken.setting(&MOST, None).await.is_err());
    assert_eq!(
        looks(&app).await.setting(&MOST, None).await.unwrap(),
        5,
        "what the broken one was to read is still to be read"
    );
}

/// A statement that goes wrong, after which its transaction reads nothing more.
trait Nothing {
    async fn execute_nothing(&self) -> Result<i32>;
}
impl Nothing for Reader {
    async fn execute_nothing(&self) -> Result<i32> {
        self.scalar("SELECT 1 / 0", &[]).await
    }
}

#[tokio::test]
async fn a_word_that_finds_no_connection_is_told_once_there_is_one() {
    let app = TestApp::start(app(), &[]).await;
    let url = app.program.settings.database.clone();
    // One connection, which somebody has: what is to be told waits two seconds for it and gives up.
    let pool = roka_database::open_copy(&url, 1).unwrap();
    let taken = pool.get().await.unwrap();
    let events = Events::default();
    let mut heard = app.context().events.listen();
    events.tell([Topic::new("thing")]);
    let told = {
        let (events, pool) = (events.clone(), pool.clone());
        tokio::spawn(async move { events.run(&pool).await })
    };
    while pool.status().waiting == 0 {
        tokio::task::yield_now().await;
    }
    while pool.status().waiting > 0 {
        tokio::task::yield_now().await;
    }
    drop(taken);
    let said = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Said::Changed(topics) = heard.recv().await.unwrap() {
                return topics;
            }
        }
    });
    assert!(said.await.expect("told").contains(&Topic::new("thing")));
    told.abort();
}

#[tokio::test]
async fn an_instance_that_hears_nothing_is_not_ready_and_then_knows_what_it_missed() {
    let one = TestApp::start(app(), &[]).await;
    let two = one.again(app(), &[]).await;
    let admin = one.admin().await;
    assert_eq!(two.anyone().get("/readyz").await.status, 200);
    assert_eq!(looks(&two).await.setting(&MOST, None).await.unwrap(), 3);
    let mut heard = two.context().events.listen();
    // Both lose the connection they listen on; a second later they listen again.
    let ended = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND query LIKE 'LISTEN%'";
    let db = roka_database::single(&roka_testing::server())
        .await
        .unwrap();
    assert_eq!(db.query(ended, &[&one.database()]).await.unwrap().len(), 2);
    admin
        .put("/api/settings/things.most", json!({"value": 5}))
        .await
        .ok();
    let away = async {
        while two.anyone().get("/readyz").await.status != 503 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_millis(900), away)
        .await
        .expect("it hears nothing and says it is ready");
    while heard.recv().await.unwrap() != Said::Anything {}
    assert_eq!(two.anyone().get("/readyz").await.status, 200);
    assert_eq!(looks(&two).await.setting(&MOST, None).await.unwrap(), 5);
}

/// Who says himself that something is another now, reads it as he made it, and what others are given is what was committed.
#[tokio::test]
async fn who_changes_it_reads_it_as_it_is_with_him() {
    use roka::cache::Forget as _;
    let app = TestApp::start(app(), &[]).await;
    assert_eq!(amount(&looks(&app).await).await.unwrap(), 3);
    let set = async |n: i32, stands: bool| {
        let (caller, action) = (Caller::system("test"), Action::new("test"));
        let done = app
            .context()
            .transaction(&caller, &action, |tx| async move {
                assert_eq!(amount(&tx).await?, 3);
                tx.execute(
                    "INSERT INTO roka.setting (name, value, changed_at) VALUES ('things.most', to_jsonb($1::int), now())",
                    &[&n],
                )
                .await?;
                tx.forget::<Amount>("all")?;
                assert_eq!(amount(&tx).await?, n);
                check(stands, "not_so")
            });
        done.await
    };
    set(7, false).await.unwrap_err();
    assert_eq!(amount(&looks(&app).await).await.unwrap(), 3);
    set(8, true).await.unwrap();
    assert_eq!(amount(&looks(&app).await).await.unwrap(), 8);
}
