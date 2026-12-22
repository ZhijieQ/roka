//! By which clock people are told moments: pages, notices, letters and the days one looks for go by the same.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

/// Tells the caller until when he can pay, and how much.
async fn tell(tx: Tx) -> Result<()> {
    let with =
        json!({"until": Text::moment(tx.now()), "sum": Text::money(&Money::new(147_880, "EUR"))});
    tx.notify(tx.account()?, Notice::words("dues.soon", with))
}

fn dues() -> App {
    App::new("dues", "0.1.0")
        .words("en", &[("dues.soon", "Pay {sum} by {until}")])
        .words("zh", &[("dues.soon", "{until} 以前付好 {sum}")])
        .notices_by_default("dues.soon", &["mail"])
        .module(
            Module::new("dues")
                .notices(&["dues.soon"])
                // Ann works in a branch; the others come from outside.
                .zone_by("SELECT 'America/New_York' FROM roka_accounts.login WHERE account_id = $1 AND value = 'ann@example.com'")
                .routes([post("/api/tell", SIGNED_IN, tell).repeatable("it tells again")]),
        )
}

const HERE: &[(&str, &str)] = &[
    ("APP_REGISTRATION", "open"),
    ("APP_TIME_ZONE", "Asia/Shanghai"),
];

fn in_the_evening(app: &TestApp) {
    let at: Timestamp = "2100-12-22T18:21:00Z".parse().unwrap();
    app.later(at.duration_since(app.now()));
}

#[tokio::test]
async fn a_moment_is_told_by_the_clock_of_his_place_else_of_his_browser_else_it_says_which() {
    let app = TestApp::start(dues(), HERE).await;
    in_the_evening(&app);
    let ann = app.sign_up("ann@example.com").await;
    let bob = app.sign_up("bob@example.com").await;
    let cid = app.sign_up("cid@example.com").await;
    for (who, zone) in [(&ann, "Asia/Tokyo"), (&bob, "Europe/Berlin")] {
        who.put("/api/me/time-zone", json!({"time_zone": zone}))
            .await
            .ok();
    }
    cid.put("/api/me/time-zone", json!({"time_zone": "Mars/Olympus"}))
        .await
        .refused(422, "zone_unknown");
    cid.put("/api/me/language", json!({"language": "zh"}))
        .await
        .ok();
    app.work().await;
    app.mails();
    for (who, address, zone, by, said) in [
        (
            &ann,
            "ann@example.com",
            "America/New_York",
            "place",
            "Pay €1,478.80 by Dec 22, 2100, 1:21 PM",
        ),
        (
            &bob,
            "bob@example.com",
            "Europe/Berlin",
            "browser",
            "Pay €1,478.80 by Dec 22, 2100, 7:21 PM",
        ),
        (
            &cid,
            "cid@example.com",
            "Asia/Shanghai",
            "system",
            "2100年12月23日 02:21（UTC+8） 以前付好 €1,478.80",
        ),
    ] {
        assert_eq!(
            who.get("/api/me/time-zone").await.ok(),
            json!({"time_zone": zone, "by": by})
        );
        who.post("/api/tell", json!({})).await.ok();
        app.work().await;
        let letter = app.mails().pop().unwrap();
        assert_eq!(letter.to, address);
        assert!(letter.text.contains(said), "{}", letter.text);
        let inbox = who.get("/api/me/notices").await.ok();
        assert_eq!(inbox["data"][0]["text"], said);
    }
}

/// 18:21 in UTC is the 23rd in Shanghai, where the system is, and the 22nd where he looks.
#[tokio::test]
async fn the_days_one_looks_for_in_the_audit_are_by_the_clock_one_is_told_moments_by() {
    let app = TestApp::start(dues(), HERE).await;
    in_the_evening(&app);
    let admin = app.admin().await;
    admin.post("/api/tell", json!({})).await.ok();
    let found = async |day: &str| {
        let at = format!("/api/audit?from={day}&to={day}");
        let found = admin.get(&at).await.ok();
        found["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["action"] == "dues.post_tell")
    };
    assert!(!found("2100-12-22").await && found("2100-12-23").await);
    admin
        .put("/api/me/time-zone", json!({"time_zone": "Europe/Berlin"}))
        .await
        .ok();
    assert!(found("2100-12-22").await && !found("2100-12-23").await);
}

#[tokio::test]
#[should_panic(expected = "two modules say by which clock people are told moments")]
async fn two_modules_that_say_it_do_not_start() {
    let another = Module::new("another").zone_by("SELECT 'UTC' WHERE $1::uuid IS NULL");
    TestApp::start(dues().module(another), HERE).await;
}
