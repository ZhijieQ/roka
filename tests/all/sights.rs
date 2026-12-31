#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::core::{Caller, Id};
use roka_testing::{Client, Live, SignedDuration, TestApp, Value, json};

use crate::{
    paused::{begins, grant_of, role},
    stand_in::{NORTH, SOUTH, app, approves, away, claim, day, stands_in},
};

const SOON: Duration = Duration::from_secs(8);

async fn sight(who: &Client) -> String {
    text(&who.get("/api/me").await.ok()["sight"])
}
fn text(said: &Value) -> String {
    said.as_str().unwrap().to_owned()
}

struct Looks<'a> {
    who: &'a Client,
    open: Live,
    last: String,
}

impl<'a> Looks<'a> {
    async fn new(who: &'a Client, kind: &str) -> Self {
        let mut open = who.live(&format!("/api/changes?kinds={kind}")).await;
        let first = open.next(SOON).await.unwrap();
        let last = text(&first["sight"]);
        assert_eq!(last, sight(who).await);
        Self { who, open, last }
    }
    async fn hears(&mut self, why: &str) {
        let another = async {
            loop {
                let told = self.open.next(SOON).await;
                let told = told.unwrap_or_else(|| panic!("not told: {why}"));
                let of = |one: &Value| one["kind"] != "site";
                assert!(
                    !told["data"].as_array().unwrap().iter().any(of),
                    "{why}: {told}"
                );
                let now = text(&told["sight"]);
                if now != self.last {
                    return now;
                }
            }
        };
        let now = tokio::time::timeout(SOON, another).await;
        let now = now.unwrap_or_else(|_| panic!("told only what it was: {why}"));
        assert_eq!(now, sight(self.who).await, "{why}");
        self.last = now;
    }
    async fn hears_it_is_as(&mut self, before: &str, why: &str) {
        self.hears(why).await;
        assert_eq!(self.last, before, "{why}");
    }
}

fn in_role(permissions: &[&str], disabled: bool) -> Value {
    json!({"title": "Chief", "permissions": permissions, "disabled": disabled})
}
const CHIEF: [&str; 3] = ["claims.look", "claims.approve", "claims.file"];

#[tokio::test]
async fn what_somebody_does_to_what_he_holds_is_told_where_he_looks() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let b = ben.account().await;
    let one = claim(&app, &cid, NORTH).await;
    let mut looks = Looks::new(&ben, "claim").await;
    let nothing = looks.last.clone();
    app.grant(&b, "chief", Some(("office", NORTH))).await;
    looks.hears("a grant").await;
    let north = looks.last.clone();
    let grant = grant_of(&app, &b, "chief").await;
    app.grant(&b, "chief", Some(("office", SOUTH))).await;
    looks.hears("a second place").await;
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    looks.hears("the first place taken back").await;
    assert_ne!(looks.last, north);
    let south = looks.last.clone();
    let put = async |it: Value| boss.put("/api/roles/chief", it).await.ok();
    put(in_role(&CHIEF[..1], false)).await;
    looks.hears("less in the role").await;
    put(in_role(&CHIEF, false)).await;
    looks.hears_it_is_as(&south, "more in the role").await;
    put(in_role(&CHIEF, true)).await;
    looks.hears_it_is_as(&nothing, "the role out of use").await;
    put(in_role(&CHIEF, false)).await;
    looks.hears_it_is_as(&south, "the role in use again").await;
    let pause = begins(&boss, json!({"account_id": b, "why": "looked into"})).await;
    looks.hears_it_is_as(&nothing, "a pause").await;
    boss.delete(&format!("/api/pauses/{pause}")).await.ok();
    looks.hears_it_is_as(&south, "the pause over").await;
    let two = claim(&app, &cid, NORTH).await;
    let share = |which: &str| json!({"account_id": b, "kind": "claim", "record_id": which, "permissions": ["claims.look"]});
    boss.post("/api/shares", share(&one)).await.ok();
    looks.hears("a share").await;
    let shared = looks.last.clone();
    boss.post("/api/shares", share(&two)).await.ok();
    looks.hears("a second share").await;
    let at = format!("/api/shares?account_id={b}&kind=claim&record_id={two}");
    boss.delete(&at).await.ok();
    looks
        .hears_it_is_as(&shared, "the second not shared any more")
        .await;
    boss.post(&format!("/api/accounts/{b}/disable"), json!({}))
        .await
        .ok();
    let end = looks.open.end(SOON).await.unwrap();
    assert_eq!(end["code"], "not_signed_in");
}

