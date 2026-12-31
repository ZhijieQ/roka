#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka_testing::{Client, Live, PASSWORD, SignedDuration, TestApp, Value, json};

use crate::stand_in::{NORTH, SOUTH, app, claim};

const SOON: Duration = Duration::from_secs(8);
const QUIET: Duration = Duration::from_millis(500);

struct Listens {
    open: Live,
    after: String,
}

impl Listens {
    async fn from_now(who: &Client) -> Self {
        let mut open = who.live("/api/changes?kinds=claim").await;
        let first = open.next(SOON).await.unwrap();
        let after = first["after"].as_str().unwrap().to_owned();
        Self { open, after }
    }
    async fn on(who: &Client, after: &str) -> Self {
        let at = format!("/api/changes?kinds=claim&after={after}");
        let open = who.live(&at).await;
        let after = after.to_owned();
        Self { open, after }
    }
    async fn told(&mut self) -> Vec<String> {
        let something = async {
            loop {
                let said = self.open.next(SOON).await.unwrap();
                said["after"].as_str().unwrap().clone_into(&mut self.after);
                let ids = ids(&said);
                if !ids.is_empty() {
                    return ids;
                }
            }
        };
        tokio::time::timeout(SOON, something).await.unwrap()
    }
}

fn ids(said: &Value) -> Vec<String> {
    let all = said["data"].as_array().unwrap().iter();
    all.map(|one| one["id"].as_str().unwrap().to_owned())
        .collect()
}

