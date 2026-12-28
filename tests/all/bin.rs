//! What was deleted lies in the bin, and comes back whole (`GET /api/bin`), with the crates of `beside.rs` and the shop.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::core::Reshapes;
use roka_database::{File, Set, migrate_watched};
use roka_testing::{Client, TestApp, Value, json};
use uuid::Uuid;

use crate::beside::crates;

const EVERYTHING: &str = "SELECT x FROM (
    SELECT to_jsonb(t)::text AS x FROM through.chest t UNION ALL SELECT to_jsonb(t)::text FROM through.aside t UNION ALL SELECT to_jsonb(t)::text FROM through.mark t
    UNION ALL SELECT to_jsonb(t)::text FROM through.reading t UNION ALL SELECT to_jsonb(t)::text FROM roka.share t
    UNION ALL SELECT kind || record_id FROM roka_files.file WHERE record_id IS NOT NULL) all_of ORDER BY x COLLATE \"C\"";

/// A crate of Ann's with a remark by Bob, who handles them all: a file and a mark with it, and how far it was read.
struct Yard {
    app: TestApp,
    ann: Client,
    bob: Client,
    id: Uuid,
    remark: String,
    file: String,
}

impl Yard {
    async fn new() -> Self {
        let app = TestApp::start(crates(), &[]).await;
        let (ann, bob) = (app.person("ann").await, app.person("bob").await);
        app.grant(&bob.account().await, "handler", None).await;
        let owner: Uuid = ann.account().await.parse().unwrap();
        let id = Uuid::from_u128(1);
        let db = app.owner_connection().await;
        db.batch_execute("CREATE UNIQUE INDEX chest_name ON through.chest (name)")
            .await
            .unwrap();
        for sql in [
            "INSERT INTO through.chest VALUES ($1, $2, 'tea')",
            "INSERT INTO through.reading VALUES ('crate', $1, $2)",
        ] {
            db.execute(sql, &[&id, &owner]).await.unwrap();
        }
        let file = bob
            .upload("a.png", crate::picture::PIXEL.to_vec())
            .await
            .ok();
        let file = file["id"].as_str().unwrap().to_owned();
        let said = json!({"text": "wet", "file": file});
        let under = format!("/api/crates/{id}/remarks");
        let said = bob.post(&under, said).await.ok();
        let remark = said["id"].as_str().unwrap().to_owned();
        Self {
            app,
            ann,
            bob,
            id,
            remark,
            file,
        }
    }
    fn which(&self) -> Value {
        json!({"kind": "crate", "record_id": self.id})
    }
    async fn deletes(&self) {
        let at = format!("/api/crates/{}", self.id);
        let gone = self.ann.delete(&at).await;
        assert_eq!(gone.headers["in-bin"], format!("crate/{}", self.id));
        gone.ok();
    }
    async fn migrates(&self, name: &'static str, sql: &'static str) {
        let mut owner = self.app.settings().iter();
        let owner = owner.find(|(name, _)| name == "APP_DATABASE_URL_OWNER");
        let files = Box::leak(Box::new([File {
            name: "00001_it.sql",
            sql,
        }]));
        let set = Set { name, files };
        migrate_watched(&owner.unwrap().1, &[set], &[], &Reshapes)
            .await
            .unwrap();
    }
}

async fn in_bin(who: &Client) -> Vec<Value> {
    let told = who.get("/api/bin").await.ok();
    told["data"].as_array().unwrap().clone()
}

#[tokio::test]
async fn what_is_deleted_comes_back_as_it_was() {
    let yard = Yard::new().await;
    let (app, ann, bob) = (&yard.app, &yard.ann, &yard.bob);
    let cid = app.person("cid").await;
    let share = json!({"account_id": cid.account().await, "kind": "crate", "record_id": yard.id, "permissions": ["crates.handle"]});
    ann.post("/api/shares", share).await.ok();
    let was = app.sql::<String>(EVERYTHING, &[]).await;
    assert_eq!(was.len(), 6);

    yard.deletes().await;
    let left = app.sql::<String>(EVERYTHING, &[]).await;
    assert_eq!(left, [format!("crate_remark{}", yard.remark)]);
    let file = format!("/api/files/{}", yard.file);
    bob.get(&file).await.refused(404, "not_found");
    app.later(jiff::SignedDuration::from_hours(3));
    app.rounds().await;

    let hers = in_bin(ann).await;
    assert_eq!(hers.len(), 1);
    assert_eq!(hers[0]["label"], "tea");
    assert_eq!(hers[0]["by"], json!(ann.account().await));
    assert_eq!(hers[0]["may_take_back"], true);
    assert_eq!(in_bin(bob).await, Vec::<Value>::new());
    let dan = app.person("dan").await;
    assert_eq!(in_bin(&dan).await, Vec::<Value>::new());

    let back = "/api/bin/take-back";
    dan.post(back, yard.which()).await.refused(404, "not_found");
    assert_eq!(bob.post(back, yard.which()).await.status, 403);
    ann.post(back, yard.which()).await.ok();
    assert_eq!(app.sql::<String>(EVERYTHING, &[]).await, was);
    assert_eq!(in_bin(ann).await, Vec::<Value>::new());
    assert_eq!(bob.bytes(&file).await.0, 200);
    let told = app
        .sql::<String>("SELECT concat_ws(' ', kind, op) FROM roka.audit WHERE action = 'bin.take_back' AND outcome = 'done' ORDER BY 1", &[])
        .await;
    assert_eq!(told, ["crate insert", "crate_remark insert", "mark insert"]);
    ann.post(back, yard.which()).await.refused(404, "not_found");
}

