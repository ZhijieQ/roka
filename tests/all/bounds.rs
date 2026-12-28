//! A system that as a whole may only be looked at for a time, and has a module that is closed.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::BoxFuture;
use roka::{
    core::{BOUNDS_CHANGED, BoundedBy, Bounds, Context, GoesBy, Topic, Within},
    prelude::*,
};
use roka_testing::{Answer, SignedDuration, TestApp, json};

#[derive(Clone, Default)]
struct Set(Arc<Mutex<Within>>);

impl Set {
    fn to(&self, only_looked_at: bool, closed: &[&str]) {
        *self.0.lock().unwrap() = Within {
            only_looked_at,
            closed: closed.iter().map(|one| (*one).to_owned()).collect(),
        };
    }
}

impl Bounds for Set {
    fn now<'a>(&'a self, _: &'a Context, _: GoesBy<'a>) -> BoxFuture<'a, Result<Arc<Within>>> {
        let now = Arc::new(self.0.lock().unwrap().clone());
        Box::pin(async move { Ok(now) })
    }
}

async fn looks(_: Reader) -> Result<Json<i32>> {
    Ok(Json(1))
}
async fn does(_: Tx) -> Result<()> {
    Ok(())
}

/// Which rounds were done.
#[derive(Default)]
struct Done(Mutex<Vec<&'static str>>);

impl Done {
    fn all(&self) -> Vec<&'static str> {
        let mut all = std::mem::take(&mut *self.0.lock().unwrap());
        all.sort_unstable();
        all
    }
}

fn round(name: &'static str) -> Round {
    Round::every(Duration::from_hours(1), name, move |due| async move {
        due.shared::<Done>()?.0.lock().unwrap().push(name);
        Ok(())
    })
}

fn plain(at: &str) -> axum::Router {
    let answers = axum::routing::get(async || "seen").post(async || "done");
    axum::Router::new().route(at, answers)
}

