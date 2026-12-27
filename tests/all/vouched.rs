//! When an account gets more, whoever has a key of it, is told by a webhook what it sees, or sends messages that are done as it, would have
//! it too: each is weighed by what he who stands for it holds (`passes_of_others`, `vouches_for`).
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use jiff::Timestamp;
use roka_testing::{Answer, Client, PASSWORD, SignedDuration, TestApp, Value, json};

use crate::{
    paused::{begins, grant_of, role},
    stand_in::{NORTH, SOUTH, app, day, stands_in},
};

/// A system with a desk that makes keys and webhooks and holds nothing else, and a program that holds nothing.
struct Setting {
    app: TestApp,
    boss: Client,
    desk: Client,
    desk_id: String,
    robot: String,
}

const DESK: [&str; 2] = ["accounts.manage", "hooks.manage"];

impl Setting {
    async fn new() -> Self {
        let app = TestApp::start(app(), &[]).await;
        let boss = app.admin().await.copied();
        let desk = app.person("desk").await;
        let desk_id = desk.account().await;
        role(&boss, "desk", &DESK).await;
        role(&boss, "approver", &["claims.approve"]).await;
        role(&boss, "looker", &["claims.look"]).await;
        app.grant(&desk_id, "desk", None).await;
        let robot = json!({"kind": "program", "username": "robot"});
        let robot = boss.post("/api/accounts", robot).await.ok()["account"]["id"].clone();
        let robot = robot.as_str().unwrap().to_owned();
        Self {
            app,
            boss,
            desk,
            desk_id,
            robot,
        }
    }
    async fn key(&self, by: &Client, name: &str, only: Option<&[&str]>) -> Value {
        let at = format!("/api/accounts/{}/keys", self.robot);
        let key = json!({"name": name, "until": day(&self.app, 300), "permissions": only});
        by.post(&at, key).await.ok()
    }
    async fn hook(&self, by: &Client, account: &str) -> String {
        let it =
            json!({"url": "https://example.com/in", "kinds": ["claim"], "account_id": account});
        let made = by.post("/api/hooks", it).await.ok();
        made["hook"]["id"].as_str().unwrap().to_owned()
    }
    async fn give(&self, account: &str, role: &str, vouches_for: &[&str]) -> Answer {
        self.give_till(account, role, None, vouches_for).await
    }
    async fn give_till(
        &self,
        account: &str,
        role: &str,
        until: Option<Timestamp>,
        vouches_for: &[&str],
    ) -> Answer {
        let it = json!({"account_id": account, "role": role, "scope": "everything", "until": until, "vouches_for": vouches_for});
        self.boss.post("/api/grants", it).await
    }
    async fn put_in(&self, role: &str, permissions: &[&str], vouches_for: &[&str]) -> Answer {
        let it = json!({"title": role, "permissions": permissions, "disabled": false, "vouches_for": vouches_for});
        self.boss.put(&format!("/api/roles/{role}"), it).await
    }
}

fn id_of(key: &Value) -> &str {
    key["key"]["id"].as_str().unwrap()
}

/// Which it says are in whose hands.
fn named(no: &Answer) -> Vec<(&str, &str)> {
    no.refused(409, "passes_of_others");
    let about = no.body["about"].as_array().unwrap().iter();
    about
        .map(|one| (one["kind"].as_str().unwrap(), one["id"].as_str().unwrap()))
        .collect()
}

