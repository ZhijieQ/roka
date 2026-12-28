//! What is altered counts from the next request on, in the instance that altered it and in every other: also what an instance keeps
//! in its memory, and also where the word that it was altered is still on its way.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use roka::{
    core::{BoundedBy, Bounds, Context, GoesBy, Trees, Within as Whole},
    prelude::*,
};
use roka_testing::{Client, PASSWORD, TestApp, json};

const HALL: Place = Place::new("hall");
const SEE: Permission = Permission::new("halls.see", "See the halls").in_places(&[HALL]);
const MOVE: Permission = Permission::new("halls.move", "Move the halls");
const WARDEN: Role = Role::new("warden", "Warden", &[SEE]);
const MOST: Setting<i32> = Setting::new("halls.most", "Halls at most", || 5).least(1);

/// Who reads which hall is within which waits for this lock: a test holds it to have him read for as long as it wants.
const GATE: i64 = 4711;

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hall {
    id: Id<Hall>,
    within_id: Option<Id<Hall>>,
    name: String,
}
impl Resource for Hall {
    const NAME: &'static str = "hall";
    const TABLE: &'static str = "through.hall";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Deserialize, Schema)]
struct Within {
    within: Option<Id<Hall>>,
}

async fn put_within(tx: Tx, Path(id): Path<Id<Hall>>, Json(to): Json<Within>) -> Result<()> {
    let mut hall: Hall = tx.lock(id, anyone()).await?;
    hall.within_id = to.within;
    tx.save(&mut hall).await?;
    tx.places_moved();
    Ok(())
}

/// How many halls he sees, what is set, and whether a day is worked: all out of what the instance keeps in memory.
#[derive(Serialize, Schema)]
struct Seen {
    halls: usize,
    most: i32,
    monday: bool,
}

async fn seen(db: &Reader) -> Result<Seen> {
    let halls = db
        .caller()
        .reach(SEE)
        .places
        .get("hall")
        .map_or(0, Vec::len);
    let monday = Date::constant(2027, 1, 4);
    Ok(Seen {
        halls,
        most: db.setting(&MOST, None).await?,
        monday: db.is_working(monday, None).await?,
    })
}

async fn looks(db: Reader) -> Result<Json<Seen>> {
    seen(&db).await.map(Json)
}

async fn put_out(tx: &Tx, id: Id<Hall>) -> Result<()> {
    let mut hall: Hall = tx.lock(id, anyone()).await?;
    hall.within_id = None;
    tx.save(&mut hall).await?;
    tx.places_moved();
    Ok(())
}

/// What a request sees of its own doing: in the transaction that moved a hall, in the next one, and where it was undone.
async fn moves(visit: Visit, Path(id): Path<Id<Hall>>) -> Result<Json<Vec<usize>>> {
    let around = |trees: &Trees| trees.above(HALL.at(id)).len();
    let before = around(&*visit.reader().await?.trees().await?);
    let undone = visit.transaction(|tx| async move {
        put_out(&tx, id).await?;
        around(&*tx.trees().await?);
        Err::<(), _>(refuse("not_so"))
    });
    assert!(undone.await.is_err());
    let early = visit.reader().await?;
    let _: i32 = early.scalar("SELECT 1", &[]).await?;
    let still = around(&*visit.reader().await?.trees().await?);
    let within = visit.transaction(|tx| async move {
        put_out(&tx, id).await?;
        Ok(around(&*tx.trees().await?))
    });
    let within = within.await?;
    // The marks are read anew for the request, and one that began before sees what was: it does not have that kept for others.
    visit.context().within_for(visit.caller()).await?;
    assert_eq!(around(&*early.trees().await?), before);
    let after = around(&*visit.reader().await?.trees().await?);
    Ok(Json(vec![before, still, within, after]))
}

/// Nothing is closed, and the mark is asked for all the same.
struct Open;
impl Bounds for Open {
    fn now<'a>(&'a self, _: &'a Context, by: GoesBy<'a>) -> BoxFuture<'a, Result<Arc<Whole>>> {
        Box::pin(async move { by.mark().await.map(|_| Arc::default()) })
    }
}

