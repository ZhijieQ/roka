//! What somebody has to mean each time: he shows for that one thing that it is he, and for no other.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, PASSWORD, TestApp, json};

#[derive(Deserialize, Schema)]
struct Seat {
    nth: i32,
}

async fn take(tx: Tx, Json(seat): Json<Seat>) -> Result<()> {
    tx.confirmed_for_this().await?;
    // Whatever this calls may want it too: it is one thing.
    tx.confirmed_for_this().await?;
    check(seat.nth > 0, "no_such_seat")?;
    let id: Id<Seat> = tx.new_id();
    let sql = "INSERT INTO through.seat (id, nth) VALUES ($1, $2)";
    tx.execute(sql, &[&id, &seat.nth]).await?;
    Ok(())
}

async fn look(_: Tx) -> Result<()> {
    Ok(())
}

async fn started() -> TestApp {
    let app = App::new("seats", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("seats").routes([
                post("/api/seats", SIGNED_IN, take)
                    .refuses(&["no_such_seat"])
                    .named("take"),
                post("/api/looks", SIGNED_IN, look)
                    .named("look")
                    .confirmed(),
            ]),
        );
    TestApp::start(app, &[]).await
}

async fn confirm(who: &Client) {
    let shown = json!({"password": PASSWORD});
    who.post("/api/auth/confirm", shown).await.ok();
}

#[tokio::test]
async fn what_he_showed_for_one_thing_is_good_for_no_other() {
    let app = started().await;
    let ann = app.person("ann").await;
    let take = async |nth: i32| ann.post("/api/seats", json!({"nth": nth})).await;
    // That he has just signed in lets him do what asks for that, and is not meant for this.
    ann.post("/api/looks", json!({})).await.ok();
    take(1).await.refused(401, "confirmation_required");
    confirm(&ann).await;
    // What is refused has not used it up.
    take(0).await.refused(422, "no_such_seat");
    take(1).await.ok();
    take(2).await.refused(401, "confirmation_required");
    // The other kind goes on for its ten minutes.
    ann.post("/api/looks", json!({})).await.ok();
    let shown = "SELECT detail ->> 'roka.confirmed_for_this' IS NOT NULL FROM roka.audit WHERE action = 'seats.take' AND outcome = 'done'";
    assert_eq!(app.sql::<bool>(shown, &[]).await, [true]);

    // Good for two minutes.
    confirm(&ann).await;
    app.away(SignedDuration::from_secs(121));
    ann.post("/api/looks", json!({})).await.ok();
    take(2).await.refused(401, "confirmation_required");
    confirm(&ann).await;
    // Not of another of his sessions.
    let elsewhere = app.anyone().signed_in("ann", PASSWORD).await;
    let there = elsewhere.post("/api/seats", json!({"nth": 2})).await;
    there.refused(401, "confirmation_required");
    take(2).await.ok();
}

/// Two at once: one of them has it.
#[tokio::test]
async fn what_he_showed_is_used_by_one_of_two_that_come_at_once() {
    let app = started().await;
    let ann = app.person("ann").await;
    confirm(&ann).await;
    let take = async |nth: i32| ann.post("/api/seats", json!({"nth": nth})).await.status;
    let (one, two) = tokio::join!(take(1), take(2));
    let mut both = [one, two];
    both.sort_unstable();
    assert_eq!(both, [204, 401]);
}