async fn start() -> (TestApp, Set) {
    let set = Set::default();
    let desk = Module::new("desk")
        .routes([
            get("/api/desk", SIGNED_IN, looks),
            post("/api/desk", SIGNED_IN, does).repeatable("nothing is kept"),
            post("/api/desk/out", SIGNED_IN, does)
                .repeatable("nothing is kept")
                .always("it is given out at any time"),
        ])
        .axum(SIGNED_IN, plain("/api/desk/plain"))
        .axum_always(SIGNED_IN, plain("/api/desk/gate"), "people come in")
        .round(round("desk.ordinary"))
        .round(round("desk.always").always("it says how it stands"));
    let shed = Module::new("shed")
        .routes([
            get("/api/shed", SIGNED_IN, looks),
            post("/api/shed", SIGNED_IN, does)
                .repeatable("nothing is kept")
                .always("it is given out at any time"),
        ])
        .glance(Glance::new("shed.one", SIGNED_IN, async |_| Ok(1)))
        .round(round("shed.other").always("it says how it stands"));
    let shed = shed.looks_out(Lookout::new("shed.roof", &[], async |_| {
        Ok(Found::Well(None))
    }));
    let app = App::new("bounds", "0.1.0")
        .words(r#"{"shed.roof": {"en": "The roof of the shed", "zh": "棚顶"}}"#)
        .share(BoundedBy(Box::new(set.clone())))
        .share(Done::default())
        .module(desk)
        .module(shed);
    (TestApp::start(app, &[]).await, set)
}

fn refused(answer: &Answer, reason: &str) {
    answer.refused(403, "not_allowed");
    assert_eq!(answer.body["reason"], reason);
}

#[tokio::test]
async fn what_alters_something_is_refused_unless_it_says_that_it_goes_on() {
    let (app, set) = start().await;
    let ann = app.person("ann").await;
    ann.post("/api/desk", json!({})).await.ok();

    set.to(true, &[]);
    ann.get("/api/desk").await.ok();
    assert_eq!(ann.bytes("/api/desk/plain").await.0, 200);
    refused(&ann.post("/api/desk", json!({})).await, "nothing_new");
    refused(&ann.post("/api/desk/plain", json!({})).await, "nothing_new");
    ann.post("/api/desk/out", json!({})).await.ok();
    assert_eq!(ann.post("/api/desk/gate", json!({})).await.status, 200);
    ann.put("/api/me/language", json!({"language": "en"}))
        .await
        .ok();
    let mine = ann.get("/api/me/permissions").await.ok();
    assert_eq!(mine["only_looked_at"], true);
    let to = json!({"simulated": true});
    let switch = app.admin().await.put("/api/outside/mail", to).await;
    switch.refused(422, "not_switchable");

    set.to(false, &[]);
    ann.post("/api/desk", json!({})).await.ok();
}

#[tokio::test]
async fn nobody_comes_into_a_closed_module() {
    let (app, set) = start().await;
    let ann = app.person("ann").await;
    set.to(false, &["shed"]);
    refused(&ann.get("/api/shed").await, "not_opened");
    refused(&ann.post("/api/shed", json!({})).await, "not_opened");
    ann.post("/api/desk", json!({})).await.ok();
    let glances = ann.get("/api/glances?names=shed.one").await.ok();
    assert_eq!(glances["glances"]["shed.one"]["code"], "not_allowed");
    let mine = ann.get("/api/me/permissions").await.ok();
    assert_eq!(mine["closed"], json!(["shed"]));
}

#[tokio::test]
async fn an_open_page_is_told_at_once() {
    let (app, set) = start().await;
    let ann = app.person("ann").await;
    let mut mine = ann.live("/api/me/permissions").await;
    let soon = Duration::from_secs(5);
    assert_eq!(mine.next(soon).await.unwrap()["only_looked_at"], false);
    set.to(true, &[]);
    app.context().events.tell([Topic::new(BOUNDS_CHANGED)]);
    assert_eq!(mine.next(soon).await.unwrap()["only_looked_at"], true);
}

#[tokio::test]
async fn what_is_done_by_the_clock_rests_and_makes_up() {
    let (app, set) = start().await;
    let done = app.context().shared::<Done>().unwrap();
    app.rounds().await;
    assert_eq!(done.all(), ["desk.always", "desk.ordinary", "shed.other"]);

    set.to(true, &["shed"]);
    app.later(SignedDuration::from_hours(5));
    app.rounds().await;
    assert_eq!(done.all(), ["desk.always"]);
    let rounds = app.admin().await.get("/api/rounds").await.ok()["data"].clone();
    let rests = |name: &str| {
        let all = rounds.as_array().unwrap();
        all.iter().find(|one| one["name"] == name).unwrap()["rests"] == true
    };
    assert!(rests("desk.ordinary") && rests("shed.other") && !rests("desk.always"));
    let now = json!({"why": "to see it"});
    let now = app
        .admin()
        .await
        .post("/api/rounds/desk.ordinary/now", now)
        .await;
    now.refused(422, "round_rests");

    set.to(false, &[]);
    app.rounds().await;
    assert_eq!(done.all(), ["desk.ordinary", "shed.other"]);
}

#[tokio::test]
async fn the_system_goes_on_watching_itself_and_is_kept_in_order() {
    let (app, set) = start().await;
    let admin = app.admin().await;
    let watched = async || {
        app.later(SignedDuration::from_mins(1));
        app.program.run_round("watch.look").await.unwrap();
        let seen = admin.get("/api/watch").await.ok();
        assert_eq!(seen["looked_at"], app.now().to_string());
        let all = seen["things"].as_array().unwrap();
        all.iter().any(|one| one["name"] == "shed.roof")
    };
    assert!(watched().await);

    set.to(true, &["shed"]);
    assert!(!watched().await, "of a closed module nothing is told");
    let days = "/api/settings/watch.disk_days";
    admin.put(days, json!({"value": 3})).await.ok();
    admin.delete(days).await.ok();
    let other = "/api/settings/audit.warm_after_days";
    let known = admin.get("/api/settings").await.ok();
    let known = known.as_array().unwrap();
    let always =
        |name: &str| known.iter().find(|one| one["name"] == name).unwrap()["always"] == true;
    assert!(always("watch.disk_days") && !always("audit.warm_after_days"));
    refused(
        &admin.put(other, json!({"value": 400})).await,
        "nothing_new",
    );
    refused(&admin.delete(other).await, "nothing_new");
    let seldom = json!({"how": "every", "seconds": 7200, "why": "it is busy"});
    let at = "/api/rounds/roka.prune/set-when";
    admin.post(at, seldom).await.ok();

    set.to(false, &[]);
    assert!(watched().await);
    admin.put(other, json!({"value": 400})).await.ok();
}
