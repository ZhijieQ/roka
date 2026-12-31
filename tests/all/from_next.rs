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
use roka_testing::{Client, PASSWORD, TestApp, Value, json};

use crate::none_begins_with_a_database;

const HALL: Place = Place::new("hall");
const SEE: Permission = Permission::new("halls.see", "See the halls").in_places(&[HALL]);
const MOVE: Permission = Permission::new("halls.move", "Move the halls");
const WARDEN: Role = Role::new("warden", "Warden", &[SEE]);
const MOST: Setting<i32> = Setting::new("halls.most", "Halls at most", || 5).least(1);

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

/// The same said beside the halls.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Way {
    hall_id: Id<Hall>,
    within_id: Id<Hall>,
}
impl Part for Way {
    const TABLE: &'static str = "through.hall_way";
    const OF: &'static str = "hall_id";
    const ORDER_BY: &'static str = "within_id";
    type Of = Hall;
}

#[derive(Deserialize, Schema)]
struct Within {
    within: Option<Id<Hall>>,
}

async fn put_within(tx: Tx, Path(id): Path<Id<Hall>>, Json(to): Json<Within>) -> Result<()> {
    let mut hall: Hall = tx.lock(id, anyone()).await?;
    hall.within_id = to.within;
    tx.save(&mut hall).await?;
    let way = to.within.map(|within_id| Way {
        hall_id: id,
        within_id,
    });
    tx.replace_parts(id, way.as_slice()).await
}

#[derive(Deserialize, Schema)]
struct Called {
    name: String,
}

async fn call(tx: Tx, Path(id): Path<Id<Hall>>, Json(it): Json<Called>) -> Result<()> {
    let mut hall: Hall = tx.lock(id, anyone()).await?;
    hall.name = it.name;
    tx.save(&mut hall).await
}

async fn pull_down(tx: Tx, Path(id): Path<Id<Hall>>) -> Result<()> {
    let hall: Hall = tx.lock(id, anyone()).await?;
    tx.delete(&hall).await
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
    tx.save(&mut hall).await
}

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
    visit.context().within_for(visit.caller()).await?;
    assert_eq!(around(&*early.trees().await?), before);
    let after = around(&*visit.reader().await?.trees().await?);
    Ok(Json(vec![before, still, within, after]))
}

struct Open;
impl Bounds for Open {
    fn now<'a>(&'a self, _: &'a Context, by: GoesBy<'a>) -> BoxFuture<'a, Result<Arc<Whole>>> {
        Box::pin(async move { by.mark().await.map(|_| Arc::default()) })
    }
}

fn halls() -> App {
    halls_by(
        "SELECT id, within_id FROM through.hall WHERE pg_advisory_xact_lock_shared(4711) IS NOT NULL",
    )
}
fn halls_by(which_within_which: &'static str) -> App {
    let module = Module::new("halls")
        .resource::<Hall>()
        .part::<Way>()
        .nested_place(HALL, which_within_which)
        .role(WARDEN)
        .setting(&MOST)
        .routes([
            get("/api/seen", SIGNED_IN, looks),
            put("/api/halls/{id}", MOVE, put_within),
            put("/api/halls/{id}/name", MOVE, call),
            delete("/api/halls/{id}", MOVE, pull_down),
            post("/api/halls/{id}/out", MOVE, moves).repeatable("out is out"),
        ]);
    App::new("halls", "0.1.0")
        .migrations(migrations!("through"))
        .share(BoundedBy(Box::new(Open)))
        .module(module)
}

struct Halls {
    app: TestApp,
    inner: String,
    warden: Client,
}

