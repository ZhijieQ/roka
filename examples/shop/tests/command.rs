//! The commands of a system, by the program itself as whoever runs it calls it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test stops where something is not as it should be"
)]

use std::process::{Command, Output};

use roka_testing::TestApp;

fn shop(app: &TestApp, words: &[&str]) -> Output {
    let settings = app.settings().iter();
    // The clock of the test, and how much it may ask for, are its own.
    let settings = settings.filter(|(name, _)| !name.starts_with("APP_CLOCK"));
    let mut shop = Command::new(env!("CARGO_BIN_EXE_shop"));
    shop.args(words)
        .envs(settings.cloned())
        .output()
        .expect("the shop does not run")
}

#[tokio::test]
async fn a_new_database_is_filled_by_the_command() {
    let app = TestApp::start(shop::app(), &[]).await;
    let filled = shop(&app, &["seed", "demo"]);
    let said = String::from_utf8_lossy(&filled.stdout).into_owned();
    let wrong = String::from_utf8_lossy(&filled.stderr).into_owned();
    assert!(filled.status.success(), "{said}{wrong}");
    let password = said.trim().rsplit(' ').next().unwrap();
    let bob = app.anyone().signed_in("bob@example.com", password).await;
    let orders = bob.get("/api/orders?count=1").await.ok();
    assert_eq!(orders["total"], 24, "{orders}");

    let again = shop(&app, &["seed", "demo"]);
    let said = String::from_utf8_lossy(&again.stdout).into_owned();
    assert_eq!(said.trim(), "the seed demo is there already");
}