/// Whoever made a key while the program held nothing has not by it what the program is given: it is made anew, or he who gives knows of it.
#[tokio::test]
async fn a_key_from_before_is_weighed_as_the_program_gets_more() {
    let it = Setting::new().await;
    let key = it.key(&it.desk, "early", None).await;
    let secret = key["secret"].as_str().unwrap();
    let no = it.give(&it.robot, "approver", &[]).await;
    assert_eq!(named(&no), [("key", id_of(&key))]);
    let one = &no.body["about"][0];
    assert_eq!(
        (&one["name"], &one["by"]),
        (&json!("early"), &json!(it.desk_id))
    );
    assert_eq!(one["account_id"], json!(it.robot));
    // Nothing of it was done: and one that is named without being there changes nothing.
    let held = it
        .boss
        .get(&format!("/api/grants?account={}", it.robot))
        .await
        .ok();
    assert_eq!(held["data"], json!([]));
    let other = it.key(&it.desk, "another", None).await;
    let no = it.give(&it.robot, "approver", &[id_of(&key)]).await;
    assert_eq!(named(&no).len(), 2, "{}", no.body);

    // Taken away, it is not in the way; the other stays, and he who said so stands for it.
    let gone = format!("/api/keys/{}", id_of(&key));
    it.boss.delete(&gone).await.ok();
    it.give(&it.robot, "approver", &[id_of(&other)]).await.ok();
    let keys = it
        .boss
        .get(&format!("/api/accounts/{}/keys", it.robot))
        .await
        .ok();
    let me = it.boss.account().await;
    assert_eq!(keys.as_array().unwrap().len(), 1);
    assert_eq!(
        (&keys[0]["created_by"], &keys[0]["vouched_by"]),
        (&json!(it.desk_id), &json!(me))
    );
    let sql = "SELECT count(*) FROM roka.audit WHERE action = 'permissions.post_grants' AND detail->'vouched'->0->>'id' = $1";
    assert_eq!(it.app.sql::<i64>(sql, &[&id_of(&other)]).await, [1]);
    // It goes on as before, with the more, whatever becomes of who made it and of who stands for it.
    it.boss
        .post(&format!("/api/accounts/{}/disable", it.desk_id), json!({}))
        .await
        .ok();
    let robot = it.app.anyone().with_key(other["secret"].as_str().unwrap());
    let may = robot.get("/api/me/permissions").await.ok();
    assert_eq!(may["permissions"][0]["name"], "claims.approve");
    assert_eq!(
        it.app
            .anyone()
            .with_key(secret)
            .get("/api/me/permissions")
            .await
            .status,
        401
    );
    // The administrator stands for it now: what else he gives he holds himself.
    it.give(&it.robot, "looker", &[]).await.ok();
}

/// By which each is weighed: what is new, as far and as long as it goes; what the key lets through; and who stands for it as he is now.
#[tokio::test]
async fn only_what_is_new_and_comes_through_is_weighed() {
    let it = Setting::new().await;
    let give = async |role: &str| it.give(&it.robot, role, &[]).await;
    let desk = async |until: Option<Timestamp>| {
        it.give_till(&it.desk_id, "approver", until, &[]).await.ok()
    };
    // He holds it himself, but only till a day.
    desk(Some(day(&it.app, 5))).await;
    let key = it.key(&it.desk, "whole", None).await;
    it.give_till(&it.robot, "approver", Some(day(&it.app, 5)), &[])
        .await
        .ok();
    let longer = it
        .give_till(&it.robot, "approver", Some(day(&it.app, 6)), &[])
        .await;
    assert_eq!(named(&longer), [("key", id_of(&key))]);
    // Given anew for less long there is nothing new in it, though he who made the key has it no more.
    let his = grant_of(&it.app, &it.desk_id, "approver").await;
    it.boss.delete(&format!("/api/grants/{his}")).await.ok();
    it.give_till(&it.robot, "approver", Some(day(&it.app, 4)), &[])
        .await
        .ok();
    desk(None).await;
    give("approver").await.ok();
    // In one place only, where the program gets it everywhere.
    let his = grant_of(&it.app, &it.desk_id, "approver").await;
    it.boss.delete(&format!("/api/grants/{his}")).await.ok();
    let robots = grant_of(&it.app, &it.robot, "approver").await;
    it.boss.delete(&format!("/api/grants/{robots}")).await.ok();
    it.app
        .grant(&it.desk_id, "approver", Some(("office", NORTH)))
        .await;
    named(&give("approver").await);
    let there = |office: &str| json!({"account_id": it.robot, "role": "approver", "scope": "place", "place_kind": "office", "place_id": office});
    named(&it.boss.post("/api/grants", there(SOUTH)).await);
    it.boss.post("/api/grants", there(NORTH)).await.ok();
    it.boss
        .delete(&format!("/api/keys/{}", id_of(&key)))
        .await
        .ok();
    // One that lets nothing of it through is not asked about; one that is over neither.
    it.key(&it.desk, "narrow", Some(&["claims.look"])).await;
    give("approver").await.ok();
    named(&give("looker").await);
    it.app.later(SignedDuration::from_hours(301 * 24));
    let boss = it
        .app
        .anyone()
        .signed_in("admin@example.test", PASSWORD)
        .await;
    let late = json!({"account_id": it.robot, "role": "looker", "scope": "everything"});
    boss.post("/api/grants", late).await.ok();
}

