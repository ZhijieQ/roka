//! What many tests begin with alike is done once: each goes on from there on a copy of its own (roka-testing, `TestApp::leave`).

use roka_testing::{SignedDuration, TestApp, json};
use shop::app;

/// Two go on from where the first was left: with who was there, with the mail nobody had looked at and by the clock as it stood;
/// what one does the other does not see.
#[tokio::test]
async fn others_go_on_from_where_one_was_left() {
    let first = TestApp::start(app(), &[("APP_REGISTRATION", "open")]).await;
    let ann = first.person("ann").await.account().await;
    let asked = first.anyone();
    let body = json!({"email": "bo@example.com"});
    asked.post("/api/auth/register", body).await.ok();
    first.work().await;
    first.later(SignedDuration::from_hours(30));
    let stood = first.now();
    let left = first.leave().await;

    let (one, two) = (left.again(app(), &[]).await, left.again(app(), &[]).await);
    assert_eq!((one.now(), two.now()), (stood, stood));
    one.link_to("bo@example.com");
    two.link_to("bo@example.com");
    let signed_in = one.anyone().signed_in("ann", roka_testing::PASSWORD).await;
    assert_eq!(signed_in.account().await, ann);
    one.person("cy").await;
    two.person("cy").await;
}
