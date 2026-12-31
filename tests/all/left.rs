use std::sync::atomic::{AtomicUsize, Ordering};

use roka_testing::{SignedDuration, TestApp, Value, json};
use shop::app;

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

#[tokio::test]
async fn what_all_begin_with_is_done_once() {
    let done = AtomicUsize::new(0);
    let begun = async || {
        let does = async |app: TestApp| {
            done.fetch_add(1, Ordering::Relaxed);
            let ann = app.person("ann").await;
            let came_to = json!({"id": ann.account().await, "in": ann.session()});
            app.later(SignedDuration::from_hours(30));
            (app, came_to)
        };
        TestApp::begun("ann is there", app, &[], does).await
    };
    let text = |of: &Value| of.as_str().unwrap().to_owned();
    let ((one, first), (two, second)) = tokio::join!(begun(), begun());
    let (three, third) = begun().await;
    assert_eq!((&first, &first), (&second, &third));
    assert!(done.load(Ordering::Relaxed) <= 1, "done more than once");
    for app in [one, two, three] {
        assert_eq!(app.now().to_string(), "2027-01-05T15:00:00Z");
        let ann = app.anyone().in_session(&text(&first["in"]));
        assert_eq!(ann.account().await, text(&first["id"]));
        app.person("bo").await;
    }
}

#[tokio::test]
async fn one_that_is_dropped_leaves_nothing_running() {
    let app = TestApp::start(shop::app(), &[]).await;
    drop(app);
    let running = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let ends = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while running() > 0 && tokio::time::Instant::now() < ends {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(running(), 0);
}
