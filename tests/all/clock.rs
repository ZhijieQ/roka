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

async fn one_of(admin: &Client, name: &str) -> Value {
    let all = admin.get("/api/rounds").await.ok()["data"].clone();
    let all = all.as_array().unwrap().clone();
    all.into_iter().find(|one| one["name"] == name).unwrap()
}

#[tokio::test]
async fn it_is_done_when_a_person_says_and_not_when_the_program_does() {
    let (app, done) = start().await;
    let admin = app.admin().await;
    let clean = |does: &str| format!("/api/rounds/shop.clean/{does}");
    let to = |mut when: Value| {
        when["why"] = json!("the nights are for the backup");
        when
    };
    let evening = json!({"how": "daily", "time": "20:00:00"});
    let moved = admin.post(&clean("set-when"), to(evening.clone())).await;
    moved.ok();
    let one = one_of(admin, "shop.clean").await;
    assert_eq!(one["next"], "2027-01-04T20:00:00Z", "tonight already");
    assert_eq!(one["time"], "20:00:00");
    assert_eq!(one["usual"], json!({"how": "daily", "time": "03:00:00"}));
    app.later(SignedDuration::from_hours(12));
    app.rounds().await;
    assert_eq!(days(&done.cleaned), ["04"]);
    app.later(SignedDuration::from_hours(12));
    app.rounds().await;
    assert!(
        days(&done.cleaned).is_empty(),
        "not at three, as the program has it"
    );
    let admin = app.admin().await;
    let weekly = to(json!({"how": "weekly", "time": "06:30", "day": 5}));
    admin.post(&clean("set-when"), weekly).await.ok();
    let one = one_of(admin, "shop.clean").await;
    assert_eq!(one["next"], "2027-01-08T06:30:00Z", "{one}");
    let why = json!({"why": "as it was"});
    admin.post(&clean("usual-when"), why).await.ok();
    let one = one_of(admin, "shop.clean").await;
    assert_eq!(
        (&one["usual"], &one["time"]),
        (&json!(null), &json!("03:00:00"))
    );
    assert_eq!(one["next"], "2027-01-06T03:00:00Z");
    let said: Vec<Value> = app
        .sql(
            "SELECT detail FROM roka.audit WHERE action = 'rounds.set_when' ORDER BY at LIMIT 1",
            &[],
        )
        .await;
    assert_eq!(said[0]["round"], "shop.clean", "{said:?}");
    assert_eq!(said[0]["became"], evening);
    let ann = app.person("ann").await;
    let refused = ann.post(&clean("set-when"), to(evening)).await;
    refused.refused(403, "not_allowed");
}

#[tokio::test]
async fn at_other_times_each_day_is_still_done_once() {
    let (app, done) = start().await;
    let set = "/api/rounds/shop.takings/set-when";
    let at = |time: &str| json!({"how": "daily", "time": time, "why": "the till closes later"});
    app.later(DAY);
    app.rounds().await;
    assert_eq!(days(&done.takings), ["05"]);
    // It is nine on the fifth, whose takings are done: the evening is not another time for them.
    let admin = app.admin().await;
    admin.post(set, at("22:00")).await.ok();
    let next = one_of(admin, "shop.takings").await["next"].clone();
    assert_eq!(next, "2027-01-06T22:00:00Z");
    app.later(DAY);
    app.rounds().await;
    assert!(days(&done.takings).is_empty());
    // It is nine on the sixth, which was to be done tonight: one is over, so it is done now, and not passed over.
    let admin = app.admin().await;
    admin.post(set, at("01:00")).await.ok();
    app.rounds().await;
    assert_eq!(days(&done.takings), ["06"]);
    app.later(DAY);
    app.rounds().await;
    assert_eq!(days(&done.takings), ["07"]);
}

#[tokio::test]
async fn it_cannot_be_done_at_times_that_do_not_fit_it() {
    let (app, _) = start().await;
    let admin = app.admin().await;
    let wrong = async |name: &str, mut when: Value| {
        when["why"] = json!("a try");
        let set = format!("/api/rounds/{name}/set-when");
        let no = admin.post(&set, when).await;
        assert_eq!(no.status, 422, "{}", no.body);
        assert_eq!(no.body["code"], "input_invalid");
        let at = |one: &Value| format!("{} {}", one["field"], one["code"]).replace('"', "");
        let all = no.body["faults"].as_array().unwrap().iter().map(at);
        all.collect::<Vec<_>>()
    };
    let every = |seconds: i64| json!({"how": "every", "seconds": seconds});
    let weekly = json!({"how": "weekly", "time": "03:00", "day": 1});
    // Each day has its takings.
    assert_eq!(wrong("shop.takings", weekly.clone()).await, ["how invalid"]);
    assert_eq!(wrong("shop.clean", every(600)).await, ["how invalid"]);
    assert_eq!(wrong("roka.prune", weekly).await, ["how invalid"]);
    assert_eq!(wrong("roka.prune", every(59)).await, ["seconds too_small"]);
    assert_eq!(
        wrong("roka.prune", every(86_401)).await,
        ["seconds too_large"]
    );
    // Others wait for what these do.
    assert_eq!(
        wrong("tasks.batches", every(301)).await,
        ["seconds too_large"]
    );
    let day = json!({"how": "monthly", "time": "03:00", "day": 32});
    assert_eq!(wrong("shop.clean", day).await, ["day too_large"]);
    let none = json!({"how": "weekly", "seconds": 5});
    assert_eq!(
        wrong("shop.clean", none).await,
        ["seconds unknown", "time required", "day required"]
    );
    let one = one_of(admin, "roka.prune").await;
    assert_eq!(
        (&one["shortest"], &one["longest"]),
        (&json!(60), &json!(86_400))
    );
    let set = "/api/rounds/roka.prune/set-when";
    let twice = json!({"how": "every", "seconds": 1800, "why": "a try"});
    admin.post(set, twice).await.ok();
    assert_eq!(one_of(admin, "roka.prune").await["seconds"], 1800);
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
