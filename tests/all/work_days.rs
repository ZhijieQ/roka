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

#[derive(Deserialize, Schema)]
struct Hours {
    from: Timestamp,
    hours: i64,
    site: Option<uuid::Uuid>,
}

/// So many hours of work after a moment.
async fn worked(db: Reader, Query(ask): Query<Hours>) -> Result<Json<Timestamp>> {
    let at = ask.site.map(|id| SITE.at(id));
    let long = SignedDuration::from_hours(ask.hours);
    Ok(Json(db.working_hours_after(ask.from, long, at).await?))
}

/// How long somebody is given, for the whole firm.
const GIVEN: Setting<i32> = Setting::new("promises.given_days", "Working days given", || 1)
    .least(1)
    .for_all();

#[derive(Deserialize, Schema)]
struct Stay {
    first: Date,
    last: Date,
    from: Timestamp,
}

#[derive(Serialize, Schema)]
struct Reckoned {
    days: u32,
    until: Timestamp,
}

async fn stay(db: Reader, Query(ask): Query<Stay>) -> Result<Json<Reckoned>> {
    let given = Length::WorkingDaysSet(&GIVEN, None);
    Ok(Json(Reckoned {
        days: db.calendar(None).await?.days(ask.first, ask.last),
        until: given.after(&db, ask.from).await?,
    }))
}

const SITE: Place = Place::new("site");

fn app() -> App {
    let promises = Module::new("promises").place(SITE);
    // Two sites are named after where they are; a third says nothing of its clock.
    let promises = promises.place_zone(
        SITE,
        "SELECT CASE $1 WHEN '00000000-0000-0000-0000-000000000001' THEN 'Asia/Tokyo' WHEN '00000000-0000-0000-0000-000000000002' THEN 'Europe/Berlin' END",
    );
    App::new("days", "0.1.0").module(promises.setting(&GIVEN).routes([
        get("/api/stay", SIGNED_IN, stay),
        get("/api/due", SIGNED_IN, due),
        get("/api/worked", SIGNED_IN, worked),
    ]))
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

#[tokio::test]
async fn how_many_days_are_given_is_set_for_the_whole_firm_and_for_no_place() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    // From a Friday to the Tuesday after it, both with them; asked on that Friday.
    let ask = "/api/stay?first=2027-01-08&last=2027-01-12&from=2027-01-08T09:00:00Z";
    let monday = json!({"days": 3, "until": "2027-01-11T09:00:00Z"});
    assert_eq!(admin.get(ask).await.ok(), monday);
    let set = "/api/settings/promises.given_days";
    admin.put(set, json!({"value": 2})).await.ok();
    assert_eq!(admin.get(ask).await.ok()["until"], "2027-01-12T09:00:00Z");
    let there = format!("{set}?place_kind=site&place_id={}", uuid::Uuid::new_v4());
    let no = admin.put(&there, json!({"value": 3})).await;
    no.refused(422, "setting_is_for_all");
    let all = admin.get("/api/settings").await.ok();
    let mut all = all.as_array().unwrap().iter();
    let it = all.find(|one| one["name"] == GIVEN.name).unwrap();
    assert_eq!(it["in_places"], false);
}

#[tokio::test]
async fn hours_go_by_the_clock_and_the_calendar_of_each_place() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    let [tokyo, berlin, other] = [1, 2, 3].map(uuid::Uuid::from_u128);
    let worked = async |hours: i64, site: Option<uuid::Uuid>| {
        let at = site.map(|id| format!("&site={id}")).unwrap_or_default();
        // Friday, one hour before six in Berlin, long after it in Tokyo.
        let path = format!("/api/worked?from=2027-01-08T16:00:00Z&hours={hours}{at}");
        admin.get(&path).await.ok()
    };
    assert_eq!(worked(3, None).await, "2027-01-11T10:00:00Z");
    assert_eq!(worked(3, Some(other)).await, "2027-01-11T10:00:00Z");
    assert_eq!(worked(3, Some(berlin)).await, "2027-01-11T10:00:00Z");
    assert_eq!(worked(3, Some(tokyo)).await, "2027-01-11T03:00:00Z");
    // Berlin rests at noon; nobody else does.
    let there = format!("place_kind=site&place_id={berlin}");
    let hours = json!([{"from": "09:00", "to": "12:00"}, {"from": "13:00", "to": "18:00"}]);
    admin
        .put(
            &format!("/api/settings/work_days.hours?{there}"),
            json!({"value": hours}),
        )
        .await
        .ok();
    assert_eq!(worked(5, Some(berlin)).await, "2027-01-11T13:00:00Z");
    assert_eq!(worked(5, None).await, "2027-01-11T12:00:00Z");
    // Half a Monday for all, and none of it in Tokyo, which has that very day off.
    let monday = "/api/work-days/2027-01-11";
    let half = json!({"working": true, "hours": [{"from": "09:00", "to": "11:00"}]});
    admin.put(monday, half).await.ok();
    let off = json!({"working": false});
    let site = format!("{monday}?place_kind=site&place_id={tokyo}");
    admin.put(&site, off).await.ok();
    assert_eq!(worked(5, None).await, "2027-01-12T10:00:00Z");
    assert_eq!(worked(3, Some(tokyo)).await, "2027-01-12T03:00:00Z");
    let filled = admin
        .get(&format!(
            "/api/work-days?from=2027-01-11&to=2027-01-11&{there}"
        ))
        .await
        .ok();
    assert_eq!(filled["zone"], "Europe/Berlin");
    assert_eq!(filled["hours"].as_array().unwrap().len(), 2);
    assert_eq!(
        filled["days"],
        json!([{"day": "2027-01-11", "working": true, "here": false, "hours": [{"from": "09:00:00", "to": "11:00:00"}]}])
    );
    // What is no stretch is refused: a day off with hours, and one that has no length.
    for wrong in [
        json!({"working": false, "hours": [{"from": "09:00", "to": "11:00"}]}),
        json!({"working": true, "hours": []}),
        json!({"working": true, "hours": [{"from": "09:00", "to": "09:00"}]}),
    ] {
        admin.put(monday, wrong).await.refused(422, "hours_invalid");
    }
    for wrong in [
        json!([]),
        json!([{"from": "09:00", "to": "11:00", "days": ["friday"]}]),
    ] {
        admin
            .put("/api/settings/work_days.hours", json!({"value": wrong}))
            .await
            .refused(422, "setting_does_not_fit");
    }
}

/// A night's work that ends within the hour the clocks have twice ends the second time: it is as long as was worked.
#[tokio::test]
async fn a_night_that_ends_in_the_hour_that_comes_twice_ends_the_second_time() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    let berlin = uuid::Uuid::from_u128(2);
    let there = format!("place_kind=site&place_id={berlin}");
    let hours = json!({"value": [{"from": "00:00", "to": "02:30"}]});
    let set = format!("/api/settings/work_days.hours?{there}");
    admin.put(&set, hours).await.ok();
    let sunday = format!("/api/work-days/2027-10-31?{there}");
    admin.put(&sunday, json!({"working": true})).await.ok();
    // From midnight until the second half past two there are three hours and a half.
    let three = format!("/api/worked?from=2027-10-30T22:00:00Z&hours=3&site={berlin}");
    let at = admin.get(&three).await.ok();
    assert_eq!(at, "2027-10-31T01:00:00Z");
}
