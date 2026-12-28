//! Whoever is put out hears nothing more at once: what is open on another instance ends as his session does, and with it.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::prelude::*;
use roka_testing::{Client, Live, PASSWORD, TestApp, Value, json};

/// Long before it would be asked anew though nothing is told.
const SOON: Duration = Duration::from_secs(8);
const SHORT: Duration = Duration::from_millis(1500);
const OPEN: &str = "/api/me/permissions";

struct Two {
    app: TestApp,
    other: TestApp,
}

impl Two {
    async fn start() -> Self {
        let made = || App::new("doors", "0.1.0");
        let app = TestApp::start(made(), &[("APP_OWN_KEYS", "on")]).await;
        app.admin().await;
        let other = app.again(made(), &[]).await;
        Self { app, other }
    }
    /// With the same session as this one has, on the other instance.
    fn there(&self, who: &Client) -> Client {
        let cookie = who.cookie().unwrap();
        self.other.anyone().with_header("cookie", &cookie)
    }
}

async fn open(who: &Client) -> Live {
    let mut live = who.live(OPEN).await;
    live.next(SOON).await.unwrap();
    live
}

async fn ends(live: &mut Live, what: &str) {
    let end = live.end(SOON).await;
    let end = end.unwrap_or_else(|| panic!("{what}: it goes on"));
    assert_eq!(end["code"], "not_signed_in", "{what}");
}

#[tokio::test]
async fn what_is_open_elsewhere_ends_with_the_session() {
    let two = Two::start().await;
    let ann = two.app.person("ann").await;
    let bea = two.app.person("bea").await;
    let mut hers = open(&two.there(&ann)).await;
    let mut of_bea = open(&two.there(&bea)).await;
    let again = async || two.app.anyone().signed_in("ann", PASSWORD).await;

    let second = again().await;
    let mut live = open(&two.there(&second)).await;
    second.post("/api/auth/logout", json!({})).await.ok();
    ends(&mut live, "signed out").await;

    let second = again().await;
    let mut live = open(&two.there(&second)).await;
    let all = ann.get("/api/me/sessions").await.ok();
    let one = all.as_array().unwrap().iter().find(|s| s["this"] == false);
    let one = one.unwrap()["id"].as_str().unwrap();
    let one = format!("/api/me/sessions/{one}");
    ann.delete(&one).await.ok();
    ends(&mut live, "one of them").await;

    let second = again().await;
    let mut live = open(&two.there(&second)).await;
    ann.delete("/api/me/sessions").await.ok();
    ends(&mut live, "all the others").await;

    let key = json!({"name": "a script", "until": two.app.now() + SignedDuration::from_hours(24)});
    let key = ann.post("/api/me/keys", key).await.ok();
    let by_key = two.other.anyone();
    let by_key = by_key.with_key(key["secret"].as_str().unwrap());
    let mut live = open(&by_key).await;
    let id = key["key"]["id"].as_str().unwrap();
    ann.delete(&format!("/api/me/keys/{id}")).await.ok();
    ends(&mut live, "a key").await;

    assert!(hers.end(SHORT).await.is_none(), "her own goes on");
    let account = ann.account().await;
    let admin = two.app.admin().await;
    let disable = format!("/api/accounts/{account}/disable");
    admin.post(&disable, json!({})).await.ok();
    ends(&mut hers, "the account is shut").await;
    assert!(of_bea.end(SHORT).await.is_none(), "another's goes on");
}

/// Nobody tells of that.
#[tokio::test]
async fn what_is_open_ends_when_the_session_is_over_by_the_clock() {
    let two = Two::start().await;
    let ann = two.app.person("ann").await;
    let second = SignedDuration::from_secs(1);
    let key = json!({"name": "a script", "until": two.app.now() + second * 2});
    let key = ann.post("/api/me/keys", key).await.ok();
    let by_key = two.other.anyone();
    let by_key = by_key.with_key(key["secret"].as_str().unwrap());
    let mut live = open(&by_key).await;
    two.other.later(second * 2);
    ends(&mut live, "its time is over").await;
}

#[tokio::test]
async fn what_is_open_is_ones_own_again_when_one_looks_as_another_no_more() {
    let two = Two::start().await;
    let ann = two.app.person("ann").await.account().await;
    let admin = two.app.admin().await;
    let there = two.there(admin);
    let mut live = there.live(OPEN).await;
    let all = |said: Option<Value>| {
        let said = said.unwrap();
        said["permissions"].as_array().unwrap().len()
    };
    assert!(all(live.next(SOON).await) > 0);
    let look = json!({"why": "to see what she sees"});
    let look = admin.post(&format!("/api/accounts/{ann}/look"), look).await;
    look.ok();
    assert_eq!(all(live.next(SOON).await), 0);
    let end = admin.post("/api/auth/look/end", json!({})).await;
    end.ok();
    assert!(all(live.next(SOON).await) > 0);
}
