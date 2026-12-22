//! A sort of notice that goes out by mail by default (`App::notices_by_default`): to whoever never chose, until he chooses.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

/// Tells the caller that something of his went out.
async fn tell(tx: Tx) -> Result<()> {
    tx.notify(
        tx.account()?,
        Notice::new("parcel_sent", "Your parcel went out").link("/parcels/1"),
    )
}

/// Tells of a sort no module sends.
async fn tell_unknown(tx: Tx) -> Result<()> {
    tx.notify(tx.account()?, Notice::new("parcel_lost", "Lost"))
}

fn parcels() -> Module {
    Module::new("parcels").notices(&["parcel_sent"]).routes([
        post("/api/tell", SIGNED_IN, tell).repeatable("it tells again"),
        post("/api/tell-unknown", SIGNED_IN, tell_unknown).repeatable("it tells again"),
    ])
}

#[tokio::test]
#[should_panic(
    expected = "notices of parcel_lost have something by default, and no module sends them"
)]
async fn a_default_for_a_sort_no_module_sends_does_not_start() {
    let app = App::new("defaults", "0.1.0")
        .module(parcels())
        .notices_by_default("parcel_lost", &["mail"]);
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "notices of parcel_lost have something by default")]
async fn quiet_hours_for_a_sort_no_module_sends_do_not_start() {
    let app = App::new("defaults", "0.1.0")
        .module(parcels())
        .quiet_by_default(
            "parcel_lost",
            Time::constant(22, 0, 0, 0),
            Time::constant(7, 0, 0, 0),
        );
    TestApp::start(app, &[]).await;
}

/// A sort the system keeps quiet at night: whoever set no quiet hours of his own gets it in the morning, in the zone of the system;
/// whoever set his own goes by them.
#[tokio::test]
async fn a_sort_kept_quiet_at_night_goes_out_in_the_morning_unless_he_set_his_own() {
    let app = App::new("defaults", "0.1.0")
        .module(parcels())
        .notices_by_default("parcel_sent", &["mail"])
        .quiet_by_default(
            "parcel_sent",
            Time::constant(22, 0, 0, 0),
            Time::constant(7, 0, 0, 0),
        );
    let app = TestApp::start(
        app,
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_TIME_ZONE", "Europe/Lisbon"),
        ],
    )
    .await;
    // 23:00 in Lisbon (UTC in winter)
    app.later(SignedDuration::from_hours(14));
    let zoe = app.sign_up("zoe@example.com").await;
    let max = app.sign_up("max@example.com").await;
    // Max keeps no quiet hours at night, but from 12:00 to 13:00.
    max.put(
        "/api/me/notices/quiet",
        json!({"starts": "12:00", "ends": "13:00", "zone": "Europe/Lisbon"}),
    )
    .await
    .ok();
    app.mails();
    let tom = app.sign_up("tom@example.com").await;
    for told in [&zoe, &zoe, &zoe, &tom, &max] {
        told.post("/api/tell", json!({})).await.ok();
        app.work().await;
    }
    let to = |mails: &[roka_testing::Sent]| mails.iter().map(|m| m.to.clone()).collect::<Vec<_>>();
    assert_eq!(to(&app.mails()), ["max@example.com"]);
    assert_eq!(zoe.get("/api/me/notices").await.ok()["unread"], 3);
    // Tom wants none by mail any more, before the night is over.
    tom.put("/api/me/notices/choices", json!({"chosen": []}))
        .await
        .ok();
    // 07:00 the next morning: all that came in the night is one message
    app.later(SignedDuration::from_hours(8));
    app.work().await;
    let morning = app.mails();
    assert_eq!(to(&morning), ["zoe@example.com"]);
    let text = &morning[0].text;
    assert!(text.contains("3 of the same kind"), "{text}");
    app.later(SignedDuration::from_hours(1));
    app.work().await;
    assert!(app.mails().is_empty());
}

#[tokio::test]
async fn a_notice_of_a_sort_no_module_sends_is_a_mistake() {
    let app = TestApp::start(App::new("defaults", "0.1.0").module(parcels()), &[]).await;
    let ann = app.person("ann").await;
    assert_eq!(ann.post("/api/tell-unknown", json!({})).await.status, 500);
}

#[tokio::test]
async fn who_chose_before_the_defaults_came_keeps_what_he_chose() {
    let app = TestApp::start(App::new("defaults", "0.1.0").module(parcels()), &[]).await;
    let ann = app.person("ann").await;
    ann.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "parcel_sent", "channel": "mail"}]}),
    )
    .await
    .ok();
    // as it stood before: choices, and nobody written down as having chosen
    let db = app.owner_connection().await;
    db.batch_execute("DELETE FROM roka_notices.chose")
        .await
        .unwrap();
    db.batch_execute(include_str!(
        "../../crates/roka-notices/migrations/00006_chose_before.sql"
    ))
    .await
    .unwrap();
    let chose: Vec<i64> = app
        .sql("SELECT count(*) FROM roka_notices.chose", &[])
        .await;
    assert_eq!(chose, [1]);
}

#[tokio::test]
async fn a_notice_goes_by_mail_by_default_until_he_chooses_otherwise() {
    let app = App::new("defaults", "0.1.0")
        .module(parcels())
        .notices_by_default("parcel_sent", &["mail"]);
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let zoe = app.sign_up("zoe@example.com").await;
    app.mails();
    zoe.post("/api/tell", json!({})).await.ok();
    app.work().await;
    let mails = app.mails();
    // From a letter the page opens by its whole address; in the inbox it is a place in the system.
    let letters: Vec<_> = mails
        .iter()
        .map(|m| (m.to.as_str(), m.text.as_str()))
        .collect();
    let said = "Your parcel went out\n\nhttps://example.test/parcels/1";
    assert_eq!(letters, [("zoe@example.com", said)]);
    let inbox = zoe.get("/api/me/notices").await.ok();
    assert_eq!(inbox["data"][0]["link"], "/parcels/1");
    let choices = zoe.get("/api/me/notices/choices").await.ok();
    assert_eq!(
        choices["chosen"],
        json!([{"kind": "parcel_sent", "channel": "mail"}])
    );
    // Whether a way out reaches him is said: to who has no address no letter goes.
    let mail = |reaches: bool| json!([{"name": "mail", "reaches": reaches}]);
    assert_eq!(choices["channels"], mail(true));
    let (robot, _) = app.program("robot").await;
    let his = robot.get("/api/me/notices/choices").await.ok();
    assert_eq!(his["channels"], mail(false));
    // He chooses nothing beside the inbox: no more letters.
    zoe.put("/api/me/notices/choices", json!({"chosen": []}))
        .await
        .ok();
    zoe.post("/api/tell", json!({})).await.ok();
    app.work().await;
    assert!(app.mails().is_empty());
    assert_eq!(
        zoe.get("/api/me/notices/choices").await.ok()["chosen"],
        json!([])
    );
}
