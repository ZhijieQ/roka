//! What is done by the clock: for which of its times, what was missed, and what the people who run the system do with it.

use std::sync::{Arc, Mutex};

use jiff::civil::time;
use roka::prelude::*;
use roka_testing::{Client, SignedDuration, TestApp, json};

/// The days each was done for, and one that goes wrong.
#[derive(Default)]
struct Done {
    takings: Mutex<Vec<String>>,
    cleaned: Mutex<Vec<String>>,
    wrong: Mutex<Option<String>>,
}

async fn takings(due: Due) -> Result<()> {
    let (done, day) = (due.shared::<Done>()?, due.day().to_string());
    if done.wrong.lock().unwrap().as_ref() == Some(&day) {
        return Err(std::io::Error::other("the till is open").into());
    }
    done.takings.lock().unwrap().push(day);
    Ok(())
}

async fn clean(due: Due) -> Result<()> {
    // What it changes stands in the audit under its name, which it does not say again.
    due.transaction(|tx| async move {
        tx.note("day", "seen");
        Ok(())
    })
    .await?;
    let done = due.shared::<Done>()?;
    done.cleaned.lock().unwrap().push(due.day().to_string());
    Ok(())
}

async fn start() -> (TestApp, Arc<Done>) {
    let three = When::Daily(time(3, 0, 0, 0));
    let module = Module::new("shop")
        .round(Round::at(three, "shop.takings", takings).each_missed(5))
        .round(Round::at(three, "shop.clean", clean));
    let app = App::new("clock", "0.1.0")
        .module(module)
        .share(Done::default());
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    app.rounds().await; // known from here on: it is Monday 2027-01-04, nine o'clock
    let done = app.context().shared().unwrap();
    (app, done)
}

fn days(done: &Mutex<Vec<String>>) -> Vec<String> {
    std::mem::take(&mut *done.lock().unwrap())
        .into_iter()
        .map(|day| day.replace("2027-01-", ""))
        .collect()
}

const DAY: SignedDuration = SignedDuration::from_hours(24);

#[tokio::test]
async fn what_belongs_to_its_day_is_done_for_each_that_was_missed_the_rest_once() {
    let (app, done) = start().await;
    app.later(DAY * 3);
    app.rounds().await;
    assert_eq!(days(&done.takings), ["05", "06", "07"]);
    assert_eq!(days(&done.cleaned), ["07"]);
    let said: Vec<String> = app
        .sql(
            "SELECT cause FROM roka.audit WHERE action = 'shop.clean'",
            &[],
        )
        .await;
    assert_eq!(said, ["shop.clean"]);
    // Down for longer than it says it makes up for: the last five.
    app.later(DAY * 8);
    app.rounds().await;
    assert_eq!(days(&done.takings), ["11", "12", "13", "14", "15"]);
    assert_eq!(days(&done.cleaned), ["15"]);
}

#[tokio::test]
async fn a_day_that_goes_wrong_is_not_passed_over_until_somebody_says_so() {
    let (app, done) = start().await;
    *done.wrong.lock().unwrap() = Some("2027-01-06".to_owned());
    app.later(DAY * 3);
    app.rounds().await;
    assert_eq!(days(&done.takings), ["05"], "the next waits for this one");
    let admin = app.admin().await;
    let seen = async |admin: &Client| {
        let all = admin.get("/api/rounds").await.ok()["data"].clone();
        let all = all.as_array().unwrap().clone();
        let one = all.into_iter().find(|one| one["name"] == "shop.takings");
        one.unwrap()
    };
    let one = seen(admin).await;
    assert_eq!(one["due"], "2027-01-06T03:00:00Z", "{one}");
    assert_eq!(
        (&one["how"], &one["time"]),
        (&json!("daily"), &json!("03:00:00"))
    );
    assert_eq!(
        (&one["tries"], &one["failed"]),
        (&json!(1), &json!("the till is open"))
    );
    // However often it is tried, each of the later days as well.
    app.later(DAY * 2);
    app.rounds().await;
    assert!(days(&done.takings).is_empty());
    let why = || json!({"why": "the till of that day is lost"});
    let of = |does: &str| format!("/api/rounds/shop.takings/{does}");
    let admin = app.admin().await;
    admin.post(&of("skip"), why()).await.ok();
    app.rounds().await;
    assert_eq!(days(&done.takings), ["07", "08", "09"]);
    let refused = admin.post(&of("skip"), why()).await;
    refused.refused(422, "round_not_due");
    let one = seen(admin).await;
    assert_eq!((&one["tries"], &one["failed"]), (&json!(0), &json!(null)));
    assert_eq!(one["due"], "2027-01-10T03:00:00Z");
}

