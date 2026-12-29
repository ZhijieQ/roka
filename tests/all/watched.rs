//! The system watches itself: whoever looks after it is told when something is wrong, once a day, and once when it is well again.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{Arc, Mutex};

use jiff::SignedDuration;
use roka::prelude::*;
use roka_testing::{Client, TestApp};

use crate::none_begins;

const WORDS: &str = r#"{
  "well": { "en": "The well", "zh": "水井" },
  "well.deep": { "en": "{feet} feet, by {how}", "zh": "{feet} 尺，{how}量的" },
  "well.low": { "en": "Little water is left: {feet} feet", "zh": "水不多了：{feet} 尺" },
  "well.low.means": { "en": "The garden dries up.", "zh": "园子会干。" },
  "well.low.first": { "en": "Dig deeper.", "zh": "挖深一点。" }
}"#;

#[derive(Clone, Copy, PartialEq)]
enum Is {
    Well,
    Low,
    Unseen,
}

struct Water(Mutex<Is>);

impl Water {
    fn is(&self, now: Is) {
        *self.0.lock().unwrap() = now;
    }
}

const KEEP_WELL: Permission = Permission::new("well.keep", "Keep the well");

fn garden(water: &Arc<Water>, told_to: Option<Permission>) -> App {
    let water = water.clone();
    let look = Lookout::new("well", &["well.low"], move |_| {
        let now = *water.0.lock().unwrap();
        async move {
            match now {
                Is::Well => Ok(Found::Well(Some(Said::new(
                    "well.deep",
                    json!({"feet": 9, "how": "rope"}),
                )))),
                Is::Low => Ok(Found::Wrong(vec![
                    Trouble::new("well.low")
                        .with(json!({"feet": 2}))
                        .why("the float touches the ground"),
                ])),
                Is::Unseen => Err(anyhow::anyhow!("the lid is shut").into()),
            }
        }
    });
    let look = match told_to {
        Some(to) => look.told_to(to),
        None => look,
    };
    App::new("garden", "0.1.0")
        .words(WORDS)
        .troubles_at("/how-it-is", [("well", "/the-well")])
        .module(Module::new("well").looks_out(look))
}

fn water() -> Arc<Water> {
    Arc::new(Water(Mutex::new(Is::Well)))
}

const MINUTE: SignedDuration = SignedDuration::from_mins(1);

/// Goes on for so many minutes, looked at each.
async fn minutes(app: &TestApp, n: usize) {
    for _ in 0..n {
        app.later(MINUTE);
        app.program.run_round("watch.look").await.unwrap();
        app.work().await;
    }
}

async fn told(app: &TestApp, of: &Client) -> Vec<Value> {
    app.work().await;
    let all = of.get("/api/me/notices").await.ok();
    let all = all["data"].as_array().unwrap().iter();
    let mut all: Vec<Value> = all
        .filter(|one| one["kind"] == "roka.watch")
        .cloned()
        .collect();
    all.reverse();
    all
}

fn text(notice: &Value) -> &str {
    notice["text"].as_str().unwrap()
}

#[tokio::test]
async fn what_goes_wrong_is_told_once_a_day_and_once_more_when_it_is_well() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &[]).await;
    let admin = app.admin().await;
    let ann = app.person("ann").await;
    app.mails();
    minutes(&app, 2).await;
    assert_eq!(told(&app, admin).await.len(), 0);
    water.is(Is::Low);
    minutes(&app, 5).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 1, "{all:?}");
    for part in [
        "Little water is left: 2 feet",
        "The garden dries up.",
        "Dig deeper.",
        "2027",
    ] {
        assert!(text(&all[0]).contains(part), "{part}: {all:?}");
    }
    assert!(!all[0].to_string().contains("float"), "{all:?}");
    assert_eq!(all[0]["link"], "/the-well");
    let mails = app.mails();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert!(mails[0].text.contains("Dig deeper."), "{mails:?}");

    app.later(SignedDuration::from_hours(23));
    minutes(&app, 5).await;
    assert_eq!(told(&app, admin).await.len(), 1);
    app.later(SignedDuration::from_hours(1));
    minutes(&app, 5).await;
    assert_eq!(told(&app, admin).await.len(), 2);

    water.is(Is::Well);
    minutes(&app, 5).await;
    assert_eq!(told(&app, admin).await.len(), 2);
    minutes(&app, 10).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(text(&all[2]).starts_with("Well again"), "{all:?}");
    minutes(&app, 20).await;
    assert_eq!(told(&app, admin).await.len(), 3);
    assert_eq!(told(&app, &ann).await.len(), 0);
}