#[tokio::test]
async fn whose_name_is_taken_does_not_come_back_and_what_is_cleared_is_gone() {
    let yard = Yard::new().await;
    let (app, ann) = (&yard.app, &yard.ann);
    yard.deletes().await;
    let db = app.owner_connection().await;
    let other = Uuid::from_u128(9);
    let sql = "INSERT INTO through.chest SELECT $1, owner_id, 'tea' FROM (SELECT gen_random_uuid() AS owner_id) o";
    db.execute(sql, &[&other]).await.unwrap();
    let no = ann.post("/api/bin/take-back", yard.which()).await;
    no.refused(409, "bin_taken");
    assert_eq!(no.body["values"], json!({"field": "name", "value": "tea"}));
    assert_eq!(in_bin(ann).await.len(), 1);

    let admin = app.admin().await;
    let kim = app.person("kim").await;
    assert_eq!(in_bin(&kim).await, Vec::<Value>::new());
    app.grant(&kim.account().await, "bin_keeper", None).await;
    let all = in_bin(&kim).await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["record_id"], json!(yard.id));
    assert_eq!(all[0]["may_take_back"], false);
    assert_eq!(all[0].get("label"), None);
    ann.post("/api/bin/clear", yard.which())
        .await
        .refused(403, "not_allowed");
    kim.post("/api/bin/clear", yard.which()).await.ok();
    assert_eq!(in_bin(ann).await.len(), 0);
    let held = "SELECT record_id::text FROM roka_files.file WHERE record_id IS NOT NULL";
    assert_eq!(app.sql::<String>(held, &[]).await, Vec::<String>::new());
    let said = admin.post("/api/bin/clear-all", json!({})).await.ok();
    assert_eq!(said["count"], 0);
}

#[tokio::test]
async fn whoever_is_gone_is_gone_from_the_bin_too() {
    let yard = Yard::new().await;
    yard.deletes().await;
    let known = yard.bob.post("/api/me/known", json!({})).await.ok();
    assert!(known.to_string().contains("\"wet\""), "{known}");
    yard.bob.post("/api/me/close", json!({})).await.ok();
    yard.ann.post("/api/bin/take-back", yard.which()).await.ok();
    let text = "SELECT text FROM through.aside";
    assert_eq!(yard.app.sql::<String>(text, &[]).await, [""]);
}

#[tokio::test]
async fn it_becomes_what_its_table_is_or_is_said_to_be_altered() {
    let yard = Yard::new().await;
    let back = "/api/bin/take-back";
    yard.deletes().await;
    yard.migrates(
        "more",
        "ALTER TABLE through.aside ADD COLUMN loud boolean NOT NULL DEFAULT false; ALTER TABLE through.mark ADD COLUMN remark text",
    )
    .await;
    yard.ann.post(back, yard.which()).await.ok();
    let loud = "SELECT loud::text FROM through.aside";
    assert_eq!(yard.app.sql::<String>(loud, &[]).await, ["false"]);

    yard.deletes().await;
    yard.migrates(
        "other",
        "ALTER TABLE through.mark DROP COLUMN remark, ADD COLUMN remark integer NOT NULL DEFAULT 1; ALTER TABLE through.reading ALTER kind TYPE varchar(9)",
    )
    .await;
    let no = yard.ann.post(back, yard.which()).await;
    no.refused(409, "bin_altered");
    let hers = in_bin(&yard.ann).await;
    assert_eq!(
        (&hers[0]["altered"], &hers[0]["label"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(in_bin(&yard.bob).await.len(), 0);
}
