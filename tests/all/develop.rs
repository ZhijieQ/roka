//! A system for trying: filled with what is made up, gone through from the seats of those in it, and emptied; and the real one, in which
//! nothing of that is there.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use jiff::civil::date;
use roka::{
    Putting, RESET, TRY_OUT,
    graphql::{Graphql, Whole},
    prelude::*,
};
use roka_testing::{Client, PASSWORD, TestApp, Value, json};
use uuid::{Uuid, uuid};

use crate::{
    cold::presses,
    warm::{DAY, Shop},
};

const FRONT: Uuid = uuid!("018f0000-0000-7000-8000-000000000001");
const LIN: Uuid = uuid!("018f0000-0000-7000-8000-000000000002");
const CHEN: Uuid = uuid!("018f0000-0000-7000-8000-000000000003");

const SEE: Permission = Permission::new("yard.see", "See all boxes");
const KEEPER: Role = Role::new("keeper", "Keeper", &[SEE]);
const TRYER: Role = Role::new("tryer", "Tries for the customer", &[TRY_OUT, RESET]);
const DEVELOP: &[(&str, &str)] = &[("APP_SYSTEM", "develop")];

#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
struct Gate {
    id: Id<Gate>,
    name: String,
    keeper_id: Option<Id<Account>>,
    version: i64,
}
impl Resource for Gate {
    const NAME: &'static str = "gate";
    const TABLE: &'static str = "yard.gate";
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn version() -> Option<Column<Self, i64>> {
        Some(Gate::version)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
struct Crate {
    id: Id<Crate>,
    number: i64,
    gate_id: Id<Gate>,
    owner_id: Id<Account>,
    came_on: Date,
    note: String,
}
impl Resource for Crate {
    const NAME: &'static str = "box";
    const TABLE: &'static str = "yard.box";
    fn visible() -> Rule<Self> {
        Crate::owner_id.is_caller().or(may(SEE))
    }
}

#[derive(Deserialize, Schema)]
struct Brought {
    note: String,
    file: Option<Id<File>>,
}

async fn bring(tx: Tx, Json(it): Json<Brought>) -> Result<Json<Crate>> {
    let new = Crate {
        id: tx.new_id(),
        number: tx.sequence_number("yard.box_number").await?,
        gate_id: Id::new(FRONT),
        owner_id: tx.account()?,
        came_on: date(2027, 1, 4),
        note: it.note,
    };
    tx.insert(&new).await?;
    tx.attach(&new, it.file.as_slice()).await?;
    Ok(Json(new))
}
async fn numbers(db: Reader) -> Result<Json<Vec<i64>>> {
    let all = db.find_all(anyone::<Crate>()).await?;
    let mut all: Vec<i64> = all.into_iter().map(|one| one.number).collect();
    all.sort_unstable();
    Ok(Json(all))
}
async fn call(tx: Tx, Path(name): Path<String>) -> Result<()> {
    let mut gate: Gate = tx
        .unchecked("anybody may in a test")
        .lock(Id::new(FRONT))
        .await?;
    gate.name = name;
    tx.save(&mut gate).await
}

const WRITTEN: &str = r#"[
  {"id": "018f0000-0000-7000-8000-000000000004", "number": 7, "gate_id": "018f0000-0000-7000-8000-000000000001", "owner_id": "018f0000-0000-7000-8000-000000000002", "came_on": "2027-03-01", "note": "tea of {year:2027-03-01}"},
  {"id": "018f0000-0000-7000-8000-000000000005", "number": 8, "gate_id": "018f0000-0000-7000-8000-000000000001", "owner_id": "018f0000-0000-7000-8000-000000000003", "came_on": "2027-02-19", "note": "salt"}
]"#;

async fn gates(put: Putting) -> Result<()> {
    put.person(Id::new(LIN), "lin", &[]).await?;
    put.person(Id::new(CHEN), "chen", &[]).await?;
    let gate = Gate {
        id: Id::new(FRONT),
        name: "front".to_owned(),
        keeper_id: Some(Id::new(CHEN)),
        version: 1,
    };
    put.records(vec![gate]).await
}
async fn boxes(put: Putting) -> Result<()> {
    put.records(put.read::<Vec<Crate>>(WRITTEN)?).await?;
    put.grant(Id::new(CHEN), &KEEPER, None).await?;
    put.goes_on("yard.box_number", 8).await
}

fn yard() -> App {
    let now: Timestamp = "2027-03-01T01:30:00Z".parse().unwrap();
    App::new("yard", "0.1.0")
        .migrations(migrations!("develop"))
        .module(
            Module::new("yard")
                .resource::<Gate>()
                .resource::<Crate>()
                .permissions(&[SEE])
                .role(KEEPER)
                .role(TRYER)
                .keeps(&["yard.gate"])
                .seats_by("SELECT a.id AS account_id, initcap(l.value) AS name, 'Yard' AS place FROM roka_accounts.account a JOIN roka_accounts.login l ON l.account_id = a.id WHERE a.id = ANY ($1)")
                .routes([
                    get("/api/boxes", SIGNED_IN, numbers),
                    post("/api/boxes", SIGNED_IN, bring),
                    post("/api/front/{name}", SIGNED_IN, call),
                ]),
        )
        .prepared("yard", now, gates)
        .prepared("yard", now, boxes)
}

/// The yard for trying, filled, and one who may try it.
async fn filled() -> (TestApp, Client, String) {
    filled_of(yard()).await
}

async fn filled_of(system: App) -> (TestApp, Client, String) {
    let app = TestApp::start(system, DEVELOP).await;
    let filled = app.program.seed("yard").await.unwrap().unwrap();
    assert!(filled.administrator.is_some());
    assert!(app.program.seed("yard").await.unwrap().is_none());
    let eve = app.person("eve").await;
    let id = eve.account().await;
    app.grant(&id, "tryer", None).await;
    (app, eve, id)
}

async fn sits(who: &Client, whose: Uuid) {
    let at = who.post(&format!("/api/seats/{whose}"), json!({})).await;
    assert_eq!(at.ok()["account_id"], json!(whose));
}
async fn count(app: &TestApp, of: &str) -> i64 {
    app.sql::<i64>(&format!("SELECT count(*) FROM {of}"), &[])
        .await[0]
}
/// All that is there of what a reset would touch.
async fn all_there(app: &TestApp) -> String {
    let sql = "SELECT concat_ws('/', (SELECT json_agg(b ORDER BY id)::text FROM yard.box b), (SELECT json_agg(g ORDER BY id)::text FROM yard.gate g), (SELECT json_agg(f ORDER BY id)::text FROM roka_files.file f), (SELECT json_agg(a ORDER BY id)::text FROM roka_accounts.account a), (SELECT json_agg(n ORDER BY id)::text FROM roka_permissions.grant n), (SELECT count(*) FROM roka.audit WHERE outcome = 'done'), (SELECT last_value FROM yard.box_number))";
    app.sql::<String>(sql, &[]).await.remove(0)
}

/// The clock stands eight weeks before the week it was written for, on the same day of the week: so far is all of it moved.
#[tokio::test]
async fn what_is_written_down_goes_in_as_it_is_in_the_week_it_is_put_in() {
    let (app, ..) = filled().await;
    let boxes = "SELECT number || ' ' || came_on || ' ' || note FROM yard.box ORDER BY number";
    assert_eq!(
        app.sql::<String>(boxes, &[]).await,
        ["7 2027-01-04 tea of 2027", "8 2026-12-25 salt"]
    );
    let system = app.anyone().get("/api/system").await.ok();
    assert_eq!(system["system"], "develop");
    assert_eq!(system["data_since"], json!(app.now()));
}

/// He sees and does what the other does, it is written down that it was he, and what stays he does not change by it.
#[tokio::test]
async fn whoever_may_try_sits_in_the_seat_of_one_who_is_made_up() {
    let (app, eve, id) = filled().await;
    let seats = eve.get("/api/seats").await.ok();
    assert_eq!(
        seats,
        json!([
            {"account_id": CHEN, "username": "chen", "name": "Chen", "place": "Yard", "roles": ["Keeper"]},
            {"account_id": LIN, "username": "lin", "name": "Lin", "place": "Yard", "roles": []},
        ])
    );
    assert_eq!(eve.get("/api/boxes").await.ok(), json!([]));
    sits(&eve, LIN).await;
    assert_eq!(eve.account().await, LIN.to_string());
    assert_eq!(eve.get("/api/boxes").await.ok(), json!([7]));
    let made = eve.post("/api/boxes", json!({"note": "new"})).await.ok();
    assert_eq!(
        (&made["number"], &made["owner_id"]),
        (&json!(9), &json!(LIN))
    );
    let by = "SELECT account_id::text || ' ' || acting_id::text FROM roka.audit WHERE kind = 'box' AND op = 'insert' AND way = 'person'";
    assert_eq!(app.sql::<String>(by, &[]).await, [format!("{LIN} {id}")]);
    let now = eve.get("/api/seats/now").await.ok();
    assert_eq!(
        (&now["seat"], &now["himself"]["account_id"]),
        (&json!(LIN), &json!(id))
    );
    assert_eq!(now["himself"]["username"], "eve");
    let may = now["himself"]["permissions"].as_array().unwrap();
    assert!(may.contains(&json!("system.try_out")), "{may:?}");

    for no in [
        eve.post("/api/front/back", json!({})).await,
        eve.put(
            "/api/me/password",
            json!({"password": "another long password"}),
        )
        .await,
        eve.put("/api/me/time-zone", json!({"time_zone": "Asia/Tokyo"}))
            .await,
    ] {
        assert_eq!(no.body["reason"], "seated", "{}", no.body);
        no.refused(403, "not_allowed");
    }
    // How it looks to her is hers from any seat.
    let looks = json!({"of": id, "values": {"dress": "ink"}});
    eve.put("/api/me/kept", looks.clone()).await.ok();
    assert_eq!(eve.get("/api/me/kept").await.ok(), looks);
    // From one seat into another, and out of it.
    sits(&eve, CHEN).await;
    assert_eq!(eve.get("/api/me/kept").await.ok(), looks);
    assert_eq!(eve.get("/api/boxes").await.ok(), json!([7, 8, 9]));
    eve.post("/api/seats/leave", json!({})).await.ok();
    assert_eq!(eve.account().await, id);
    assert_eq!(eve.get("/api/seats/now").await.ok()["seat"], json!(null));
    eve.post("/api/front/back", json!({})).await.ok();
}

/// What a page begins with at once is of him in whose seat he sits; what is asked as who he is himself he asks alone then.
#[tokio::test]
async fn in_the_seat_of_another_what_is_his_own_is_no_part_of_a_whole() {
    const BEGINS: &[Whole] = &[Whole {
        id: "begins",
        addresses: &["/api/me", "/api/me/kept"],
    }];
    let (_app, eve, id) = filled_of(yard().graphql(Graphql::new().whole(BEGINS))).await;
    let told = eve.get("/api/graphql?id=begins").await.ok();
    assert_eq!(told["data"]["/api/me"]["id"], json!(id));
    assert_eq!(
        told["data"]["/api/me/kept"],
        eve.get("/api/me/kept").await.ok()
    );
    sits(&eve, LIN).await;
    let told = eve.get("/api/graphql?id=begins").await.ok();
    assert_eq!(told["data"]["/api/me"]["id"], json!(LIN));
    assert_eq!(told["data"]["/api/me/kept"], Value::Null);
    assert_eq!(told["errors"][0]["extensions"]["code"], "not_a_part");
}

/// Nobody else is made to stand for: neither somebody real, nor by who may not, nor by a key.
#[tokio::test]
async fn nobody_sits_where_he_may_not() {
    let (app, eve, id) = filled().await;
    let bob = app.person("bob").await;
    let bobs = bob.account().await;
    bob.get("/api/seats").await.refused(403, "not_allowed");
    let lins = format!("/api/seats/{LIN}");
    bob.post(&lins, json!({})).await.refused(403, "not_allowed");
    assert_eq!(bob.account().await, bobs);
    let real = eve.post(&format!("/api/seats/{bobs}"), json!({})).await;
    real.refused(422, "not_a_seat");
    let none = format!("/api/seats/{}", Uuid::nil());
    eve.post(&none, json!({})).await.refused(404, "not_found");
    let (program, account) = app.program("script").await;
    app.grant(&account.to_string(), "tryer", None).await;
    program
        .post(&lins, json!({}))
        .await
        .refused(422, "not_a_session");

    // Taken from him, it is over at once, and he is himself.
    sits(&eve, LIN).await;
    app.revoke(&id, "tryer").await;
    app.hears(&app).await;
    assert_eq!(eve.account().await, id);
    eve.get("/api/seats").await.refused(403, "not_allowed");
    // Given again, he begins as himself.
    let now = eve.get("/api/seats/now").await.ok();
    assert_eq!(now["seat"], json!(null));
}

#[tokio::test]
async fn nobody_signs_in_as_one_who_is_made_up() {
    let (app, ..) = filled().await;
    let admin = app.admin().await;
    let of = |what: &str| format!("/api/accounts/{LIN}/{what}");
    let no = admin
        .put(&of("password"), json!({"password": PASSWORD}))
        .await;
    no.refused(422, "account_shut");
    let no = admin.post(&of("link"), json!({})).await;
    no.refused(422, "account_shut");
    let sql = format!("UPDATE roka_accounts.account SET password = 'x' WHERE id = '{LIN}'");
    let owner = app.owner_connection().await;
    assert!(owner.batch_execute(&sql).await.is_err());
    let no = json!({"login": "lin", "password": PASSWORD});
    let no = app.anyone().post("/api/auth/login", no).await;
    no.refused(401, "login_failed");
}

/// Whoever is asked to try it is handed a password: no letter goes to him, and none has to.
#[tokio::test]
async fn somebody_is_handed_a_password_in_a_system_for_trying_only() {
    let new = json!({"kind": "person", "username": "ann", "password": PASSWORD});
    let app = TestApp::start(yard(), DEVELOP).await;
    let made = app.admin().await.post("/api/accounts", new.clone()).await;
    let made = made.ok();
    assert_eq!(made["link"], json!(null));
    app.anyone().signed_in("ann", PASSWORD).await;
    let at = format!(
        "/api/accounts/{}/password",
        made["account"]["id"].as_str().unwrap()
    );
    let other = json!({"password": "handed over anew"});
    app.admin().await.put(&at, other.clone()).await.ok();
    app.anyone().signed_in("ann", "handed over anew").await;

    let real = TestApp::start(yard(), &[]).await;
    let admin = real.admin().await;
    let no = admin.post("/api/accounts", new).await;
    no.refused(422, "password_of_guest");
    let id = real.person("ann").await.account().await;
    let at = format!("/api/accounts/{id}/password");
    admin.put(&at, other).await.refused(422, "not_a_guest");
}

/// Nothing of it is there, however it is asked for.
#[tokio::test]
async fn the_real_system_has_no_seats_and_is_not_filled() {
    let app = TestApp::start(yard(), &[]).await;
    let admin = app.admin().await;
    assert_eq!(
        app.anyone().get("/api/system").await.ok(),
        json!({"system": "main"})
    );
    for at in ["/api/seats", "/api/seats/now", "/api/system/reset"] {
        admin.get(at).await.refused(404, "not_found");
    }
    let empty = admin.post("/api/system/reset", json!({})).await;
    empty.refused(404, "not_found");
    let roles = admin.get("/api/roles").await.ok().to_string();
    assert!(roles.contains("keeper"), "{roles}");
    assert!(!roles.contains("tryer"), "{roles}");
    let no = app.program.seed("yard").await.unwrap_err().to_string();
    assert!(no.contains("this is the real system"), "{no}");
    assert_eq!(count(&app, "yard.box").await, 0);
}

/// What was done goes, with its files, wherever they were on their way; what is made up is as at the beginning, also where it stays; who may
/// come in, and what he may, stays.
#[tokio::test]
async fn it_is_emptied_and_begins_anew() {
    let (app, eve, id) = filled().await;
    let sent = async || {
        let sent = eve.upload("a.pdf", b"%PDF-1.4 hello".to_vec()).await;
        sent.ok()["id"].as_str().unwrap().to_owned()
    };
    let (his, _loose) = (sent().await, sent().await);
    let new = json!({"note": "new", "file": his});
    eve.post("/api/boxes", new).await.ok();
    let half = json!({"name": "film.mp4", "size": 9_000_000, "mark": "a"});
    eve.post("/api/files/unfinished", half).await.ok();
    eve.post("/api/front/back", json!({})).await.ok();
    let looks = json!({"of": id, "values": {"dress": "ink"}});
    eve.put("/api/me/kept", looks.clone()).await.ok();
    app.grant(&LIN.to_string(), "keeper", None).await;

    let seen = eve.get("/api/system/reset").await.ok();
    assert_eq!(
        (&seen["system"], &seen["database"]),
        (&json!("develop"), &json!("develop"))
    );
    assert_eq!(seen["goes"], json!([{"kind": "box", "count": 3}]));
    assert!(seen["stays"].as_array().unwrap().contains(&json!("gate")));
    assert!(seen["at_it"].as_array().unwrap().contains(&json!(id)));
    assert_eq!(seen["last"], json!(null));

    app.away(jiff::SignedDuration::from_mins(11));
    let nothing = json!({});
    let no = eve.post("/api/system/reset", nothing.clone()).await;
    no.refused(401, "confirmation_required");
    let shown = json!({"password": PASSWORD});
    eve.post("/api/auth/confirm", shown).await.ok();
    let mut now = eve.live("/api/seats/now").await;
    let within = Duration::from_secs(5);
    let before = now.next(within).await.unwrap();
    let done = eve.post("/api/system/reset", nothing).await.ok();
    assert_eq!(done, json!({"gone": 3, "put_in": 3}));
    let after = now.next(within).await.unwrap();
    assert_ne!(before["data_since"], after["data_since"]);

    let boxes = "SELECT string_agg(number || ' ' || note, ', ' ORDER BY number) FROM yard.box";
    assert_eq!(
        app.sql::<String>(boxes, &[]).await,
        ["7 tea of 2027, 8 salt"]
    );
    assert_eq!(
        app.sql::<String>("SELECT name FROM yard.gate", &[]).await,
        ["front"]
    );
    let held =
        "SELECT account_id FROM roka_permissions.grant WHERE role = 'keeper' AND ended_at IS NULL";
    assert_eq!(app.sql::<Uuid>(held, &[]).await, [CHEN]);
    app.work().await;
    app.rounds().await;
    app.work().await;
    assert_eq!(count(&app, "roka_files.file").await, 0);
    let left = walk(&app.files());
    assert!(left.is_empty(), "{left:?}");

    // He goes on where he was, and the next number is as if nothing had been.
    assert_eq!(eve.account().await, id);
    assert_eq!(eve.get("/api/me/kept").await.ok(), looks);
    let made = eve.post("/api/boxes", json!({"note": "again"})).await.ok();
    assert_eq!(made["number"], json!(9));
    let last = eve.get("/api/system/reset").await.ok();
    assert_eq!(last["last"]["by"], json!(id));
}

/// What a scanner was still to look at goes with the files that go; those that stay are looked at all the same.
#[tokio::test]
async fn no_scanner_looks_at_what_went() {
    let (app, eve, id) = filled().await;
    for name in ["a", "b"] {
        eve.upload(name, b"%PDF-1.4 hello".to_vec()).await.ok();
    }
    let looked_at = "
        UPDATE roka_files.file SET kind = 'gate', record_id = (SELECT id FROM yard.gate) WHERE name = 'b.png';
        UPDATE roka_files.file SET held = 'checking';
        INSERT INTO roka_files.look (file, turn, large, due, came, since) SELECT id, 0, false, now(), now(), now() FROM roka_files.file";
    let owner = app.owner_connection().await;
    owner.batch_execute(looked_at).await.unwrap();
    let told = "INSERT INTO roka_files.virus_told (account_id, at) VALUES ($1, now())";
    owner
        .execute(told, &[&id.parse::<Uuid>().unwrap()])
        .await
        .unwrap();
    app.program.reset().await.unwrap();
    let left = "SELECT f.name || ' ' || f.held FROM roka_files.look l JOIN roka_files.file f ON f.id = l.file";
    assert_eq!(app.sql::<String>(left, &[]).await, ["b.png checking"]);
    assert_eq!(count(&app, "roka_files.virus_told").await, 0);
    assert_eq!(count(&app, "roka_files.scanner").await, 1);
}

fn walk(at: &std::path::Path) -> Vec<std::path::PathBuf> {
    let all = std::fs::read_dir(at).into_iter().flatten().flatten();
    let each = all.flat_map(|one| {
        let at = one.path();
        if at.is_dir() { walk(&at) } else { vec![at] }
    });
    each.collect()
}

#[tokio::test]
async fn one_empties_it_at_a_time_and_only_who_may() {
    let (app, eve, _) = filled().await;
    let bob = app.person("bob").await;
    let no = bob.post("/api/system/reset", json!({})).await;
    no.refused(403, "not_allowed");
    sits(&eve, LIN).await;
    app.grant(&LIN.to_string(), "administrator", None).await;
    let no = eve.post("/api/system/reset", json!({})).await;
    assert_eq!(no.body["reason"], "seated", "{}", no.body);
    no.refused(403, "not_allowed");
    eve.post("/api/seats/leave", json!({})).await.ok();
    let other = app.owner_connection().await;
    other
        .batch_execute(
            "BEGIN; SELECT pg_advisory_xact_lock(hashtextextended('roka.system.reset', 0))",
        )
        .await
        .unwrap();
    let was = count(&app, "yard.box").await;
    let no = eve.post("/api/system/reset", json!({})).await;
    no.refused(409, "reset_under_way");
    assert_eq!(count(&app, "yard.box").await, was);
    drop(other);
}

/// A deployment for trying that was given the address of the real database: nothing in it is another afterwards, whichever way it is
/// asked for.
#[tokio::test]
async fn the_database_of_the_real_system_is_not_emptied_by_one_for_trying() {
    let app = TestApp::start(yard(), &[]).await;
    let bob = app.person("bob").await;
    let sql = "INSERT INTO yard.gate (id, name, version) VALUES ($1, 'front', 1) RETURNING 1";
    app.sql::<i32>(sql, &[&FRONT]).await;
    let sent = bob.upload("a.pdf", b"%PDF-1.4 hello".to_vec()).await;
    let new = json!({"note": "real", "file": sent.ok()["id"]});
    bob.post("/api/boxes", new).await.ok();
    let id = bob.account().await;
    app.grant(&id, "administrator", None).await;
    let was = all_there(&app).await;

    let wrong = beside(&app, yard(), "develop").await;
    let of_main = "this database is of the real system (main)";
    let no = wrong.reset().await.unwrap_err();
    assert!(format!("{no:#}").contains(of_main), "{no:#}");
    let no = wrong.seed("yard").await.unwrap_err();
    assert!(format!("{no:#}").contains(of_main), "{no:#}");
    let (owner, runs) = (address(&app, "_OWNER"), address(&app, ""));
    let system = roka::core::System::Develop;
    let no = yard().tables().migrate(&owner, &runs, system).await;
    assert!(format!("{:#}", no.unwrap_err()).contains(of_main));
    assert_eq!(all_there(&app).await, was);
    let boxes = "SELECT string_agg(note, ',') FROM yard.box";
    assert_eq!(app.sql::<String>(boxes, &[]).await, ["real"]);
    let no = "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = 'roka_system'";
    assert_eq!(app.sql::<i64>(no, &[]).await, [0]);
}

/// A program on the same database that is set to be of this system, as it is before it looks at the tables.
async fn beside(app: &TestApp, it: App, system: &str) -> roka::Program {
    let mut all: std::collections::HashMap<_, _> = app.settings().iter().cloned().collect();
    all.insert("APP_SYSTEM".to_owned(), system.to_owned());
    let settings = roka::Settings::read(&|name| all.get(name).cloned(), it.own_settings());
    roka::Program::new(it, settings.unwrap()).await.unwrap()
}
fn address(app: &TestApp, of: &str) -> String {
    let name = format!("APP_DATABASE_URL{of}");
    let all = app.settings().iter();
    let mut found = all.filter(|(is, _)| *is == name).map(|(_, value)| value);
    found.next_back().unwrap().clone()
}

/// Each of the three holds alone: what the deployment is set to, what the database says of itself, and that what empties it came with a
/// database made for trying and looks again.
#[tokio::test]
async fn each_of_three_locks_holds_by_itself() {
    // Only the setting is right: the database is one for trying.
    let (app, ..) = filled().await;
    let was = all_there(&app).await;
    let real = beside(&app, yard(), "main").await;
    let no = real.reset().await.unwrap_err();
    assert!(
        format!("{no:#}").contains("this is the real system"),
        "{no:#}"
    );
    assert_eq!(all_there(&app).await, was);

    // Only what empties it is right: called by itself, it looks at what the database says.
    let said = "UPDATE roka_system.mark SET system = 'main' RETURNING 1";
    app.sql::<i32>(said, &[]).await;
    let owner = app.owner_connection().await;
    let empties = "SELECT roka_system.empty(ARRAY['yard.box'], '{}', ARRAY['box'], now())";
    let no = owner.batch_execute(empties).await.unwrap_err();
    let no = no.as_db_error().unwrap().message().to_owned();
    assert!(no.contains("of the real system"), "{no}");
    assert_eq!(all_there(&app).await, was);

    // Only that it is not there is right: a real one that somebody made say that it is for trying.
    let app = TestApp::start(yard(), &[]).await;
    let sql = "INSERT INTO yard.gate (id, name, version) VALUES ($1, 'front', 1) RETURNING 1";
    app.sql::<i32>(sql, &[&FRONT]).await;
    app.person("bob")
        .await
        .post("/api/boxes", json!({"note": "real"}))
        .await
        .ok();
    let was = all_there(&app).await;
    let said = "UPDATE roka_system.mark SET system = 'develop' RETURNING 1";
    app.sql::<i32>(said, &[]).await;
    let wrong = beside(&app, yard(), "develop").await;
    let no = wrong.reset().await.unwrap_err();
    assert!(format!("{no:#}").contains("was not made as one"), "{no:#}");
    let (owner, runs) = (address(&app, "_OWNER"), address(&app, ""));
    let system = roka::core::System::Develop;
    let no = yard().tables().migrate(&owner, &runs, system).await;
    assert!(format!("{:#}", no.unwrap_err()).contains("was not made as one"));
    assert_eq!(all_there(&app).await, was);
}

/// Who fills one that people have done something in is told so: it is emptied first.
#[tokio::test]
async fn it_is_not_filled_beside_what_is_there() {
    let app = TestApp::start(yard(), DEVELOP).await;
    let sql = "INSERT INTO yard.gate (id, name, version) VALUES ($1, 'front', 1) RETURNING 1";
    app.sql::<i32>(sql, &[&FRONT]).await;
    let bob = app.person("bob").await;
    bob.post("/api/boxes", json!({"note": "his"})).await.ok();
    let no = app.program.seed("yard").await.unwrap_err().to_string();
    assert!(no.contains("there are records already: box"), "{no}");
    app.program.reset().await.unwrap();
    app.program.seed("yard").await.unwrap().unwrap();
    assert_eq!(count(&app, "yard.box").await, 2);
}

/// Nobody is let into the rights of the system by the seat of one who is made up.
#[tokio::test]
async fn nobody_who_is_made_up_manages_the_system() {
    async fn above(put: Putting) -> Result<()> {
        put.person(Id::new(LIN), "lin", &[(&TRYER, None)]).await
    }
    async fn other(put: Putting) -> Result<()> {
        put.grant(Id::new(LIN), &KEEPER, None).await
    }
    let now = Timestamp::UNIX_EPOCH;
    let app = yard()
        .prepared("above", now, above)
        .prepared("other", now, other);
    let app = TestApp::start(app, DEVELOP).await;
    for (seed, why) in [
        ("above", "could change who may do what"),
        ("other", "was not put in by this seed"),
    ] {
        let no = app.program.seed(seed).await.unwrap_err();
        assert!(format!("{no:#}").contains(why), "{no:#}");
    }
    assert_eq!(count(&app, "roka_accounts.account WHERE made_up").await, 0);
}

/// A table that stays and points to one that goes would point to nothing: that is said before anything is emptied.
#[tokio::test]
async fn what_stays_does_not_point_to_what_goes() {
    let app = TestApp::start(yard(), DEVELOP).await;
    let keeps = Module::new("more").keeps(&["yard.box"]);
    let both = beside(&app, yard().module(keeps), "develop").await;
    both.check_tables().await.unwrap();
    let only = App::new("yard", "0.1.0")
        .migrations(migrations!("develop"))
        .module(Module::new("yard").keeps(&["yard.box", "yard.shed"]));
    let only = beside(&app, only, "develop").await;
    let no = only.check_tables().await.unwrap_err().to_string();
    assert!(
        no.contains("yard.box stays when the system is reset"),
        "{no}"
    );
    assert!(no.contains("yard.shed is to stay"), "{no}");
}

/// What was pressed long ago goes with the rest, and nothing is found of it afterwards.
#[tokio::test]
async fn what_is_old_goes_too() {
    let shop = Shop::open_as(shop::app(), DEVELOP).await;
    let app = &shop.app;
    let bob = app.sign_up("bob@example.com").await;
    let old = shop.ordered(&bob, true).await;
    app.later(DAY * 200);
    presses(&shop).await;
    let blocks = "roka_cold.block WHERE kind = 'order'";
    assert_eq!(count(app, blocks).await, 1);
    let bob = crate::warm::bob(app).await;
    bob.get(&format!("/api/orders/{old}")).await.ok();

    let admin = app.admin().await;
    let seen = admin.get("/api/system/reset").await.ok();
    let orders = json!({"kind": "order", "count": 1});
    let goes = seen["goes"].as_array().unwrap();
    assert!(goes.contains(&orders), "{goes:?}");
    let gone = app.program.reset().await.unwrap().gone;
    let all: i64 = goes.iter().map(|one| one["count"].as_i64().unwrap()).sum();
    assert_eq!(gone, all);
    for left in [blocks, "shop.orders", "shop.order_lines", "roka_cold.point"] {
        assert_eq!(count(app, left).await, 0, "{left}");
    }
    let no = bob.get(&format!("/api/orders/{old}")).await;
    no.refused(404, "not_found");
    app.program.run_round("roka.warm").await.unwrap();
    app.program.run_round("roka.cold").await.unwrap();
}

/// Where its database is made anew, all that stays is brought along, but for what the new one says of itself; the real one gives nothing.
#[tokio::test]
async fn what_a_database_made_anew_is_given_of_the_one_before() {
    let (app, ..) = filled().await;
    let brings = app.program.brings_along().await.unwrap();
    for one in [
        "yard.gate",
        "roka_accounts.account",
        "roka_permissions.grant",
        "roka.audit",
        "roka_files.look",
    ] {
        assert!(brings.contains(&one), "{one}: {brings:?}");
    }
    for one in [
        "yard.box",
        "roka_migrations.ran",
        "roka_system.mark",
        "roka.round",
        "roka_files.scanner",
        "roka_files.virus_told",
    ] {
        assert!(!brings.contains(&one), "{one}: {brings:?}");
    }
    let aside = "CREATE TABLE roka_warm.\"yard.gate\" AS SELECT * FROM yard.gate";
    app.owner_connection()
        .await
        .batch_execute(aside)
        .await
        .unwrap();
    let no = format!("{:#}", app.program.brings_along().await.unwrap_err());
    assert!(
        no.contains("something of yard.gate, which stays, was put aside"),
        "{no}"
    );
    let real = TestApp::start(yard(), &[]).await;
    let no = format!("{:#}", real.program.brings_along().await.unwrap_err());
    assert!(no.contains("this is the real system"), "{no}");
}

/// How the table that is only added to refuses, as the database has it now.
async fn refuses(app: &TestApp) -> Vec<String> {
    let sql = "SELECT tgname || ' ' || tgenabled::text FROM pg_trigger WHERE tgrelid = 'yard.box'::regclass AND NOT tgisinternal ORDER BY 1";
    app.sql(sql, &[]).await
}
macro_rules! told {
    ($db:expr, $sql:expr) => {{
        let no = $db.batch_execute($sql).await.unwrap_err();
        no.as_db_error().unwrap().message().to_owned()
    }};
}

/// A table that refuses to be emptied lets go only within what empties a database for trying. The real one has no such thing, however often its
/// tables are brought up to date, and none of the ways of the program, by either of its logins, empties one there or has it let go.
#[tokio::test]
async fn a_table_that_is_only_added_to_is_not_emptied_in_the_real_system() {
    let app = TestApp::start(yard(), &[]).await;
    let sql = "INSERT INTO yard.gate (id, name, version) VALUES ($1, 'front', 1) RETURNING 1";
    app.sql::<i32>(sql, &[&FRONT]).await;
    let bob = app.person("bob").await;
    bob.post("/api/boxes", json!({"note": "real"})).await.ok();
    let (was, refused) = (all_there(&app).await, refuses(&app).await);
    let (owner, runs) = (address(&app, "_OWNER"), address(&app, ""));
    let system = roka::core::System::Main;
    yard()
        .tables()
        .migrate(&owner, &runs, system)
        .await
        .unwrap();
    let empties = "SELECT roka_system.empty(ARRAY['yard.box'], '{}', ARRAY['box'], now())";
    let lets_go = "ALTER TABLE yard.box DISABLE TRIGGER box_is_only_added_to";

    let runs = roka_database::single(&runs).await.unwrap();
    assert!(told!(runs, empties).contains("does not exist"));
    assert!(told!(runs, lets_go).contains("must be owner"));
    let no = told!(runs, "TRUNCATE yard.box");
    assert!(no.contains("permission denied"), "{no}");
    assert!(told!(runs, "DELETE FROM yard.box").contains("only added to"));
    let as_replica = "SET session_replication_role = replica";
    assert!(told!(runs, as_replica).contains("permission denied"));

    let owner = roka_database::single(&owner).await.unwrap();
    assert!(told!(owner, empties).contains("does not exist"));
    assert!(told!(owner, "TRUNCATE yard.box").contains("only added to"));
    assert!(told!(owner, as_replica).contains("permission denied"));
    assert_eq!(refuses(&app).await, refused);
    assert_eq!(all_there(&app).await, was);
}

/// Whatever breaks off between letting go and refusing again leaves all as it was: it is one transaction.
#[tokio::test]
async fn what_breaks_off_as_it_is_emptied_leaves_the_table_refusing() {
    let (app, ..) = filled().await;
    let (was, refused) = (all_there(&app).await, refuses(&app).await);
    let holds =
        "CREATE TABLE yard.held (id uuid PRIMARY KEY, box_id uuid NOT NULL REFERENCES yard.box)";
    let owner = app.owner_connection().await;
    owner.batch_execute(holds).await.unwrap();
    let runs = roka_database::single(&address(&app, "")).await.unwrap();
    // It has let go by then, and what points to the table from without stops the emptying.
    let no = "SELECT roka_system.empty(ARRAY['yard.box'], '{}', ARRAY['box'], now())";
    let no = told!(runs, no);
    assert!(no.contains("referenced in a foreign key"), "{no}");
    assert_eq!(refuses(&app).await, refused);
    assert_eq!(all_there(&app).await, was);
    assert!(told!(owner, "TRUNCATE yard.box CASCADE").contains("only added to"));

    owner.batch_execute("DROP TABLE yard.held").await.unwrap();
    app.program.reset().await.unwrap();
    assert_eq!(refuses(&app).await, refused);
    assert!(told!(owner, "TRUNCATE yard.box").contains("only added to"));
}
