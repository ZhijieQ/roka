//! What is only tried: all of it is done and checked, down to what the database looks at when it is committed, and nothing of it
//! is left: no row, no notice, no work, no line in the audit.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

const STAFF: Permission = Permission::new("seats.staff", "Take the seats of the staff");

#[derive(Deserialize, Schema)]
struct Seat {
    nth: i32,
}

async fn take(tx: Tx, Json(seat): Json<Seat>) -> Result<()> {
    check(seat.nth > 0, "no_such_seat")?;
    let id: Id<Seat> = tx.new_id();
    tx.execute(
        "INSERT INTO through.seat (id, nth) VALUES ($1, $2)",
        &[&id, &seat.nth],
    )
    .await?;
    tx.notify(tx.account()?, Notice::new("seats.taken", "You have a seat"))
}

/// Tries another route for whoever asks, and does it where that is wanted.
async fn asks(visit: Visit, Json(asked): Json<AnotherOne>) -> Result<()> {
    let route = visit
        .route(&asked.at)
        .ok_or_else(|| refuse("no_such_route"))?;
    if let Some(key) = &asked.key {
        let came = route.run(asked.body, Some(key)).await?;
        return check(came.status == 204, "not_done");
    }
    route.tries(asked.body).await
}
#[derive(Deserialize, Schema)]
struct AnotherOne {
    at: String,
    body: Value,
    key: Option<String>,
}

#[tokio::test]
async fn what_is_tried_says_what_would_become_of_it_and_leaves_nothing() {
    let app = App::new("seats", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("seats").notices(&["seats.taken"]).routes([
                post("/api/seats", SIGNED_IN, take)
                    .refuses(&["no_such_seat"])
                    .named("take")
                    .can_be_tried(),
                post("/api/staff_seats", STAFF, take)
                    .refuses(&["no_such_seat"])
                    .named("staff")
                    .can_be_tried(),
                post("/api/other", SIGNED_IN, take)
                    .refuses(&["no_such_seat"])
                    .named("other"),
                post("/api/another", SIGNED_IN, asks)
                    .refuses(&["no_such_route", "no_such_seat"])
                    .named("another")
                    .repeatable("for the test"),
            ]),
        );
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    // By itself, and by another route that asks it.
    let tries = ann.clone().with_header("try", "true");
    let trying = async |nth: i32| {
        let one = tries.post("/api/seats", json!({"nth": nth})).await;
        let asked = json!({"at": "POST /api/seats", "body": {"nth": nth}});
        let other = ann.post("/api/another", asked).await;
        assert_eq!((one.status, &one.body), (other.status, &other.body));
        one
    };
    let left = async || {
        app.work().await;
        let rows = app
            .sql::<i64>("SELECT count(*) FROM through.seat", &[])
            .await[0];
        let audit = app
            .sql::<i64>(
                "SELECT count(*) FROM roka.audit WHERE action = 'seats.take'",
                &[],
            )
            .await[0];
        let notices = ann.get("/api/me/notices").await.ok()["data"]
            .as_array()
            .unwrap()
            .len();
        (rows, audit, notices)
    };
    trying(1).await.ok();
    trying(1).await.ok();
    trying(0).await.refused(422, "no_such_seat");
    assert_eq!(left().await, (0, 0, 0));
    ann.post("/api/seats", json!({"nth": 1})).await.ok();
    assert_eq!(left().await, (1, 1, 1));
    // Two have the same seat: the database says so only at the end.
    let taken = trying(1).await;
    taken.refused(409, "already_exists");
    let nth = json!([{"field": "nth", "code": "already_exists"}]);
    assert_eq!(taken.body["faults"], nth);
    assert_eq!(left().await, (1, 1, 1));
    // Whoever may not do it is told so, and nobody finds that he tried.
    let staff = json!({"at": "POST /api/staff_seats", "body": {"nth": 3}});
    ann.post("/api/another", staff)
        .await
        .refused(403, "not_allowed");
    tries
        .post("/api/staff_seats", json!({"nth": 3}))
        .await
        .refused(403, "not_allowed");
    let refused = "SELECT count(*) FROM roka.audit WHERE action = 'seats.staff'";
    assert_eq!(app.sql::<i64>(refused, &[]).await, [0]);
    // What does not say that it can be is not tried: nobody would find that somebody guessed by it.
    tries
        .post("/api/other", json!({"nth": 2}))
        .await
        .refused(400, "cannot_be_tried");
    let other = json!({"at": "POST /api/other", "body": {"nth": 2}});
    assert_eq!(ann.post("/api/another", other).await.status, 500);
    ann.post("/api/another", json!({"at": "POST /api/none", "body": {}}))
        .await
        .refused(422, "no_such_route");
    assert_eq!(left().await, (1, 1, 1));
    // Done from there it is done as if he had asked for it, once for a key.
    let done = json!({"at": "POST /api/seats", "body": {"nth": 2}, "key": "a"});
    ann.post("/api/another", done.clone()).await.ok();
    ann.post("/api/another", done).await.ok();
    assert_eq!(left().await, (2, 2, 2));
}