#[tokio::test]
async fn whoever_stands_in_hears_of_what_becomes_of_the_other() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let a = ann.account().await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    let mut looks = Looks::new(&ben, "claim").await;
    let nothing = looks.last.clone();
    let until = json!({"until": day(&app, 3)});
    let stands = stands_in(&ann, &ben, &["chief"], until).await;
    looks.hears("he stands in").await;
    let as_ann = looks.last.clone();
    app.grant(&a, "chief", Some(("office", SOUTH))).await;
    looks.hears("the other got more").await;
    let all = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let all = all["data"].as_array().unwrap().iter();
    let south = all.clone().find(|one| one["place_id"] == SOUTH).unwrap();
    boss.delete(&format!("/api/grants/{}", text(&south["id"])))
        .await
        .ok();
    looks.hears_it_is_as(&as_ann, "the other lost it").await;
    let north = grant_of(&app, &a, "chief").await;
    let pause = json!({"account_id": a, "grant_id": north, "why": "looked into"});
    let pause = begins(&boss, pause).await;
    looks
        .hears_it_is_as(&nothing, "what the other has is paused")
        .await;
    boss.delete(&format!("/api/pauses/{pause}")).await.ok();
    looks.hears_it_is_as(&as_ann, "and is not").await;
    let account = |what: &str| format!("/api/accounts/{a}/{what}");
    boss.post(&account("disable"), json!({})).await.ok();
    looks
        .hears_it_is_as(&nothing, "the other is shut out")
        .await;
    boss.post(&account("enable"), json!({})).await.ok();
    looks.hears_it_is_as(&as_ann, "and let in").await;
    boss.delete(&format!("/api/stand-ins/{stands}")).await.ok();
    looks.hears_it_is_as(&nothing, "he stands in no more").await;
}

struct Waits {
    app: TestApp,
    ann: Client,
    ben: Client,
}
const THREE: SignedDuration = SignedDuration::from_secs(3);

impl Waits {
    async fn new() -> Self {
        let app = TestApp::start(app(), &[]).await;
        let (ann, ben) = (app.person("ann").await, app.person("ben").await);
        let a = ann.account().await;
        app.grant(&a, "chief", Some(("office", NORTH))).await;
        Self { app, ann, ben }
    }
    fn then(&self) {
        self.app.later(THREE);
    }
    fn begins_and_ends(&self) -> Value {
        json!({"begins_at": self.app.now() + THREE, "until": self.app.now() + THREE * 2})
    }
}

#[tokio::test]
async fn a_grant_and_a_stand_in_begin_and_end_by_the_clock() {
    let now = Waits::new().await;
    let mut looks = Looks::new(&now.ben, "claim").await;
    let nothing = looks.last.clone();
    let mut grant = now.begins_and_ends();
    grant["account_id"] = json!(now.ben.account().await);
    grant["role"] = json!("chief");
    grant["scope"] = json!("everything");
    now.app.admin().await.post("/api/grants", grant).await.ok();
    assert_eq!(sight(&now.ben).await, nothing);
    now.then();
    looks.hears("a grant begins").await;
    now.then();
    looks.hears_it_is_as(&nothing, "the grant ends").await;
    stands_in(&now.ann, &now.ben, &["chief"], now.begins_and_ends()).await;
    now.then();
    looks.hears("he begins to stand in").await;
    now.then();
    looks
        .hears_it_is_as(&nothing, "he stood in long enough")
        .await;
}

#[tokio::test]
async fn a_share_and_a_pause_end_by_the_clock() {
    let now = Waits::new().await;
    let boss = now.app.admin().await;
    let (b, one) = (
        now.ben.account().await,
        claim(&now.app, &now.ann, SOUTH).await,
    );
    let mut looks = Looks::new(&now.ben, "claim").await;
    let nothing = looks.last.clone();
    let until = now.app.now() + THREE;
    let share = json!({"account_id": b, "kind": "claim", "record_id": one, "permissions": ["claims.look"], "until": until});
    boss.post("/api/shares", share).await.ok();
    looks.hears("a share").await;
    now.then();
    looks.hears_it_is_as(&nothing, "the share is over").await;
    now.app.grant(&b, "chief", None).await;
    looks.hears("a grant").await;
    let chief = looks.last.clone();
    let until = now.app.now() + THREE;
    begins(
        boss,
        json!({"account_id": b, "why": "looked into", "until": until}),
    )
    .await;
    looks.hears_it_is_as(&nothing, "a pause").await;
    now.then();
    looks.hears_it_is_as(&chief, "the pause is over").await;
}

