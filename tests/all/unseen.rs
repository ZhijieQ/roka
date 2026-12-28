//! Somebody asks for a record that is there and not for him: he is told that there is no such thing, as of an id that nothing has, and it is
//! in the audit that he did.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka_testing::{SignedDuration, TestApp, json};
use uuid::Uuid;

use crate::stand_in::{NORTH, SOUTH, app, approves, claim};

/// The lines of refused ones, in their order: the action, the record and why.
async fn refused(app: &TestApp) -> Vec<String> {
    app.context().unseen_is_written().await;
    let sql = "SELECT action || ' ' || kind || ' ' || record_id || ' ' || array_to_string(codes, ',') FROM roka.audit WHERE outcome = 'refused' AND record_id IS NOT NULL ORDER BY id";
    app.sql(sql, &[]).await
}

#[tokio::test]
async fn asking_for_what_is_not_his_to_see_is_written_down_and_not_said() {
    let app = TestApp::start(app(), &[]).await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let one = claim(&app, &cid, NORTH).await;
    let none = Uuid::new_v4().to_string();
    let open = |id: &str| format!("/api/claims/{id}");
    let not_there = ben.get(&open(&none)).await;
    let hidden = ben.get(&open(&one)).await;
    hidden.refused(404, "not_found");
    let said = |mut answer: roka_testing::Answer| {
        answer.body.as_object_mut().unwrap().remove("trace");
        (answer.status, answer.body)
    };
    assert_eq!(said(hidden), said(not_there));
    let line = |action: &str| format!("claims.{action} claim {one} not_found");
    let opened = line("get_claims_id");
    assert_eq!(refused(&app).await, std::slice::from_ref(&opened));
    // Each thing he tries with it is a line of its own, and the same again soon is none.
    approves(&ben, &one).await.refused(404, "not_found");
    approves(&ben, &none).await.refused(404, "not_found");
    ben.get(&open(&one)).await.refused(404, "not_found");
    let approved = line("post_claims_id_approve");
    assert_eq!(refused(&app).await, [opened.clone(), approved.clone()]);
    app.later(SignedDuration::from_mins(2));
    ben.get(&open(&one)).await.refused(404, "not_found");
    let mut all = vec![opened.clone(), approved, opened.clone()];
    assert_eq!(refused(&app).await, all);
    // It is his own doing, from where he did it; and nobody fills the audit who is not signed in.
    let whose = "SELECT count(*) FROM roka.audit WHERE outcome = 'refused' AND record_id IS NOT NULL AND account_id = $1::text::uuid AND credential = 'session'";
    let b = ben.account().await;
    assert_eq!(app.sql::<i64>(whose, &[&b]).await, [3]);
    app.anyone()
        .get(&open(&one))
        .await
        .refused(401, "not_signed_in");
    // What happened to it, and its place on a list, live.
    let story = |id: &str| format!("/api/history?kind=claim&record_id={id}");
    ben.get(&story(&one)).await.refused(404, "not_found");
    ben.get(&story(&none)).await.refused(404, "not_found");
    all.push(format!("audit.get_history claim {one} not_found"));
    assert_eq!(refused(&app).await, all);
    for id in [&one, &none] {
        let mut live = ben.live(&format!("/api/claims?around={id}")).await;
        let end = live.end(Duration::from_secs(8)).await.unwrap();
        assert_eq!(end["code"], json!("not_found"));
    }
    all.push(line("list_claim"));
    assert_eq!(refused(&app).await, all);
    // Whoever sees it and may not do that is refused for that; and what he takes away does not tell him that it is there.
    app.grant(&b, "auditor", Some(("office", SOUTH))).await;
    let known = ben.post("/api/me/known", json!({})).await.ok().to_string();
    assert!(!known.contains(&one), "{known}");
    app.grant(&b, "auditor", Some(("office", NORTH))).await;
    ben.get(&open(&one)).await.ok();
    approves(&ben, &one).await.refused(403, "not_allowed");
    assert_eq!(refused(&app).await, all);
}
