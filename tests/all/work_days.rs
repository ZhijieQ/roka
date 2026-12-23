//! The calendar of working days: the week, the days the firm filled in, counted from the next request on in every instance; what
//! was written with a record before stays.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{Arc, Mutex};

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

#[derive(Deserialize, Schema)]
struct From {
    from: Date,
    n: u32,
    site: Option<uuid::Uuid>,
}

#[derive(Serialize, Schema)]
struct Promised {
    due: Date,
    working: bool,
}

async fn due(db: Reader, Query(from): Query<From>) -> Result<Json<Promised>> {
    let at = from.site.map(|id| SITE.at(id));
    let due = db.working_days_after(from.from, from.n, at).await?;
    let working = db.is_working(from.from, at).await?;
    Ok(Json(Promised { due, working }))
}

const SITE: Place = Place::new("site");

fn app() -> App {
    let promises = Module::new("promises").place(SITE);
    App::new("days", "0.1.0").module(promises.routes([get("/api/due", SIGNED_IN, due)]))
}

/// The moments the reminder of the working days went out.
#[derive(Default)]
struct Reminded(Mutex<Vec<String>>);

fn reminds() -> App {
    let nine = When::WorkingDays(jiff::civil::time(9, 0, 0, 0));
    app()
        .share(Reminded::default())
        .module(Module::new("reminders").round(Round::at(
            nine,
            "reminders.send",
            async |due: Due| {
                let reminded: Arc<Reminded> = due.shared()?;
                reminded.0.lock().unwrap().push(due.at().to_string());
                Ok(())
            },
        )))
}

#[tokio::test]
async fn what_is_done_on_working_days_waits_over_a_weekend_and_a_day_off() {
    let app = TestApp::start(reminds(), &[]).await;
    // It is Monday 2027-01-04, nine o'clock: next due on Tuesday.
    app.rounds().await;
    app.admin()
        .await
        .put("/api/work-days/2027-01-06", json!({"working": false}))
        .await
        .ok();
    app.admin()
        .await
        .put("/api/work-days/2027-01-09", json!({"working": true}))
        .await
        .ok();
    for _ in 0..8 {
        app.later(roka_testing::SignedDuration::from_hours(24));
        app.rounds().await;
        app.work().await;
    }
    let reminded: Arc<Reminded> = app.context().shared().unwrap();
    // Not on Wednesday, which is off, but on the Saturday that is worked, and not on the Sunday after it.
    let days = ["05", "07", "08", "09", "11", "12"].map(|d| format!("2027-01-{d}T09:00:00Z"));
    assert_eq!(*reminded.0.lock().unwrap(), days);
}

async fn asked(who: &Client, from: &str, n: u32) -> Value {
    who.get(&format!("/api/due?from={from}&n={n}")).await.ok()
}