/// What is put into a role, whoever of those who have it is a program: at its own scope, in a role out of use as well.
#[tokio::test]
async fn what_is_put_into_a_role_is_weighed_for_all_who_have_it() {
    let it = Setting::new().await;
    let key = it.key(&it.desk, "early", None).await;
    let hook = it.hook(&it.desk, &it.robot).await;
    // Lets through one thing alone, which the program has not yet.
    let narrow = it.key(&it.desk, "narrow", Some(&["claims.look"])).await;
    role(&it.boss, "helper", &[]).await;
    it.give(&it.robot, "helper", &[]).await.ok();
    it.put_in("helper", &DESK[..1], &[]).await.ok();
    let both = ["accounts.manage", "claims.approve"];
    let no = it.put_in("helper", &both, &[]).await;
    assert_eq!(named(&no), [("key", id_of(&key)), ("hook", hook.as_str())]);
    // A role nobody of them has is nobody's matter; nor is what they have by another role already.
    it.put_in("looker", &["claims.look", "claims.approve"], &[])
        .await
        .ok();
    let all = [id_of(&key), hook.as_str()];
    it.give(&it.robot, "approver", &all).await.ok();
    it.put_in("helper", &both, &[]).await.ok();
    // Out of use it may come back: what is put in then is weighed then.
    let out = json!({"title": "helper", "permissions": both, "disabled": true});
    it.boss.put("/api/roles/helper", out).await.ok();
    let more = json!({"title": "helper", "permissions": ["claims.look"], "disabled": true});
    let no = it.boss.put("/api/roles/helper", more).await;
    assert_eq!(named(&no), [("key", id_of(&narrow))]);
}

/// A webhook, of whomever's account it sees with: what its maker does not hold is not told him.
#[tokio::test]
async fn a_webhook_is_weighed_as_a_key_is() {
    let it = Setting::new().await;
    let ann = it.app.person("ann").await.account().await;
    let hook = it.hook(&it.desk, &ann).await;
    let no = it.give(&ann, "looker", &[]).await;
    assert_eq!(named(&no), [("hook", hook.as_str())]);
    assert_eq!(no.body["about"][0]["name"], "https://example.com/in");
    // Stopped, it tells nothing: who starts it again is weighed then.
    let change = |active: bool| json!({"url": "https://example.com/in", "kinds": ["claim"], "account_id": ann, "active": active});
    let at = format!("/api/hooks/{hook}");
    it.desk.put(&at, change(false)).await.ok();
    it.give(&ann, "looker", &[]).await.ok();
    let no = it.desk.put(&at, change(true)).await;
    assert_eq!(no.body["reason"], "holds_more");
    // Who changed it stands for it.
    let on = it.boss.put(&at, change(true)).await.ok();
    assert_eq!(on["vouched_by"], json!(it.boss.account().await));
    it.give(&ann, "approver", &[]).await.ok();
}

/// Another system whose messages are done as a program: he who gave the secret has it, and could send in its name.
#[tokio::test]
async fn a_source_is_weighed_as_a_key_is() {
    let app = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let boss = app.admin().await;
    let desk = app.person("desk").await;
    let desk_id = desk.account().await;
    role(boss, "desk", &DESK).await;
    app.grant(&desk_id, "desk", None).await;
    let robot = json!({"kind": "program", "username": "robot"});
    let robot = boss.post("/api/accounts", robot).await.ok()["account"]["id"].clone();
    let source = json!({"account_id": robot, "secret": "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"});
    let at = "/api/inbound/sources/payments";
    desk.put(at, source.clone()).await.ok();
    let give = json!({"account_id": robot, "role": "store_manager", "scope": "everything"});
    let no = boss.post("/api/grants", give.clone()).await;
    let it = &named(&no)[0];
    assert_eq!(
        (it.0, &no.body["about"][0]["name"]),
        ("source", &json!("payments"))
    );
    assert_eq!(no.body["about"][0]["by"], json!(desk_id));
    let mut stays = give.clone();
    stays["vouches_for"] = json!([it.1]);
    boss.post("/api/grants", stays).await.ok();
    let seen = boss.get("/api/inbound/sources").await.ok();
    let of = |all: &Value| {
        all.as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "payments")
            .unwrap()
            .clone()
    };
    let me = json!(boss.account().await);
    assert_eq!(
        (&of(&seen)["set_by"], &of(&seen)["vouched_by"]),
        (&json!(desk_id), &me)
    );
    // Set again, it is in the hands of who set it.
    boss.put(at, source).await.ok();
    let seen = boss.get("/api/inbound/sources").await.ok();
    assert_eq!(
        (&of(&seen)["set_by"], &of(&seen)["vouched_by"]),
        (&me, &Value::Null)
    );
}