#[tokio::test]
async fn what_comes_and_goes_within_minutes_is_told_once() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &[]).await;
    let admin = app.admin().await;
    for _ in 0..6 {
        water.is(Is::Low);
        minutes(&app, 2).await;
        water.is(Is::Well);
        minutes(&app, 3).await;
    }
    assert_eq!(told(&app, admin).await.len(), 1);
}

#[tokio::test]
async fn of_two_instances_one_tells() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &[]).await;
    let admin = app.admin().await;
    let other = app.again(garden(&water, None), &[]).await;
    water.is(Is::Low);
    let (one, two) = tokio::join!(
        app.program.run_round("watch.look"),
        other.program.run_round("watch.look")
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(told(&app, admin).await.len(), 1);
}

#[tokio::test]
async fn that_it_cannot_be_looked_at_is_told_and_what_was_wrong_is_not_taken_for_well() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &[]).await;
    let admin = app.admin().await;
    water.is(Is::Low);
    minutes(&app, 1).await;
    water.is(Is::Unseen);
    minutes(&app, 3).await;
    assert_eq!(told(&app, admin).await.len(), 1);
    minutes(&app, 20).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(text(&all[1]).contains("The well"), "{all:?}");
    assert!(!text(&all[1]).contains("lid"), "{all:?}");
    let seen = admin.get("/api/watch").await.ok();
    let well = thing(&seen, "well");
    assert_eq!(well["state"], "unseen", "{well}");
    assert_eq!(well["troubles"].as_array().unwrap().len(), 2, "{well}");
    water.is(Is::Low);
    minutes(&app, 12).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 3, "{all:?}");
}

fn thing<'a>(seen: &'a Value, name: &str) -> &'a Value {
    let all = seen["things"].as_array().unwrap();
    all.iter().find(|one| one["name"] == name).unwrap()
}

#[tokio::test]
async fn how_it_stands_has_its_numbers_by_name() {
    let app = TestApp::start(garden(&water(), None), &[]).await;
    let admin = app.admin().await;
    minutes(&app, 1).await;
    let seen = admin.get("/api/watch").await.ok();
    let well = thing(&seen, "well");
    assert_eq!(well["now"], "9 feet, by rope", "{well}");
    assert_eq!(well["figures"], json!({"feet": 9.0}), "{well}");
}

#[tokio::test]
async fn whoever_looks_after_it_sees_all_and_others_do_not() {
    let water = water();
    let app = TestApp::start(garden(&water, Some(KEEP_WELL)), &[]).await;
    let admin = app.admin().await;
    let ann = app.person("ann").await;
    ann.get("/api/watch").await.refused(403, "not_allowed");
    water.is(Is::Low);
    minutes(&app, 1).await;
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(seen["stands_still"], false);
    let well = thing(&seen, "well");
    assert_eq!(well["state"], "wrong");
    assert_eq!(well["called"], "The well");
    assert_eq!(well["link"], "/the-well");
    let trouble = &well["troubles"][0];
    assert_eq!(trouble["means"], "The garden dries up.");
    assert_eq!(trouble["why"], "the float touches the ground");
    assert!(trouble["told_at"].is_string(), "{trouble}");
    assert_eq!(seen["tells"][0]["account_id"], admin.account().await);
    assert_eq!(
        seen["tells"][0]["ways"],
        json!([{"name": "mail", "reaches": true}])
    );
    app.later(SignedDuration::from_mins(10));
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(seen["stands_still"], true);
}

#[tokio::test]
async fn the_sign_of_life_goes_out_each_minute_and_that_it_is_lost_is_told() {
    let outside = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        garden(&water(), None),
        &[("APP_OUTGOING_ALLOW", &outside.allow())],
    )
    .await;
    let admin = app.admin().await;
    minutes(&app, 2).await;
    assert_eq!(outside.take().len(), 0);
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(seen["sign"], json!({"is_set": false}));
    let to = format!("{}/ping/secret-part", outside.url);
    let set = admin.put("/api/settings/watch.sign_to", json!({"value": to}));
    set.await.ok();
    minutes(&app, 3).await;
    let got = outside.take();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].path, "/ping/secret-part");
    let seen = admin.get("/api/watch").await.ok();
    assert!(seen["sign"]["went_at"].is_string(), "{seen}");
    outside.answers(500);
    minutes(&app, 10).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(!all[0].to_string().contains("secret-part"), "{all:?}");
}

const DEVELOP: [(&str, &str); 4] = [
    ("APP_SYSTEM", "develop"),
    ("APP_SMTP_URL", "smtp://127.0.0.1:1"),
    ("APP_SMTP_FROM", "Shop <shop@shop.example>"),
    ("APP_TEST_ACCOUNTS", "mail@127.0.0.1"),
];

