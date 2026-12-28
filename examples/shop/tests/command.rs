//! The commands of a system, by the program itself as whoever runs it calls it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test stops where something is not as it should be"
)]

use std::process::{Command, Output};

use roka::core::{Said, Topic};
use roka_testing::TestApp;

fn shop(app: &TestApp, words: &[&str]) -> Output {
    let settings = app.settings().iter();
    // The clock of the test, and how much it may ask for, are its own.
    let settings = settings.filter(|(name, _)| !name.starts_with("APP_CLOCK"));
    let mut shop = Command::new(std::env::var_os("CARGO_BIN_EXE_shop").unwrap());
    // Where the tests have their PostgreSQL is no setting of the program, which refuses a name it does not know.
    shop.args(words)
        .env_remove("APP_TEST_DATABASE_URL")
        .envs(settings.cloned())
        .output()
        .expect("the shop does not run")
}

#[tokio::test]
async fn a_new_database_is_filled_by_the_command() {
    let app = TestApp::start(shop::app(), &[("APP_SYSTEM", "develop")]).await;
    let mut heard = app.context().events.listen();
    let filled = shop(&app, &["seed", "demo"]);
    // Whoever has the pages open hears of it, though the command has ended.
    let orders = std::collections::BTreeSet::from([Topic::new("order")]);
    let told = async {
        while !matches!(heard.recv().await.unwrap(), Said::Changed(of) if !of.is_disjoint(&orders))
        {
        }
    };
    let told = tokio::time::timeout(std::time::Duration::from_secs(5), told).await;
    told.expect("nobody is told of what a command did");
    let said = String::from_utf8_lossy(&filled.stdout).into_owned();
    let wrong = String::from_utf8_lossy(&filled.stderr).into_owned();
    assert!(filled.status.success(), "{said}{wrong}");
    let password = said.trim().rsplit(' ').next().unwrap();
    // Those who are made up sign in nowhere: whoever tries it is the administrator, and sits in their seats.
    let admin = app.anyone().signed_in("admin", password).await;
    let orders = admin.get("/api/orders?count=1").await.ok();
    assert_eq!(orders["total"], 24, "{orders}");

    let again = shop(&app, &["seed", "demo"]);
    let said = String::from_utf8_lossy(&again.stdout).into_owned();
    assert_eq!(said.trim(), "the seed demo is there already");

    let looked = shop(&app, &["check"]);
    let said = String::from_utf8_lossy(&looked.stdout).into_owned();
    assert!(
        said.contains("ok   APP_FILES answers: the folder "),
        "{said}"
    );
}

/// With nothing else set: whoever has a new account tries it before there is a system.
#[test]
fn a_place_for_files_is_tried_by_the_command_and_nothing_else_is_needed() {
    let folder = tempfile::tempdir().unwrap();
    let tried = |name: &str, at: &str| {
        let mut shop = Command::new(std::env::var_os("CARGO_BIN_EXE_shop").unwrap());
        let shop = shop.args(["files", "try", name]).env_clear();
        let done = shop.env("BACKUP_TO", at).output().unwrap();
        let all = [done.stdout, done.stderr].concat();
        (done.status.success(), String::from_utf8(all).unwrap())
    };
    let (went, said) = tried("BACKUP_TO", folder.path().to_str().unwrap());
    assert!(
        went && said.contains("ok   a large one is put in parts"),
        "{said}"
    );
    let mut left = folder.path().read_dir().unwrap();
    assert!(left.all(|one| one.unwrap().file_name() == ".coming"));
    let (went, said) = tried(
        "BACKUP_TO",
        "https://KEY:hunter2@cos.ap-guangzhou.myqcloud.com/shop-1250000000",
    );
    let right = "write https://KEY:SECRET@shop-1250000000.cos.ap-guangzhou.myqcloud.com";
    assert!(
        !went && said.contains(right) && !said.contains("hunter2"),
        "{said}"
    );
    let (went, said) = tried("ANOTHER", "/");
    assert!(!went && said.contains("ANOTHER is not set"), "{said}");
}

#[tokio::test]
async fn the_settings_are_read_before_anything_is_begun() {
    let app = TestApp::start(shop::app(), &[]).await;
    let fine = shop(&app, &["check", "--settings"]);
    let said = String::from_utf8_lossy(&fine.stdout).into_owned();
    assert!(fine.status.success(), "{said}");
    assert_eq!(said.trim(), "ok   the settings can be read");
    let app = app.settings().iter().cloned();
    let wrong = Command::new(std::env::var_os("CARGO_BIN_EXE_shop").unwrap())
        .args(["check", "--settings"])
        .env_remove("APP_TEST_DATABASE_URL")
        .envs(app.filter(|(name, _)| !name.starts_with("APP_CLOCK")))
        .env("APP_DRAIN", "soon")
        .output()
        .expect("the shop does not run");
    assert!(!wrong.status.success());
    let said = String::from_utf8_lossy(&wrong.stderr).into_owned();
    assert!(said.contains("APP_DRAIN"), "{said}");
}
