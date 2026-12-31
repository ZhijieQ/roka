#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

use crate::none_begins;

async fn tell(tx: Tx) -> Result<()> {
    tx.notify(
        tx.account()?,
        Notice::new("parcel_sent", "Your parcel went out").link("/parcels/1"),
    )
}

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
async fn a_default_for_a_sort_no_module_sends_does_not_start() {
    let with = || App::new("defaults", "0.1.0").module(parcels());
    let (from, to) = (Time::constant(22, 0, 0, 0), Time::constant(7, 0, 0, 0));
    let why = "notices of parcel_lost have something by default, and no module sends them";
    none_begins([
        (with().notices_by_default("parcel_lost", &["mail"]), why),
        (with().quiet_by_default("parcel_lost", from, to), why),
    ])
    .await;
}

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
    app.later(SignedDuration::from_hours(14));
    let zoe = app.sign_up("zoe@example.com").await;
    let max = app.sign_up("max@example.com").await;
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
    tom.put("/api/me/notices/choices", json!({"chosen": []}))
        .await
        .ok();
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
        json!([{"kind": "parcel_sent", "channel": "mail"}, {"kind": "roka.watch", "channel": "mail"}])
    );
    let mail = |reaches: bool| json!([{"name": "mail", "reaches": reaches}]);
    assert_eq!(choices["channels"], mail(true));
    let (robot, _) = app.program("robot").await;
    let his = robot.get("/api/me/notices/choices").await.ok();
    assert_eq!(his["channels"], mail(false));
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
