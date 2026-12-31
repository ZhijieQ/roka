#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::core::Topic;
use roka_testing::{Client, PASSWORD, SignedDuration, TestApp, Value, json};
use uuid::Uuid;

use crate::stand_in::{NORTH, app, claim};

const SOON: Duration = Duration::from_secs(8);

struct Page<'a>(&'a Client, Uuid);

impl<'a> Page<'a> {
    fn of(who: &'a Client) -> Self {
        Self(who, Uuid::new_v4())
    }
    async fn has(&self, open: Value) {
        let here = json!({"page": self.1, "at": open});
        self.0.put("/api/present", here).await.ok();
    }
}
fn at(claim: &str, field: Option<&str>) -> Value {
    json!([{"kind": "claim", "id": claim, "field": field}])
}
fn address(claim: &str) -> String {
    format!("/api/present?at=claim:{claim}")
}
fn others(said: &Value) -> Vec<(String, Option<String>)> {
    let Some(at) = said["data"].get(0) else {
        return Vec::new();
    };
    let text = |v: &Value| v.as_str().map(str::to_owned);
    let each = at["people"].as_array().unwrap().iter();
    each.map(|one| (text(&one["account_id"]).unwrap(), text(&one["field"])))
        .collect()
}

#[tokio::test]
async fn who_has_the_same_open_is_seen_by_who_sees_it() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, cid) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
    );
    let owner = app.person("dan").await;
    let one = claim(&app, &owner, NORTH).await;
    let (a, b) = (ann.account().await, ben.account().await);
    for who in [&a, &b] {
        app.grant(who, "auditor", Some(("office", NORTH))).await;
    }
    let there = app.again(self::app(), &[]).await;
    let far = there.anyone().signed_in("ben", PASSWORD).await;
    let mut hears = ann.live(&address(&one)).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), []);
    Page::of(&ann).has(at(&one, None)).await;
    assert_eq!(others(&ann.get(&address(&one)).await.ok()), []);
    let page = Page::of(&far);
    page.has(at(&one, None)).await;
    let is = |field: Option<&str>| vec![(b.clone(), field.map(str::to_owned))];
    assert_eq!(others(&hears.next(SOON).await.unwrap()), is(None));
    page.has(at(&one, Some("note"))).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), is(Some("note")));
    assert_eq!(
        others(&far.get(&address(&one)).await.ok()),
        [(a.clone(), None)]
    );
    page.has(at(&one, Some("You are fired"))).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), is(None));
    Page::of(&cid).has(at(&one, None)).await;
    assert_eq!(others(&cid.get(&address(&one)).await.ok()), []);
    assert_eq!(others(&ann.get(&address(&one)).await.ok()), is(None));
    page.has(json!([])).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), []);
    page.has(at(&one, None)).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), is(None));
    app.sql::<i32>(
        "UPDATE roka.present SET until = $1 WHERE page = $2 RETURNING 1",
        &[&(app.now() + SignedDuration::from_secs(2)), &page.1],
    )
    .await;
    let record = Topic::of("claim", one.parse().unwrap());
    app.context().events.tell([record]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    for one in [&app, &there] {
        one.later(SignedDuration::from_secs(3));
    }
    assert_eq!(others(&hears.next(SOON).await.unwrap()), []);
    page.has(at(&one, None)).await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), is(None));
    app.revoke(&a, "auditor").await;
    assert_eq!(others(&hears.next(SOON).await.unwrap()), []);
    assert_eq!(others(&ann.get(&address(&one)).await.ok()), []);
    let odd = json!([{"kind": "claim", "id": "7"}, {"kind": "moon", "id": one}]);
    page.has(odd).await;
    let none = ben.get("/api/present?at=claim:7,moon,:").await.ok();
    assert_eq!(none, json!({"data": []}));
    let many = vec![format!("claim:{one}"); 21].join(",");
    let many = ben.get(&format!("/api/present?at={many}")).await;
    many.refused(422, "input_invalid");
    let sql = "SELECT count(*) FROM roka.audit WHERE action LIKE 'present.%'";
    assert_eq!(app.sql::<i64>(sql, &[]).await, [0]);
}

#[tokio::test]
async fn of_very_many_the_first_are_told_and_whoever_looks_as_another_is_nowhere() {
    let app = TestApp::start(app(), &[]).await;
    let owner = app.person("dan").await;
    let one = claim(&app, &owner, NORTH).await;
    let mut all = Vec::new();
    for n in 0..10 {
        let him = app.person(&format!("p{n}")).await;
        let id = him.account().await;
        app.grant(&id, "auditor", Some(("office", NORTH))).await;
        Page::of(&him).has(at(&one, Some("note"))).await;
        app.later(SignedDuration::from_millis(5));
        all.push((him, id));
    }
    let said = owner.get(&address(&one)).await.ok();
    let first: Vec<_> = all[..8].iter().map(|(_, id)| (id.clone(), None)).collect();
    assert_eq!(others(&said), first);
    assert_eq!(said["data"][0]["more"], json!(true));
    let told = |said: Value| others(&said).len();
    assert_eq!(told(all[0].0.get(&address(&one)).await.ok()), 7);
    assert_eq!(told(all[9].0.get(&address(&one)).await.ok()), 8);

    let two = claim(&app, &owner, NORTH).await;
    let boss = app.admin().await;
    let confirm = json!({"password": PASSWORD});
    boss.post("/api/auth/confirm", confirm).await.ok();
    let look = format!("/api/accounts/{}/look", all[0].1);
    boss.post(&look, json!({"why": "He asked"})).await.ok();
    Page::of(boss).has(at(&two, None)).await;
    assert_eq!(others(&owner.get(&address(&two)).await.ok()), []);
}