async fn filed(app: &TestApp, owner: &Client, office: &str) -> String {
    let new = json!({"owner_id": owner.account().await, "office_id": office});
    let made = app.admin().await.post("/api/claims", new).await.ok();
    made["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn that_something_he_does_not_see_has_changed_is_not_said() {
    let app = TestApp::start(app(), &[]).await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    app.grant(&ben.account().await, "chief", Some(("office", SOUTH)))
        .await;
    let mut now = Listens::from_now(&ben).await;
    let mut on = Listens::on(&ben, &now.after).await;
    let first = on.open.next(SOON).await.unwrap();
    assert_eq!((&first["after"], ids(&first).len()), (&json!(now.after), 0));
    for _ in 0..2 {
        filed(&app, &cid, NORTH).await;
        let (one, two) = tokio::join!(now.open.next(QUIET), on.open.next(QUIET));
        assert_eq!(
            (one, two),
            (None, None),
            "he hears that there was something"
        );
    }
    let mut back = Listens::on(&ben, &now.after).await;
    assert_eq!(back.open.next(SOON).await.unwrap(), first);
    let his = filed(&app, &cid, SOUTH).await;
    for one in [&mut now, &mut on, &mut back] {
        assert_eq!(one.told().await, [his.as_str()]);
    }
}

#[tokio::test]
async fn that_a_record_is_his_no_more_is_said_and_nothing_of_it_from_then_on() {
    let app = TestApp::start(app(), &[]).await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let dan = app.person("dan").await;
    app.grant(&ben.account().await, "chief", Some(("office", NORTH)))
        .await;
    app.grant(&dan.account().await, "chief", Some(("office", SOUTH)))
        .await;
    let one = filed(&app, &cid, NORTH).await;
    let (mut his, mut hers) = (Listens::from_now(&ben).await, Listens::from_now(&dan).await);
    let from = his.after.clone();
    let boss = app.admin().await;
    let to = async |office: &str| {
        let at = format!("/api/claims/{one}/hand-on");
        boss.post(&at, json!({"office_id": office})).await.ok();
    };
    to(SOUTH).await;
    assert_eq!(his.told().await, [one.as_str()]);
    assert_eq!(hers.told().await, [one.as_str()]);
    ben.get(&format!("/api/claims/{one}"))
        .await
        .refused(404, "not_found");
    let mut his = Listens::on(&ben, &his.after).await;
    his.open.next(SOON).await.unwrap();
    crate::stand_in::approves(boss, &one).await.ok();
    assert_eq!(his.open.next(QUIET).await, None);
    let at = format!("/api/changes?kinds=claim&after={from}");
    assert_eq!(ids(&ben.get(&at).await.ok()), [one.as_str()]);
    let gone = "DELETE FROM through.claim WHERE id::text = $1 RETURNING 1";
    assert_eq!(app.sql::<i32>(gone, &[&one]).await, [1]);
    let line = "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, kind, record_id, op, agent, changes)
        SELECT gen_random_uuid(), now(), 'claims.gone', 'done', '{}', 'system', 'test', 'claim', id, 'delete', '', jsonb_build_object('office_id', jsonb_build_array($2::text, NULL), 'owner_id', jsonb_build_array($3::text, NULL))
        FROM (SELECT $1::text::uuid AS id) its RETURNING 1";
    let c = cid.account().await;
    assert_eq!(app.sql::<i32>(line, &[&one, &SOUTH, &c]).await, [1]);
    let told = ben.get(&at).await.ok();
    assert_eq!(
        (ids(&told).len(), &told["data"][0]["op"]),
        (1, &json!("update"))
    );
}

#[tokio::test]
async fn what_is_his_is_found_behind_all_that_is_not() {
    let app = TestApp::start(app(), &[]).await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let from = Listens::from_now(&ben).await.after;
    let one = filed(&app, &cid, NORTH).await;
    let more = "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, kind, record_id, op, agent)
        SELECT gen_random_uuid(), at, action, outcome, codes, way, cause, kind, record_id, op, agent FROM roka.audit, generate_series(1, 1500) WHERE record_id::text = $1 AND op IS NOT NULL RETURNING 1";
    assert_eq!(app.sql::<i32>(more, &[&one]).await.len(), 1500);
    let his = filed(&app, &ben, NORTH).await;
    let mut on = Listens::on(&ben, &from).await;
    assert_eq!(on.told().await, [his]);
}

#[tokio::test]
async fn what_was_shared_till_then_ends_then_though_others_work_all_the_time() {
    let app = TestApp::start(app(), &[]).await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let one = claim(&app, &cid, NORTH).await;
    let mut now = Listens::from_now(&ben).await;
    let until = app.now() + SignedDuration::from_secs(6);
    let share = json!({"account_id": ben.account().await, "kind": "claim", "record_id": one, "permissions": ["claims.look"], "until": until});
    app.admin().await.post("/api/shares", share).await.ok();
    let shared = now.open.next(SOON).await.unwrap()["sight"].clone();
    for _ in 0..3 {
        filed(&app, &cid, NORTH).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    app.later(SignedDuration::from_secs(6));
    let over = async {
        loop {
            if now.open.next(SOON).await.unwrap()["sight"] != shared {
                return;
            }
        }
    };
    tokio::time::timeout(SOON, over).await.unwrap();
}

#[tokio::test]
async fn it_is_told_whichever_program_he_is_connected_to() {
    let one = TestApp::start(app(), &[]).await;
    let two = one.again(app(), &[]).await;
    let cid = one.person("cid").await;
    one.person("ben").await;
    let ben = two.anyone().signed_in("ben", PASSWORD).await;
    let mut now = Listens::from_now(&ben).await;
    let first = filed(&one, &ben, NORTH).await;
    assert_eq!(now.told().await, [first]);
    let after = now.after.clone();
    drop(now);
    let long = one.context().write.get().await.unwrap();
    long.batch_execute("BEGIN; SELECT pg_current_xact_id()")
        .await
        .unwrap();
    filed(&one, &cid, NORTH).await;
    let (a, b) = (
        filed(&one, &ben, NORTH).await,
        filed(&one, &ben, SOUTH).await,
    );
    let mut on = Listens::on(&ben, &after).await;
    assert_eq!(ids(&on.open.next(SOON).await.unwrap()), [""; 0]);
    long.batch_execute("COMMIT").await.unwrap();
    assert_eq!(on.told().await, [a, b]);
}

async fn listening(who: &Client, how_many: usize) -> Vec<Listens> {
    let mut all = Vec::new();
    for _ in 0..how_many {
        all.push(Listens::from_now(who).await);
    }
    all
}

#[tokio::test]
async fn while_something_is_held_back_nobody_who_listens_asks_again_and_again() {
    let app = TestApp::start(app(), &[]).await;
    let ben = app.person("ben").await;
    let mut all = listening(&ben, 5).await;
    let long = app.context().write.get().await.unwrap();
    long.batch_execute("BEGIN; SELECT pg_current_xact_id()")
        .await
        .unwrap();
    let his = filed(&app, &ben, NORTH).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let before = app.trips();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(app.trips() - before, 0);
    long.batch_execute("COMMIT").await.unwrap();
    for one in &mut all {
        assert_eq!(one.told().await, [his.as_str()]);
    }
}

#[tokio::test]
async fn for_one_change_each_who_listens_asks_once() {
    let app = TestApp::start(app(), &[]).await;
    let ben = app.person("ben").await;
    let from = Listens::from_now(&ben).await.after;
    filed(&app, &ben, NORTH).await;
    let at = format!("/api/changes?kinds=claim&after={from}");
    ben.get(&at).await.ok();
    let before = app.trips();
    ben.get(&at).await.ok();
    let one = app.trips() - before;

    let mut all = listening(&ben, 4).await;
    let long = app.context().write.get().await.unwrap();
    long.batch_execute("BEGIN; SELECT pg_current_xact_id()")
        .await
        .unwrap();
    let his = filed(&app, &ben, NORTH).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let before = app.trips();
    long.batch_execute("COMMIT").await.unwrap();
    for listens in &mut all {
        assert_eq!(listens.told().await, [his.as_str()]);
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let asked = app.trips() - before;
    assert!(
        (1..=4 * one).contains(&asked),
        "{asked} trips where one answer takes {one}"
    );
}
