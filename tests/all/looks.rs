//! What the pages remember for somebody.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, PASSWORD, TestApp, json};

const KEPT: &str = "/api/me/kept";

async fn keep(who: &Client, of: &str, values: serde_json::Value) -> roka_testing::Answer {
    who.put(KEPT, json!({"of": of, "values": values})).await
}

#[tokio::test]
async fn what_is_kept_for_somebody_is_his_wherever_he_sits_and_nobody_elses() {
    let app = TestApp::start(App::new("plain", "0.1.0"), &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let bob = app.sign_up("bob@example.com").await;
    let (hers, his) = (ann.account().await, bob.account().await);
    assert_eq!(ann.get(KEPT).await.ok(), json!({"of": hers, "values": {}}));

    let there = app.anyone().signed_in("ann@example.com", PASSWORD).await;
    keep(
        &ann,
        &hers,
        json!({"dress": {"style": "ink"}, "ways/orders": "table"}),
    )
    .await
    .ok();
    let seen = there.get(KEPT).await.ok();
    assert_eq!(seen["values"]["ways/orders"], "table");
    // What is not named stays, and what is nothing goes.
    keep(&there, &hers, json!({"ways/orders": null, "big": 1.2}))
        .await
        .ok();
    let now = json!({"of": hers, "values": {"dress": {"style": "ink"}, "big": 1.2}});
    assert_eq!(ann.get(KEPT).await.ok(), now);
    assert_eq!(bob.get(KEPT).await.ok(), json!({"of": his, "values": {}}));
    // Sent late, when another has come in.
    keep(&bob, &hers, json!({"big": 2}))
        .await
        .refused(409, "kept_of_another");
    app.anyone().get(KEPT).await.refused(401, "not_signed_in");
    assert_eq!(bob.get(KEPT).await.ok(), json!({"of": his, "values": {}}));
}

#[tokio::test]
async fn so_much_is_kept_for_one_and_no_more() {
    let app = TestApp::start(App::new("plain", "0.1.0"), &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let of = ann.account().await;
    let large = |n: usize| json!("x".repeat(n));
    keep(&ann, &of, json!({"a": large((16 << 10) - 2)}))
        .await
        .ok();
    keep(&ann, &of, json!({"b": 1, "a": large(16 << 10)}))
        .await
        .refused(422, "kept_too_large");
    for name in [String::new(), "é".repeat(51)] {
        keep(&ann, &of, json!({name: 1}))
            .await
            .refused(422, "input_invalid");
    }
    let many = |from: usize, n: usize, one: serde_json::Value| {
        let all = (from..from + n).map(|i| (format!("n{i}"), one.clone()));
        serde_json::Value::Object(all.collect())
    };
    keep(&ann, &of, many(0, 199, json!(1))).await.ok();
    keep(&ann, &of, many(199, 1, json!(1)))
        .await
        .refused(422, "kept_too_large");
    let none = many(0, 199, serde_json::Value::Null);
    keep(&ann, &of, none).await.ok();
    keep(&ann, &of, many(0, 14, large(16_000))).await.ok();
    keep(&ann, &of, many(14, 3, large(16_000)))
        .await
        .refused(422, "kept_too_large");
    // Of what is refused nothing is kept.
    let values = ann.get(KEPT).await.ok()["values"]
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(values.len(), 15);
}

#[tokio::test]
async fn whoever_looks_as_another_has_what_is_his_own_and_whoever_goes_leaves_none() {
    let app = TestApp::start(App::new("plain", "0.1.0"), &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let hers = ann.account().await;
    keep(&ann, &hers, json!({"big": 1})).await.ok();
    let admin = app.admin().await;
    let mine = admin.account().await;
    let confirm = json!({"password": PASSWORD});
    admin.post("/api/auth/confirm", confirm.clone()).await.ok();
    let look = format!("/api/accounts/{hers}/look");
    admin.post(&look, json!({"why": "She asked"})).await.ok();
    assert_eq!(
        admin.get(KEPT).await.ok(),
        json!({"of": mine, "values": {}})
    );
    keep(admin, &mine, json!({"big": 2})).await.ok();
    keep(admin, &hers, json!({"big": 2}))
        .await
        .refused(409, "kept_of_another");
    assert_eq!(ann.get(KEPT).await.ok()["values"], json!({"big": 1}));

    ann.post("/api/auth/confirm", confirm).await.ok();
    let known = ann.post("/api/me/known", json!({})).await.ok();
    assert_eq!(
        known["known"]["account"]["kept"][0]["name"], "big",
        "{known}"
    );
    ann.post("/api/me/close", json!({})).await.ok();
    let left = "SELECT name FROM roka_accounts.kept WHERE account_id = $1::text::uuid";
    assert!(app.sql::<String>(left, &[&hers]).await.is_empty());
}