#[tokio::test]
async fn it_waits_when_somebody_says_so_and_is_done_at_once_when_asked() {
    let (app, done) = start().await;
    let admin = app.admin().await;
    let of = |does: &str| format!("/api/rounds/shop.clean/{does}");
    let why = |why: &str| json!({ "why": why });
    admin.post(&of("now"), why("a look")).await.ok();
    app.rounds().await;
    assert_eq!(days(&done.cleaned), ["04"], "for now, though it is not due");
    admin.post(&of("pause"), why("the disk is full")).await.ok();
    app.later(DAY * 2);
    app.rounds().await;
    assert!(days(&done.cleaned).is_empty());
    let late = app.program.unattended().await.unwrap();
    assert!(late.iter().all(|one| one.what != "rounds"), "{late:?}");
    let admin = app.admin().await;
    let refused = admin.post(&of("now"), why("a look")).await;
    refused.refused(422, "round_paused");
    let seen = admin.get("/api/rounds").await.ok()["data"].clone();
    let one = seen
        .as_array()
        .unwrap()
        .iter()
        .find(|one| one["name"] == "shop.clean");
    assert_eq!(one.unwrap()["paused_why"], "the disk is full");
    admin.post(&of("resume"), why("there is room")).await.ok();
    app.rounds().await;
    assert_eq!(days(&done.cleaned), ["06"]);
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/rounds").await.refused(403, "not_allowed");
    admin
        .post("/api/rounds/shop.none/now", why("a look"))
        .await
        .refused(404, "not_found");
}

/// Whoever is signed in stays so while a test turns the clock by days, unless it says that nobody was there.
#[tokio::test]
async fn who_is_signed_in_stays_so_while_the_clock_is_turned() {
    let app = TestApp::start(App::new("days", "0.1.0"), &[]).await;
    let ann = app.person("ann").await;
    app.later(SignedDuration::from_hours(24 * 30));
    ann.get("/api/me").await.ok();
    // The administrator, who has to have shown lately that it is he, is not in the way of what a test sets up.
    let bob = app.person("bob").await;
    let auditor = json!({"name": "auditor", "title": "Auditor", "permissions": ["audit.read"]});
    app.admin().await.post("/api/roles", auditor).await.ok();
    app.grant(&bob.account().await, "auditor", None).await;
    app.away(SignedDuration::from_hours(13));
    assert_eq!(ann.get("/api/me").await.status, 401);
}

#[tokio::test]
async fn what_day_it_is_goes_by_the_clock_of_the_system() {
    let days = |zone: &'static str| async move {
        let settings = [("APP_TIME_ZONE", zone)];
        let app = TestApp::start(App::new("days", "0.1.0"), &settings).await;
        app.later(SignedDuration::from_hours(8));
        let (system, looks) = (Caller::system("a test"), Action::new("test.look"));
        let db = Reader::begin(app.context(), system, looks).await.unwrap();
        db.today().to_string()
    };
    assert_eq!(days("Europe/Berlin").await, "2027-01-04");
    assert_eq!(days("Asia/Shanghai").await, "2027-01-05");
}