/// What somebody sees by standing in for another is told to no webhook that sees as him.
#[tokio::test]
async fn a_webhook_tells_nothing_of_what_he_sees_for_another() {
    let it = Setting::new().await;
    let (ann, ben) = (it.app.person("ann").await, it.app.person("ben").await);
    it.app.grant(&ann.account().await, "chief", None).await;
    let hook = it.hook(&it.desk, &ben.account().await).await;
    stands_in(&ann, &ben, &["chief"], json!({"until": day(&it.app, 1)})).await;
    let new = json!({"owner_id": ann.account().await, "office_id": NORTH});
    let one = ann.post("/api/claims", new).await.ok()["id"].clone();
    let one = one.as_str().unwrap();
    ben.get(&format!("/api/claims/{one}")).await.ok();
    // Until what was filed is read, which waits for other transactions of the server.
    let mut told = json!([]);
    for _ in 0..100 {
        if told != json!([]) {
            break;
        }
        it.app.round_until("hooks.tail", || true).await;
        let at = format!("/api/hooks/{hook}/deliveries");
        told = it.boss.get(&at).await.ok()["data"].take();
    }
    assert_eq!(told[0]["record_id"], json!(one));
    assert_eq!(told[0]["state"], "not_seen", "{told}");
}

/// A key of one's own, and what goes on that was his before, ask nobody.
#[tokio::test]
async fn a_key_of_his_own_and_a_pause_that_ends_ask_nobody() {
    let app = TestApp::start(app(), &[("APP_OWN_KEYS", "on")]).await;
    let boss = app.admin().await.copied();
    let ann = app.person("ann").await;
    let own = json!({"name": "script", "until": day(&app, 9)});
    ann.post("/api/me/keys", own).await.ok();
    let a = ann.account().await;
    role(&boss, "approver", &["claims.approve"]).await;
    let give = json!({"account_id": a, "role": "approver", "scope": "everything"});
    boss.post("/api/grants", give).await.ok();
    let pause = begins(&boss, json!({"account_id": a})).await;
    boss.delete(&format!("/api/pauses/{pause}")).await.ok();
}

/// A key made at the moment at which the program gets more: one of the two finds the other.
#[tokio::test]
async fn a_key_made_as_the_program_gets_more_is_weighed_by_one_of_the_two() {
    let it = Setting::new().await;
    role(&it.boss, "helper", &[]).await;
    it.give(&it.robot, "helper", &[]).await.ok();
    let at = format!("/api/accounts/{}/keys", it.robot);
    for round in 0..12 {
        let key = json!({"name": "at once", "until": day(&it.app, 30)});
        let made = it.desk.post(&at, key);
        let by_role = round % 2 == 0;
        let gets = async {
            if by_role {
                it.put_in("helper", &["claims.approve"], &[]).await
            } else {
                it.give(&it.robot, "approver", &[]).await
            }
        };
        let (made, got) = tokio::join!(made, gets);
        match (made.status, got.status) {
            (201, 409) => got.refused(409, "passes_of_others"),
            (403, 200 | 201) => made.refused(403, "not_allowed"),
            both => panic!("{round}: {both:?} {} {}", made.body, got.body),
        }
        // As it was.
        if made.status == 201 {
            it.boss
                .delete(&format!("/api/keys/{}", id_of(&made.body)))
                .await
                .ok();
        } else if by_role {
            it.put_in("helper", &[], &[]).await.ok();
        } else {
            let grant = grant_of(&it.app, &it.robot, "approver").await;
            it.boss.delete(&format!("/api/grants/{grant}")).await.ok();
        }
    }
}
