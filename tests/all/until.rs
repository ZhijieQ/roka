#![allow(
    clippy::panic,
    reason = "a test stops where what it waits for does not come"
)]

use std::time::{Duration, Instant};

use roka_testing::TestApp;

const MOST: Duration = Duration::from_secs(20);

pub async fn holds(what: &str, mut looks: impl AsyncFnMut() -> bool) {
    let begun = Instant::now();
    while !looks().await {
        assert!(begun.elapsed() < MOST, "this never came: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

pub async fn stand_waiting(app: &TestApp, many: i64) {
    let sql = "SELECT count(DISTINCT pid) FROM pg_locks JOIN pg_stat_activity USING (pid) WHERE NOT granted AND datname = current_database()";
    let looks = app.owner_connection().await;
    let what = format!("{many} that wait for a lock");
    holds(&what, async || {
        let row = looks.query_one(sql, &[]).await;
        row.is_ok_and(|row| row.get::<_, i64>(0) >= many)
    })
    .await;
}