impl Halls {
    async fn open() -> Self {
        Self::of(halls()).await
    }
    async fn of(app: App) -> Self {
        let app = TestApp::start(app, &[]).await;
        let ids = [1, 2, 3].map(uuid::Uuid::from_u128);
        let mut within = None;
        for id in ids {
            let sql = "INSERT INTO through.hall (id, within_id, name) VALUES ($1, $2, 'a hall') RETURNING id";
            app.sql::<uuid::Uuid>(sql, &[&id, &within]).await;
            let sql = "INSERT INTO through.hall_way SELECT $1, $2 WHERE $2::uuid IS NOT NULL RETURNING hall_id";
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
        self.put_innermost(Value::Null).await;
    }
    async fn put_innermost(&self, within: Value) {
        let at = format!("/api/halls/{}", self.inner);
        let admin = self.app.admin().await;
        admin.put(&at, json!({"within": within})).await.ok();
    }
}

async fn number(who: &Client) -> i64 {
    who.get("/api/seen").await.ok()["halls"].as_i64().unwrap()
}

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
async fn what_is_in_a_role_counts_at_the_next_request_whoever_altered_it() {
    let halls = Halls::open().await;
    let other = halls.app.again(self::halls(), &[]).await;
    let there = other.anyone().in_session(&halls.warden.session());
    assert_eq!((number(&halls.warden).await, number(&there).await), (3, 3));
    let by_hand = halls.app.owner_connection().await;
    for (permissions, before, after) in [("{}", 3, 0), ("{halls.see}", 0, 3)] {
        let alters = format!(
            "BEGIN; UPDATE roka_permissions.role SET permissions = '{permissions}' WHERE name = 'warden'"
        );
        by_hand.batch_execute(&alters).await.unwrap();
        assert_eq!(number(&there).await, before);
        by_hand.batch_execute("COMMIT").await.unwrap();
        assert_eq!(number(&there).await, after);
        assert_eq!(number(&halls.warden).await, after);
    }
}

#[tokio::test]
async fn a_request_goes_by_what_it_altered_itself_once_and_only_where_it_stands() {
    let halls = Halls::open().await;
    let at = format!("/api/halls/{}/out", halls.inner);
    let admin = halls.app.admin().await;
    assert_eq!(admin.post(&at, json!({})).await.ok(), json!([2, 2, 0, 0]));
    assert_eq!(number(&halls.warden).await, 2);
}

#[tokio::test]
async fn a_place_moves_with_its_record_and_with_the_parts_of_it() {
    let mut seen = Vec::new();
    for sql in [
        "SELECT id, within_id FROM through.hall",
        "SELECT ID, Within_ID FROM Through.Hall",
        "SELECT hall_id, within_id FROM through.hall_way",
    ] {
        let halls = Halls::of(halls_by(sql)).await;
        let other = halls.app.again(halls_by(sql), &[]).await;
        let there = other.anyone().in_session(&halls.warden.session());
        let first = number(&there).await;
        let admin = halls.app.admin().await;
        let at = format!("/api/halls/{}", halls.inner);

        let mark = "SELECT places::text FROM roka.in_memory";
        let before = halls.app.sql::<String>(mark, &[]).await;
        let name = json!({"name": "another"});
        admin.put(&format!("{at}/name"), name).await.ok();
        assert_eq!(halls.app.sql::<String>(mark, &[]).await, before, "{sql}");

        halls.put_innermost_outside().await;
        let outside = number(&there).await;
        halls.put_innermost(json!(uuid::Uuid::from_u128(2))).await;
        let inside = number(&there).await;
        admin.delete(&at).await.ok();
        let deleted = number(&there).await;
        let back = json!({"kind": "hall", "record_id": halls.inner});
        admin.post("/api/bin/take-back", back).await.ok();
        let back = number(&there).await;
        seen.push((sql, [first, outside, inside, deleted, back]));
    }
    let all_right = seen.iter().all(|(_, seen)| *seen == [3, 2, 3, 2, 3]);
    assert!(all_right, "{seen:#?}");
}

#[tokio::test]
async fn places_read_from_what_is_no_table_of_a_record_do_not_start() {
    let no = "no table of a record (Module::resource, Module::part)";
    none_begins_with_a_database([
        (halls_by("SELECT id, within_id FROM hall"), "names no table"),
        (halls_by("SELECT id, within_id FROM through.hall_seen"), no),
        (
            halls_by("SELECT h.id, s.within_id FROM through.hall h JOIN through.hall_seen s ON s.id = h.id"),
            no,
        ),
        (
            halls_by("SELECT id, within_id FROM through.hall WHERE EXISTS (SELECT FROM roka.goes_by_key())"),
            no,
        ),
        (
            halls_by("SELECT h.id, w.within_id FROM through.hall h LEFT JOIN hall_ways w ON w.hall_id = h.id"),
            "reads public.hall_ways, which is no table of a record",
        ),
    ])
    .await;
}

#[tokio::test]
async fn what_was_kept_before_the_database_was_brought_back_does_not_count() {
    let halls = Halls::open().await;
    assert_eq!(number(&halls.warden).await, 3);
    let by_hand = halls.app.owner_connection().await;
    let puts = |permissions: &str| {
        format!(
            "UPDATE roka_permissions.role SET permissions = '{permissions}' WHERE name = 'warden'"
        )
    };
    let run = async |sql: &str| by_hand.batch_execute(sql).await.unwrap();
    run("CREATE TEMP TABLE was AS TABLE roka.in_memory").await;
    run(&puts("{}")).await;
    assert_eq!(number(&halls.warden).await, 0);

    run("ALTER TABLE roka_permissions.role DISABLE TRIGGER USER").await;
    run(&puts("{halls.see}")).await;
    run("ALTER TABLE roka_permissions.role ENABLE TRIGGER USER").await;
    run("UPDATE roka.in_memory m SET (roles, rights) = (was.roles, was.rights) FROM was").await;
    run(&puts("{halls.see,halls.move}")).await;
    assert_eq!(number(&halls.warden).await, 3);
}

#[tokio::test]
async fn who_held_something_before_an_upgrade_holds_it_at_his_first_request_after_it() {
    const STOOD: &str = "INSERT INTO through.hall (id, within_id, name) VALUES
        ('00000000-0000-0000-0000-000000000001', NULL, 'outer'), ('00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000001', 'inner');
      INSERT INTO roka_accounts.account (id, kind, state, created_at) VALUES ('00000000-0000-0000-0000-000000000009', 'person', 'active', '2027-01-01');
      INSERT INTO roka_accounts.session (id, digest, kind, account_id, begun_at, seen_at)
        VALUES (gen_random_uuid(), sha256('before'), 'browser', '00000000-0000-0000-0000-000000000009', '2027-01-04T08:59:00Z', '2027-01-04T08:59:00Z');
      INSERT INTO roka_permissions.role (name, title, permissions, edited) VALUES ('night', 'Night watch', '{halls.see}', true);
      INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at)
        VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000009', 'night', 'place', 'hall', '00000000-0000-0000-0000-000000000001', '2027-01-01')";
    let before = ("permissions", "20261230232711_roles_in_memory.sql");
    let app = TestApp::upgraded(halls(), &[], before, STOOD).await;
    let his = app.anyone().in_session("before");
    assert_eq!(number(&his).await, 2);
    let sql =
        "UPDATE roka_permissions.role SET permissions = '{}' WHERE name = 'night' RETURNING 1";
    app.sql::<i32>(sql, &[]).await;
    assert_eq!(number(&his).await, 0);
}
