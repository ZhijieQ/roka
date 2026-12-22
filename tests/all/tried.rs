//! What is only tried: all of it is done and checked, down to what the database looks at when it is committed, and nothing of it
//! is left: no row, no notice, no work, no line in the audit.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Arc;

use roka::{
    prelude::*,
    web::{Asked, Served},
};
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

/// Tries to take one; `twice`: what may do something no transaction undoes is not tried.
async fn tries(visit: Visit, Json(asked): Json<Tried>) -> Result<()> {
    let served: Arc<Served> = visit.context().shared()?;
    let server = served.server().unwrap();
    let seat = |e: &&Arc<roka::web::Endpoint>| e.is_post_to(&asked.to);
    let take = server.endpoints().iter().find(seat).unwrap();
    let one = Asked {
        body: Some(asked.body),
        ..Asked::default()
    };
    take.tries(&server, visit.caller().clone(), &one).await
}
#[derive(Deserialize, Schema)]
struct Tried {
    to: String,
    body: Value,
}

#[tokio::test]
async fn what_is_tried_says_what_would_become_of_it_and_leaves_nothing() {
    let app = App::new("seats", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("seats").notices(&["seats.taken"]).routes([
                post("/api/seats", SIGNED_IN, take).named("take"),
                post("/api/staff_seats", STAFF, take).named("staff"),
                post("/api/twice", SIGNED_IN, take)
                    .named("twice")
                    .repeatable("for the test"),
                post("/api/try", SIGNED_IN, tries)
                    .named("try")
                    .repeatable("nothing comes of it"),
            ]),
        );
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let ann = app.sign_up("ann@example.com").await;
    let trying = async |nth: i32| {
        ann.post(
            "/api/try",
            json!({"to": "/api/seats", "body": {"nth": nth}}),
        )
        .await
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
    let staff = json!({"to": "/api/staff_seats", "body": {"nth": 3}});
    ann.post("/api/try", staff)
        .await
        .refused(403, "not_allowed");
    let refused = "SELECT count(*) FROM roka.audit WHERE action = 'seats.staff'";
    assert_eq!(app.sql::<i64>(refused, &[]).await, [0]);
    // What nobody knows again when it is sent twice may work outside its transaction, and is not tried.
    let other = ann
        .post("/api/try", json!({"to": "/api/twice", "body": {"nth": 2}}))
        .await;
    assert_eq!(other.status, 500);
    assert_eq!(left().await, (1, 1, 1));
}
