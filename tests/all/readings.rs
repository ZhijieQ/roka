//! Devices that report readings with keys of their own, and people who watch them come in.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka_testing::{Client, SignedDuration, TestApp, Value, json};

struct Site {
    id: String,
    sensors: Vec<String>,
}

async fn site(app: &TestApp, name: &str, sensors: usize) -> Site {
    let admin = app.admin().await;
    let id = admin.post("/api/sites", json!({"name": name})).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut all = Vec::new();
    for n in 0..sensors {
        let sensor = json!({"name": format!("sensor {n}"), "unit": "°C"});
        let made = admin
            .post(&format!("/api/sites/{id}/sensors"), sensor)
            .await
            .ok();
        all.push(made["id"].as_str().unwrap().to_owned());
    }
    Site { id, sensors: all }
}

/// A device of a site: a program account with a key, which reports there.
async fn device(app: &TestApp, site: &Site, name: &str) -> Client {
    let (device, account) = app.program(name).await;
    app.grant(&account.to_string(), "device", Some(("site", &site.id)))
        .await;
    device
}

fn readings(site: &Site, from: jiff::Timestamp, each: usize) -> Value {
    let mut all = Vec::new();
    for (s, sensor) in site.sensors.iter().enumerate() {
        for n in 0..each {
            let at = from + SignedDuration::from_secs(i64::try_from(n).unwrap());
            all.push(json!({"sensor_id": sensor, "at": at, "value": s as f64 + n as f64 / 10.0}));
        }
    }
    json!({"readings": all})
}

#[tokio::test]
async fn a_device_reports_many_at_once_and_the_same_again_changes_nothing() {
    let app = TestApp::start(readings::app(), &[]).await;
    let (north, south) = (site(&app, "North", 10).await, site(&app, "South", 1).await);
    let device = device(&app, &north, "gateway-north").await;
    let batch = readings(&north, app.now(), 500);
    let path = format!("/api/sites/{}/readings", north.id);
    // That sites were added is heard a moment later, and has the sites read once more: not with what is counted.
    app.hears(&app).await;
    let added = device.post(&path, batch.clone()).await.ok();
    assert_eq!(added["added"], 5000);
    // What is told of the first goes out a moment after it, in the background: not counted with the second.
    app.hears(&app).await;
    let before = app.trips();
    let again = device
        .send(roka_testing::Method::POST, &path, Some(batch), None)
        .await;
    assert_eq!(again.ok()["added"], 0);
    // Who is calling and what it holds; the check of the sensors with the beginning of the transaction; the two inserts, sent
    // together and so mostly waited for once (where the first is answered before the second goes out, twice); the commit.
    let trips = app.trips() - before;
    assert!((4..=5).contains(&trips), "{trips}");
    // Not for another site, nor with its sensors.
    let elsewhere = format!("/api/sites/{}/readings", south.id);
    device
        .post(&elsewhere, readings(&south, app.now(), 1))
        .await
        .refused(403, "not_allowed");
    device
        .post(&path, readings(&south, app.now(), 1))
        .await
        .refused(422, "sensor_unknown");
    // A key that was taken back opens nothing from the next request on.
    let keys = app
        .admin()
        .await
        .get(&format!(
            "/api/accounts/{}/keys",
            account_of(&app, "gateway-north").await
        ))
        .await
        .ok();
    let key = keys[0]["id"].as_str().unwrap().to_owned();
    app.admin()
        .await
        .delete(&format!("/api/keys/{key}"))
        .await
        .ok();
    device
        .post(&path, readings(&north, app.now(), 1))
        .await
        .refused(401, "not_signed_in");
}