#[tokio::test]
async fn a_day_off_is_skipped_a_weekend_worked_counts_and_both_instances_know_at_once() {
    let first = TestApp::start(app(), &[]).await;
    let second = first.again(app(), &[]).await;
    let one = first.admin().await;
    let two = &second
        .anyone()
        .signed_in("admin@example.test", roka_testing::PASSWORD)
        .await;
    // Monday 2027-01-04: two working days on is Wednesday; from Friday, the Tuesday after.
    assert_eq!(asked(one, "2027-01-04", 2).await["due"], "2027-01-06");
    assert_eq!(asked(two, "2027-01-08", 2).await["due"], "2027-01-12");
    let admin = one;
    admin
        .put("/api/work-days/2027-01-05", json!({"working": false}))
        .await
        .ok();
    admin
        .put("/api/work-days/2027-01-09", json!({"working": true}))
        .await
        .ok();
    // The other instance hears of it a moment later.
    second.hears(&first).await;
    assert_eq!(asked(two, "2027-01-04", 2).await["due"], "2027-01-07");
    let saturday = asked(two, "2027-01-09", 0).await;
    assert_eq!(saturday["working"], true);
    assert_eq!(asked(one, "2027-01-08", 1).await["due"], "2027-01-09");
    let filled = admin
        .get("/api/work-days?from=2027-01-01&to=2027-01-31")
        .await
        .ok();
    assert_eq!(
        filled["days"],
        json!([
            {"day": "2027-01-05", "working": false, "here": true},
            {"day": "2027-01-09", "working": true, "here": true}
        ])
    );
    // Taken back, the week counts again; one that was never filled in is not there to take back.
    admin.delete("/api/work-days/2027-01-05").await.ok();
    second.hears(&first).await;
    assert_eq!(asked(two, "2027-01-04", 2).await["due"], "2027-01-06");
    admin
        .delete("/api/work-days/2027-01-05")
        .await
        .refused(404, "not_found");
    // Only who may fills it in; anybody signed in sees it.
    let ann = first.person("ann").await;
    ann.put("/api/work-days/2027-01-06", json!({"working": false}))
        .await
        .refused(403, "not_allowed");
    ann.get("/api/work-days?from=2027-01-01&to=2027-01-31")
        .await
        .ok();
    admin
        .get("/api/work-days?from=2027-01-31&to=2027-01-01")
        .await
        .refused(422, "range_invalid");
}

#[tokio::test]
async fn a_place_has_its_own_week_and_its_own_days_beside_those_of_all() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    let site = uuid::Uuid::new_v4();
    let there = format!("place_kind=site&place_id={site}");
    let due = async |from: &str, n: u32| {
        let all = asked(admin, from, n).await["due"].clone();
        let path = format!("/api/due?from={from}&n={n}&site={site}");
        let here = admin.get(&path).await.ok()["due"].clone();
        (all, here)
    };
    let (friday, sunday, monday) = ("2027-01-08", "2027-01-10", "2027-01-11");
    // Without a calendar of its own, it has that of all.
    assert_eq!(due("2027-01-07", 1).await, (json!(friday), json!(friday)));
    // It rests on Friday and Saturday, and works on Sunday.
    let week = json!(["sunday", "monday", "tuesday", "wednesday", "thursday"]);
    let own = json!({"value": week});
    admin
        .put(&format!("/api/settings/work_days.week?{there}"), own)
        .await
        .ok();
    assert_eq!(due("2027-01-07", 1).await, (json!(friday), json!(sunday)));
    // A day off for all is one there too, but where it has filled in that very day itself.
    let off = json!({"working": false});
    let sundays = "/api/work-days/2027-01-10";
    admin.put(sundays, off.clone()).await.ok();
    assert_eq!(due("2027-01-07", 1).await, (json!(friday), json!(monday)));
    let worked = json!({"working": true});
    admin.put(&format!("{sundays}?{there}"), worked).await.ok();
    assert_eq!(due("2027-01-07", 1).await, (json!(friday), json!(sunday)));
    let filled = admin
        .get(&format!(
            "/api/work-days?from=2027-01-01&to=2027-01-31&{there}"
        ))
        .await
        .ok();
    assert_eq!(filled["week"], week);
    let day = json!([{"day": sunday, "working": true, "here": true}]);
    assert_eq!(filled["days"], day);
    // Whoever fills in the days of one place does it there alone.
    let ann = app.person("ann").await;
    let may = json!({"name": "calendar", "title": "Calendar", "permissions": ["work_days.manage"]});
    admin.post("/api/roles", may).await.ok();
    let id = site.to_string();
    let who = ann.account().await;
    app.grant(&who, "calendar", Some(("site", &id))).await;
    ann.put(&format!("/api/work-days/{monday}?{there}"), off.clone())
        .await
        .ok();
    ann.put(&format!("/api/work-days/{monday}"), off)
        .await
        .refused(403, "not_allowed");
    admin
        .put(
            &format!("/api/work-days/{monday}?place_kind=moon&place_id={site}"),
            json!({"working": false}),
        )
        .await
        .refused(422, "place_unknown");
}