#[tokio::test]
async fn where_mail_is_simulated_it_is_told_in_the_system_and_once_more_when_it_is_real() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &DEVELOP).await;
    let admin = app.admin().await;
    app.mails();
    water.is(Is::Low);
    minutes(&app, 3).await;
    assert_eq!(told(&app, admin).await.len(), 1);
    let simulated = |app: &TestApp| {
        let all = app.mails();
        all.iter().map(|one| one.simulated).collect::<Vec<_>>()
    };
    assert_eq!(simulated(&app), [true]);
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(
        seen["tells"][0]["ways"],
        json!([{"name": "mail", "reaches": true, "simulated": true}])
    );
    let mail = thing(&seen, "roka.watch.mail");
    assert_eq!(mail["state"], "well", "{mail}");
    assert!(mail["now"].to_string().contains("simulated"), "{mail}");
    assert!(
        thing(&seen, "well")["troubles"][0]
            .get("simulated")
            .is_none()
    );

    let real = admin.put("/api/outside/mail", json!({"simulated": false}));
    real.await.ok();
    minutes(&app, 1).await;
    app.later(SignedDuration::from_mins(11));
    minutes(&app, 3).await;
    assert_eq!(told(&app, admin).await.len(), 2);
    assert_eq!(simulated(&app), [false]);
    let seen = admin.get("/api/watch").await.ok();
    assert!(seen["tells"][0]["ways"][0].get("simulated").is_none());
}

#[tokio::test]
async fn a_system_for_trying_gives_no_sign_of_life_for_the_real_one() {
    let outside = roka_testing::Receiver::start().await;
    let allow = outside.allow();
    let mut settings = DEVELOP.to_vec();
    settings.push(("APP_OUTGOING_ALLOW", &allow));
    let app = TestApp::start(garden(&water(), None), &settings).await;
    let admin = app.admin().await;
    let to = format!("{}/ping/secret-part", outside.url);
    let set = admin.put("/api/settings/watch.sign_to", json!({"value": to}));
    set.await.ok();
    minutes(&app, 2).await;
    assert_eq!(outside.take().len(), 0);
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(seen["sign"]["simulated"], true, "{seen}");
    let no = admin.put("/api/outside/sign_of_life", json!({"simulated": false}));
    no.await.refused(422, "not_switchable");
    let all = admin.get("/api/outside").await.ok();
    let mut all = all.as_array().unwrap().iter();
    let sign = all.find(|one| one["name"] == "sign_of_life").unwrap();
    assert_eq!(sign["why"], "only_in_main");
    assert_eq!(sign["hosts"], json!(["127.0.0.1"]));
    let sent = admin.get("/api/outside/sign_of_life/sent").await.ok();
    assert_eq!(sent["data"].as_array().unwrap().len(), 2);
    assert!(!sent.to_string().contains("secret-part"), "{sent}");

    let how = "/api/outside/sign_of_life/answers";
    admin.put(how, json!({"answers": "refuses"})).await.ok();
    minutes(&app, 8).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(text(&all[0]).contains("(this is simulated)"), "{all:?}");
}

#[tokio::test]
async fn that_a_simulated_sign_of_life_went_is_nothing_of_the_real_one() {
    let outside = roka_testing::Receiver::start().await;
    let allow = outside.allow();
    let simulated = ("APP_SIMULATED", "sign_of_life");
    let settings = [("APP_OUTGOING_ALLOW", allow.as_str()), simulated];
    let app = TestApp::start(garden(&water(), None), &settings).await;
    let admin = app.admin().await;
    let set = json!({"value": outside.url});
    let set = admin.put("/api/settings/watch.sign_to", set).await;
    set.ok();
    minutes(&app, 1).await;
    assert_eq!(outside.take().len(), 0);
    let now = app.again(garden(&water(), None), &[("APP_SIMULATED", "")]);
    let now = now.await;
    let admin = now.admin().await;
    minutes(&now, 1).await;
    assert_eq!(outside.take().len(), 0);
    let real = admin.put("/api/outside/sign_of_life", json!({"simulated": false}));
    real.await.ok();
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(seen["sign"], json!({"is_set": true}));
    minutes(&now, 1).await;
    assert_eq!(outside.take().len(), 1);
}