async fn account_of(app: &TestApp, username: &str) -> String {
    let found = app
        .admin()
        .await
        .get(&format!("/api/accounts?search={username}"))
        .await
        .ok();
    found["data"][0]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_watcher_sees_the_latest_and_nobody_else_does() {
    let app = TestApp::start(readings::app(), &[]).await;
    let north = site(&app, "North", 2).await;
    let device = device(&app, &north, "gateway").await;
    let ann = app.person("ann").await;
    let bob = app.person("bob").await;
    app.grant(&ann.account().await, "watcher", Some(("site", &north.id)))
        .await;
    device
        .post(
            &format!("/api/sites/{}/readings", north.id),
            readings(&north, app.now(), 3),
        )
        .await
        .ok();
    let latest = ann
        .get(&format!("/api/sites/{}/latest", north.id))
        .await
        .ok();
    assert_eq!(latest.as_array().unwrap().len(), 2);
    assert_eq!(latest[0]["value"], 0.2);
    bob.get(&format!("/api/sites/{}/latest", north.id))
        .await
        .refused(403, "not_allowed");
    let sites = |who: &Client| {
        let who = who.clone();
        async move {
            who.get("/api/sites").await.ok()["data"]
                .as_array()
                .unwrap()
                .len()
        }
    };
    assert_eq!((sites(&ann).await, sites(&bob).await), (1, 0));
    let sensor = &north.sensors[1];
    let from = app.now() - SignedDuration::from_mins(1);
    let to = app.now() + SignedDuration::from_mins(1);
    let history = ann
        .get(&format!(
            "/api/sensors/{sensor}/readings?from={from}&to={to}"
        ))
        .await
        .ok();
    assert_eq!(history.as_array().unwrap().len(), 3);
    bob.get(&format!(
        "/api/sensors/{sensor}/readings?from={from}&to={to}"
    ))
    .await
    .refused(404, "not_found");
}

#[tokio::test]
async fn the_latest_comes_by_itself_and_stops_for_who_may_not_see_it() {
    let app = TestApp::start(readings::app(), &[]).await;
    let north = site(&app, "North", 1).await;
    let device = device(&app, &north, "gateway").await;
    let ann = app.person("ann").await;
    let ann_id = ann.account().await;
    app.grant(&ann_id, "watcher", Some(("site", &north.id)))
        .await;
    let mut live = ann.live(&format!("/api/sites/{}/latest", north.id)).await;
    let first = live.next(Duration::from_secs(5)).await.unwrap();
    assert!(first[0]["value"].is_null(), "{first}");
    device
        .post(
            &format!("/api/sites/{}/readings", north.id),
            readings(&north, app.now(), 1),
        )
        .await
        .ok();
    let next = live.next(Duration::from_secs(5)).await.unwrap();
    assert_eq!(next[0]["value"], 0.0);
    // Taken back: the next time it would be sent he is told that it ends.
    let grants = app
        .admin()
        .await
        .get(&format!("/api/grants?account={ann_id}"))
        .await
        .ok();
    let grant = grants["data"][0]["id"].as_str().unwrap().to_owned();
    app.admin()
        .await
        .delete(&format!("/api/grants/{grant}"))
        .await
        .ok();
    app.later(SignedDuration::from_secs(5));
    device
        .post(
            &format!("/api/sites/{}/readings", north.id),
            readings(&north, app.now(), 1),
        )
        .await
        .ok();
    let end = live.end(Duration::from_secs(5)).await.unwrap();
    assert_eq!(end["code"], "not_allowed");
}

#[tokio::test]
async fn old_readings_go_every_night() {
    let app = TestApp::start(readings::app(), &[("APP_TIME_ZONE", "Asia/Shanghai")]).await;
    let north = site(&app, "North", 1).await;
    let device = device(&app, &north, "gateway").await;
    let path = format!("/api/sites/{}/readings", north.id);
    device
        .post(
            &path,
            readings(&north, app.now() - SignedDuration::from_hours(24 * 3), 2),
        )
        .await
        .ok();
    device
        .post(&path, readings(&north, app.now(), 2))
        .await
        .ok();
    app.admin()
        .await
        .put("/api/settings/readings.keep_days", json!({"value": 2}))
        .await
        .ok();
    let count = || async {
        app.sql::<i64>("SELECT count(*) FROM readings.readings", &[])
            .await[0]
    };
    // The clock stands at 17:00 in Shanghai: nothing goes before 03:00.
    app.rounds().await;
    assert_eq!(count().await, 4);
    app.later(SignedDuration::from_hours(9));
    app.rounds().await;
    assert_eq!(count().await, 4);
    app.later(SignedDuration::from_hours(1));
    app.rounds().await;
    assert_eq!(count().await, 2);
}

/// What is told to others is written down with what it tells of, and not where that is refused.
#[tokio::test]
async fn what_others_are_told_goes_with_what_was_reported() {
    let settings = [
        ("APP_STREAMS_URL", "kafka://127.0.0.1:1"),
        ("READINGS_FORWARD_TOPIC", "reported"),
    ];
    let app = TestApp::start(readings::app(), &settings).await;
    let north = site(&app, "North", 1).await;
    let device = device(&app, &north, "gateway").await;
    let path = format!("/api/sites/{}/readings", north.id);
    device
        .post(&path, readings(&north, app.now(), 3))
        .await
        .ok();
    let unknown =
        json!({"readings": [{"sensor_id": uuid_of(&app).await, "at": app.now(), "value": 1.0}]});
    device
        .post(&path, unknown)
        .await
        .refused(422, "sensor_unknown");
    let said: Vec<Value> = app
        .sql(
            "SELECT body FROM roka_streams.said WHERE topic = 'reported'",
            &[],
        )
        .await;
    assert_eq!(said.len(), 1);
    assert_eq!(
        (said[0]["sent"].clone(), said[0]["added"].clone()),
        (json!(3), json!(3))
    );
}

async fn uuid_of(app: &TestApp) -> String {
    app.sql::<String>("SELECT gen_random_uuid()::text", &[])
        .await
        .remove(0)
}

async fn site_within(app: &TestApp, name: &str, within: &str) -> String {
    let made = app
        .admin()
        .await
        .post("/api/sites", json!({"name": name, "within_id": within}))
        .await
        .ok();
    made["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn whoever_watches_a_plant_watches_its_halls_wherever_they_are_moved() {
    let app = TestApp::start(readings::app(), &[]).await;
    let (plant, other) = (site(&app, "Plant", 1).await, site(&app, "Other", 1).await);
    let hall = site_within(&app, "Hall", &plant.id).await;
    let bay = site_within(&app, "Bay", &hall).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    app.grant(&ann.account().await, "watcher", Some(("site", &plant.id)))
        .await;
    // Bob watches the plant alone, not what is within it.
    let admin = app.admin().await;
    let bob_id = bob.account().await;
    admin
        .post(
            "/api/grants",
            json!({"account_id": bob_id, "role": "watcher", "scope": "place", "place_kind": "site", "place_id": plant.id, "below": false}),
        )
        .await
        .ok();
    let latest = |id: &str| format!("/api/sites/{id}/latest");
    ann.get(&latest(&bay)).await.ok();
    bob.get(&latest(&plant.id)).await.ok();
    bob.get(&latest(&hall)).await.refused(403, "not_allowed");
    ann.get(&latest(&other.id))
        .await
        .refused(403, "not_allowed");
    // The hall is moved to the other plant, with the bay in it: from the next request on.
    admin
        .put(
            &format!("/api/sites/{hall}"),
            json!({"name": "Hall", "within_id": other.id}),
        )
        .await
        .ok();
    ann.get(&latest(&bay)).await.refused(403, "not_allowed");
    // Nor can a site be within itself, however deep.
    admin
        .put(
            &format!("/api/sites/{hall}"),
            json!({"name": "Hall", "within_id": bay}),
        )
        .await
        .refused(422, "site_within_itself");
    admin
        .put(
            &format!("/api/sites/{hall}"),
            json!({"name": "Hall", "within_id": hall}),
        )
        .await
        .refused(422, "site_within_itself");
    // Who manages the plant alone may not take the hall out of the other.
    let carl = app.person("carl").await;
    app.grant(&carl.account().await, "manager", Some(("site", &plant.id)))
        .await;
    carl.put(
        &format!("/api/sites/{hall}"),
        json!({"name": "Hall", "within_id": plant.id}),
    )
    .await
    .refused(404, "not_found");
}

#[tokio::test]
async fn what_is_set_for_a_plant_counts_for_its_halls_but_where_they_have_their_own() {
    let app = TestApp::start(readings::app(), &[]).await;
    let plant = site(&app, "Plant", 1).await;
    let hall_id = site_within(&app, "Hall", &plant.id).await;
    let bay_id = site_within(&app, "Bay", &hall_id).await;
    let admin = app.admin().await;
    let mut sensors = Vec::new();
    for id in [&hall_id, &bay_id] {
        let made = admin
            .post(
                &format!("/api/sites/{id}/sensors"),
                json!({"name": "t", "unit": "°C"}),
            )
            .await
            .ok();
        sensors.push(made["id"].as_str().unwrap().to_owned());
    }
    let (hall, bay) = (
        Site {
            id: hall_id.clone(),
            sensors: vec![sensors[0].clone()],
        },
        Site {
            id: bay_id.clone(),
            sensors: vec![sensors[1].clone()],
        },
    );
    for one in [&plant, &hall, &bay] {
        let device = device(&app, one, &format!("gateway-{}", one.id)).await;
        device
            .post(
                &format!("/api/sites/{}/readings", one.id),
                readings(one, app.now() - SignedDuration::from_hours(24 * 5), 1),
            )
            .await
            .ok();
    }
    let set = |place: &str, days: i64| {
        let (admin, place) = (admin.clone(), place.to_owned());
        async move {
            admin
                .put(
                    &format!("/api/settings/readings.keep_days?place_kind=site&place_id={place}"),
                    json!({"value": days}),
                )
                .await
                .ok();
        }
    };
    // Four days for the plant and all in it; the bay keeps ten.
    set(&plant.id, 4).await;
    set(&bay_id, 10).await;
    // The first round is due at the next 03:00.
    app.rounds().await;
    app.later(SignedDuration::from_hours(24));
    app.rounds().await;
    let left = app
        .sql::<uuid::Uuid>(
            "SELECT s.site_id FROM readings.readings r JOIN readings.sensors s ON s.id = r.sensor_id",
            &[],
        )
        .await;
    assert_eq!(left, [bay_id.parse::<uuid::Uuid>().unwrap()]);
}

/// Who gives others what he holds gives no more of it than he holds: not below where he holds it alone, not for longer, and not
/// to himself.
#[tokio::test]
async fn whoever_gives_a_role_gives_no_more_than_he_holds() {
    let app = TestApp::start(readings::app(), &[]).await;
    let plant = site(&app, "Plant", 1).await;
    let hall = site_within(&app, "Hall", &plant.id).await;
    let (kim, lee) = (app.person("kim").await, app.person("lee").await);
    let (kim_id, lee_id) = (kim.account().await, lee.account().await);
    let admin = app.admin().await;
    let give = |who: &str, below: bool, until: Option<&str>| json!({"account_id": who, "role": "keeper", "scope": "place", "place_kind": "site", "place_id": plant.id, "below": below, "until": until});
    // Kim keeps the plant alone, until the end of the month.
    admin
        .post(
            "/api/grants",
            give(&kim_id, false, Some("2027-01-31T00:00:00Z")),
        )
        .await
        .ok();
    kim.post(
        "/api/grants",
        give(&lee_id, true, Some("2027-01-20T00:00:00Z")),
    )
    .await
    .refused(403, "not_allowed");
    kim.post("/api/grants", give(&lee_id, false, None))
        .await
        .refused(403, "not_allowed");
    kim.post(
        "/api/grants",
        give(&lee_id, false, Some("2027-02-15T00:00:00Z")),
    )
    .await
    .refused(403, "not_allowed");
    kim.post(
        "/api/grants",
        give(&kim_id, false, Some("2027-01-31T00:00:00Z")),
    )
    .await
    .refused(403, "not_allowed");
    // What is his to give, he gives.
    kim.post(
        "/api/grants",
        give(&lee_id, false, Some("2027-01-20T00:00:00Z")),
    )
    .await
    .ok();
    lee.get(&format!("/api/sites/{}/latest", plant.id))
        .await
        .ok();
    lee.get(&format!("/api/sites/{hall}/latest"))
        .await
        .refused(403, "not_allowed");
}

#[tokio::test]
async fn a_system_that_gives_assistants_nothing_has_no_door_for_them() {
    let app = TestApp::start(readings::app(), &[]).await;
    for path in [
        "/.well-known/oauth-authorization-server",
        "/api/oauth/token",
    ] {
        let (answer, _) = app
            .anyone()
            .raw(
                roka_testing::Method::POST,
                path,
                roka_testing::Body::empty(),
                "",
            )
            .await;
        assert_eq!(answer.status, 404, "{path}");
    }
}

/// Where places are within each other, a role given in one counts below too unless it is said otherwise: a page asks that only of
/// these kinds.
#[tokio::test]
async fn a_role_says_which_of_its_places_are_within_each_other() {
    let app = TestApp::start(readings::app(), &[]).await;
    let all = app.admin().await.get("/api/roles").await.ok();
    let all = all.as_array().unwrap().clone();
    let administrator = all.iter().find(|r| r["name"] == "administrator").unwrap();
    assert_eq!(
        (&administrator["places"], &administrator["nested"]),
        (&json!(["site"]), &json!(["site"]))
    );
}