#[tokio::test]
async fn a_place_moved_is_told_to_whom_it_is_moved_from_or_to() {
    let app = TestApp::start(readings::app(), &[]).await;
    let boss = app.admin().await;
    let site = async |name: &str, within: Option<&str>| {
        let made = json!({"name": name, "within_id": within});
        text(&boss.post("/api/sites", made).await.ok()["id"])
    };
    let (north, south) = (site("North", None).await, site("South", None).await);
    let (hall, yard) = (
        site("Hall", Some(&south)).await,
        site("Yard", Some(&south)).await,
    );
    let ann = app.person("ann").await;
    app.grant(&ann.account().await, "watcher", Some(("site", &north)))
        .await;
    let mut looks = Looks::new(&ann, "site").await;
    let alone = looks.last.clone();
    let moved = async |one: &str, name: &str, to: &str| {
        let it = json!({"name": name, "within_id": to});
        boss.put(&format!("/api/sites/{one}"), it).await.ok();
    };
    moved(&hall, "Hall", &yard).await;
    assert_eq!(sight(&ann).await, alone, "it is nothing to her");
    moved(&yard, "Yard", &north).await;
    looks.hears("two more places").await;
    moved(&yard, "Yard", &south).await;
    looks.hears_it_is_as(&alone, "and they are gone").await;
    site("Shed", Some(&north)).await;
    looks.hears("a new place within hers").await;
}

#[tokio::test]
async fn it_says_nothing_of_others_nor_what_it_was() {
    let app = TestApp::start(app(), &[("APP_OWN_KEYS", "on")]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, stands) = away(&app).await;
    let (cid, dan) = (app.person("cid").await, app.person("dan").await);
    let (a, c, d) = (
        ann.account().await,
        cid.account().await,
        dan.account().await,
    );
    app.grant(&c, "auditor", Some(("office", NORTH))).await;
    app.grant(&d, "auditor", Some(("office", NORTH))).await;
    let (cids, dans, admins) = (sight(&cid).await, sight(&dan).await, sight(&boss).await);
    assert_ne!(cids, dans);
    assert_eq!((cids.len(), dans.len(), admins.len()), (16, 16, 16));
    role(&boss, "looker", &["claims.look"]).await;
    app.grant(&c, "looker", Some(("office", NORTH))).await;
    app.grant(&a, "chief", Some(("office", SOUTH))).await;
    app.grant(&d, "chief", None).await;
    let one = claim(&app, &cid, NORTH).await;
    approves(&ben, &one).await.ok();
    boss.delete(&format!("/api/stand-ins/{stands}")).await.ok();
    let less = in_role(&CHIEF[..1], false);
    boss.put("/api/roles/chief", less).await.ok();
    assert_eq!(sight(&cid).await, cids);
    assert_ne!(sight(&dan).await, dans);
    let bens = async || sight(&ben).await;
    stands_in(&ann, &ben, &["chief"], json!({"until": day(&app, 1)})).await;
    let as_ann = bens().await;
    app.grant(&a, "auditor", None).await;
    assert_eq!(bens().await, as_ann);
    let key = json!({"name": "mine", "until": day(&app, 30), "permissions": ["claims.look"]});
    let key = cid.post("/api/me/keys", key).await.ok();
    let key = app.anyone().with_key(key["secret"].as_str().unwrap());
    let by_key = sight(&key).await;
    assert_ne!(by_key, cids);
    app.grant(&c, "auditor", None).await;
    let looks_everywhere = sight(&key).await;
    assert_ne!(looks_everywhere, by_key);
    role(&boss, "filer", &["claims.file"]).await;
    let before = sight(&cid).await;
    app.grant(&c, "filer", None).await;
    assert_ne!(sight(&cid).await, before);
    assert_eq!(sight(&key).await, looks_everywhere);
    let account: Id<roka::core::Account> = c.parse().unwrap();
    let of = |missing| {
        let caller = Caller {
            account: Some(account),
            second_factor_missing: missing,
            ..Caller::default()
        };
        caller.sight(app.context())
    };
    assert_ne!(of(true), of(false));
    let nobody = app.anyone();
    nobody
        .get("/api/changes?kinds=claim")
        .await
        .refused(401, "not_signed_in");
}

#[tokio::test]
async fn it_costs_no_trip_and_comes_with_every_answer() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, _, _) = away(&app).await;
    app.hears(&app).await;
    ann.get("/api/me").await.ok();
    let costs = async |at: &str| {
        let before = app.trips();
        let said = ann.get(at).await.ok();
        (app.trips() - before, said)
    };
    let (trips, me) = costs("/api/me").await;
    assert_eq!(trips, 2, "{me}");
    let (from_now, first) = costs("/api/changes?kinds=claim").await;
    let long_ago = "/api/changes?kinds=claim&after=3:00000000-0000-0000-0000-000000000000";
    let (from_then, next) = costs(long_ago).await;
    assert_eq!((from_now, from_then), (2, 3));
    assert_eq!(
        (&first["sight"], &next["sight"]),
        (&me["sight"], &me["sight"])
    );
}