/// What is wrong is told to whoever has it open when it is, and when it is no more; a round that finds all as it was tells only the
/// page that says when it was looked at.
#[tokio::test]
async fn what_is_wrong_now_is_heard_of_when_it_becomes_another() {
    let water = water();
    let app = TestApp::start(garden(&water, None), &[]).await;
    let admin = app.admin().await;
    let ann = app.person("ann").await;
    let no = ann.get("/api/glances?names=watch.wrong").await.ok();
    assert_eq!(no["glances"]["watch.wrong"]["code"], "not_allowed");
    minutes(&app, 2).await;
    app.hears(&app).await;
    let (soon, never) = (
        std::time::Duration::from_secs(5),
        std::time::Duration::from_secs(3),
    );
    let mut open = admin.live("/api/glances?names=watch.wrong").await;
    let mut page = admin.live("/api/watch").await;
    let seen = |all: Value| all["glances"]["watch.wrong"]["value"].clone();
    let before = seen(open.next(soon).await.unwrap());
    page.next(soon).await.unwrap();
    minutes(&app, 1).await;
    assert!(page.next(soon).await.is_some());
    assert_eq!(open.next(never).await, None);
    water.is(Is::Low);
    minutes(&app, 1).await;
    let now = seen(open.next(soon).await.unwrap());
    let all = now.as_array().unwrap();
    assert_eq!(all.len(), before.as_array().unwrap().len() + 1, "{all:?}");
    let low = all.iter().find(|one| one["name"] == "well").unwrap();
    assert_eq!(
        (&low["kind"], &low["told"]),
        (&json!("well.low"), &json!(true))
    );
    assert_eq!(low["says"], "Little water is left: 2 feet");
    water.is(Is::Well);
    minutes(&app, 1).await;
    assert_eq!(seen(open.next(soon).await.unwrap()), before);
}

#[tokio::test]
async fn work_that_was_given_up_is_told() {
    let app = TestApp::start(garden(&water(), None), &[]).await;
    let admin = app.admin().await;
    let sql = "INSERT INTO roka_tasks.task (name, input, cause, at, stopped, failed, since) VALUES ('fetch', '{}', 'test', $1, true, 'no', $1) RETURNING id";
    let _: Vec<i64> = app.sql(sql, &[&app.now()]).await;
    minutes(&app, 2).await;
    let all = told(&app, admin).await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(text(&all[0]).contains("came to nothing"), "{all:?}");
}

#[tokio::test]
async fn work_whose_failing_something_else_tells_of_is_not_told_beside_it() {
    let look = Lookout::new("well", &["well.low"], async |_| Ok(Found::Well(None)));
    let look = look.speaks_for(&["fetch"]).shown_at("/wells");
    let system = App::new("garden", "0.1.0").words(WORDS);
    let system = system.module(Module::new("well").looks_out(look));
    let app = TestApp::start(system, &[]).await;
    let admin = app.admin().await;
    let sql = "INSERT INTO roka_tasks.task (name, input, cause, at, stopped, failed, since) VALUES ('fetch', '{}', 'test', $1, true, 'no', $1) RETURNING id";
    let _: Vec<i64> = app.sql(sql, &[&app.now()]).await;
    minutes(&app, 2).await;
    assert_eq!(told(&app, admin).await.len(), 0);
    let seen = admin.get("/api/watch").await.ok();
    assert_eq!(thing(&seen, "well")["link"], "/wells");
}

#[tokio::test]
async fn nobody_has_the_watch_wait_or_done_less_often() {
    let app = TestApp::start(garden(&water(), None), &[]).await;
    let admin = app.admin().await;
    let at = |does: &str| format!("/api/rounds/watch.look/{does}");
    let paused = admin.post(&at("pause"), json!({"why": "it is loud"})).await;
    paused.refused(422, "round_never_waits");
    let seldom = json!({"how": "every", "seconds": 3600, "why": "it is loud"});
    let moved = admin.post(&at("set-when"), seldom).await;
    moved.refused(422, "round_never_waits");
    let all = admin.get("/api/rounds").await.ok();
    let mut all = all["data"].as_array().unwrap().iter();
    let one = all.find(|one| one["name"] == "watch.look").unwrap();
    assert_eq!(one["never_waits"], true);
    assert_eq!(one["seconds"], 60);
    admin
        .post(&at("now"), json!({"why": "to see it"}))
        .await
        .ok();
}

#[tokio::test]
async fn a_trouble_without_words_does_not_start() {
    let look = Lookout::new("well", &["well.dry"], async |_| Ok(Found::Well(None)));
    let words = r#"{"well": {"en": "The well", "zh": "水井"}, "well.dry": {"en": "It is dry", "zh": "干了"}, "well.dry.means": {"en": "No water", "zh": "没有水"}}"#;
    let app = App::new("garden", "0.1.0").words(words);
    let app = app.module(Module::new("well").looks_out(look));
    none_begins([(app, "well.dry.first has no text")]).await;
}