fn halls() -> App {
    let module = Module::new("halls")
        .resource::<Hall>()
        .nested_place(
            HALL,
            "SELECT id, within_id FROM through.hall WHERE pg_advisory_xact_lock_shared(4711) IS NOT NULL",
        )
        .role(WARDEN)
        .setting(&MOST)
        .routes([
            get("/api/seen", SIGNED_IN, looks),
            put("/api/halls/{id}", MOVE, put_within),
            post("/api/halls/{id}/out", MOVE, moves).repeatable("out is out"),
        ]);
    App::new("halls", "0.1.0")
        .migrations(migrations!("through"))
        .share(BoundedBy(Box::new(Open)))
        .module(module)
}

/// A hall within a hall within a hall, and who watches over the outermost and all within.
struct Halls {
    app: TestApp,
    inner: String,
    warden: Client,
}

impl Halls {
    async fn open() -> Self {
        let app = TestApp::start(halls(), &[]).await;
        let ids = [1, 2, 3].map(uuid::Uuid::from_u128);
        let mut within = None;
        for id in ids {
            let sql = "INSERT INTO through.hall (id, within_id, name) VALUES ($1, $2, 'a hall') RETURNING id";
            app.sql::<uuid::Uuid>(sql, &[&id, &within]).await;
            within = Some(id);
        }
        let warden = app.person("warden").await;
        let account = warden.get("/api/me").await.ok()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let body = json!({"account_id": account, "role": "warden", "scope": "place", "place_kind": "hall", "place_id": ids[0], "below": true});
        app.admin().await.post("/api/grants", body).await.ok();
        Self {
            app,
            inner: ids[2].to_string(),
            warden,
        }
    }
    async fn put_innermost_outside(&self) {
        let at = format!("/api/halls/{}", self.inner);
        let admin = self.app.admin().await;
        admin.put(&at, json!({"within": null})).await.ok();
    }
}

async fn number(who: &Client) -> i64 {
    who.get("/api/seen").await.ok()["halls"].as_i64().unwrap()
}

/// The word of what was altered before comes while the places are read: what is read counts all the same, not what was before it.
#[tokio::test]
async fn a_word_that_comes_while_the_places_are_read_does_not_bring_back_what_was() {
    let halls = Halls::open().await;
    assert_eq!(number(&halls.warden).await, 3);
    halls.put_innermost_outside().await;
    let gate = halls.app.owner_connection().await;
    gate.execute("SELECT pg_advisory_lock($1)", &[&GATE])
        .await
        .unwrap();
    let opens = async {
        let waits = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted AND objid = 4711";
        while halls.app.sql::<i64>(waits, &[]).await != [1] {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        halls.app.hears(&halls.app).await;
        gate.execute("SELECT pg_advisory_unlock($1)", &[&GATE])
            .await
            .unwrap();
    };
    let (sees, ()) = tokio::join!(number(&halls.warden), opens);
    assert_eq!(sees, 2);
}

/// Another instance is asked at once, long before the word reaches it.
#[tokio::test]
async fn what_one_instance_altered_counts_at_the_next_request_to_another() {
    let halls = Halls::open().await;
    let other = halls.app.again(self::halls(), &[]).await;
    let there = other.anyone().signed_in("warden", PASSWORD).await;
    let before = there.get("/api/seen").await.ok();
    assert_eq!(before, json!({"halls": 3, "most": 5, "monday": true}));
    let admin = halls.app.admin().await;

    halls.put_innermost_outside().await;
    assert_eq!(number(&there).await, 2);

    let most = json!({"value": 7});
    admin.put("/api/settings/halls.most", most).await.ok();
    assert_eq!(there.get("/api/seen").await.ok()["most"], 7);

    let off = json!({"working": false});
    admin.put("/api/work-days/2027-01-04", off).await.ok();
    assert_eq!(there.get("/api/seen").await.ok()["monday"], false);
}

#[tokio::test]
async fn a_request_goes_by_what_it_altered_itself_once_and_only_where_it_stands() {
    let halls = Halls::open().await;
    let at = format!("/api/halls/{}/out", halls.inner);
    let admin = halls.app.admin().await;
    assert_eq!(admin.post(&at, json!({})).await.ok(), json!([2, 2, 0, 0]));
    assert_eq!(number(&halls.warden).await, 2);
}
