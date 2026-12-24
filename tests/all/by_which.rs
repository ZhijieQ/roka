//! By which grant something was done: whoever did it is told with the answer (`by`), and the audit says it in full. Where several would
//! have let him it is the tightest.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use readings::{MANAGE, SITE, Site};
use roka::{core::By, prelude::*};
use roka_testing::{Client, TestApp};

use crate::{
    paused::{grant_of, role},
    stand_in::{APPROVE, Claim, EXEMPT, LOOK, NORTH, SOUTH, approves, away, claim, day, stands_in},
};

const SIGN: Permission = Permission::new("sites.sign", "Sign for a site").in_places(&[SITE]);
const SIGNER: Role = Role::new("signer", "Signs", &[SIGN]);
const LEAD: Role = Role::new("lead", "Leads", &[SIGN, MANAGE]);

/// Asked by a rule over a record.
async fn signs(tx: Tx, Path(id): Path<Id<Site>>) -> Result<Json<By>> {
    tx.unchanged(&tx.lock(id, may(SIGN)).await?)?;
    Ok(Json(tx.by(id)))
}
/// Asked over a place, with no record.
async fn asks(tx: Tx, Path(id): Path<Id<Site>>) -> Result<Json<By>> {
    tx.require(SIGN, SITE.at(id))?;
    Ok(Json(tx.by_first()))
}
/// Not asked over what: he has to have it over everything.
async fn anywhere(tx: Tx) -> Result<Json<By>> {
    Ok(Json(tx.by_first()))
}
/// Asked whether he may somewhere.
async fn somewhere(tx: Tx) -> Result<Json<By>> {
    tx.require_anywhere(SIGN)?;
    Ok(Json(tx.by_first()))
}
fn sites() -> App {
    readings::app().module(Module::new("signing").role(SIGNER).role(LEAD).routes([
        post("/api/sites/{id}/sign", SIGNED_IN, signs),
        post("/api/sites/{id}/ask", SIGNED_IN, asks),
        post("/api/sign", SIGN, anywhere),
        post("/api/sign-somewhere", SIGNED_IN, somewhere),
    ]))
}

fn text(said: &Value) -> String {
    said.as_str().unwrap().to_owned()
}
async fn gives(app: &TestApp, account: &str, role: &str, over: Value) -> String {
    let mut grant = json!({"account_id": account, "role": role, "scope": "everything"});
    let more = over.as_object().unwrap().clone();
    grant.as_object_mut().unwrap().extend(more);
    let boss = app.admin().await;
    text(&boss.post("/api/grants", grant).await.ok()["id"])
}
/// The ids of the grants it was done by.
fn ids(by: &Value) -> Vec<String> {
    let all = by["grants"].as_array().unwrap().iter();
    all.map(|one| text(&one["id"])).collect()
}

struct Sites {
    app: TestApp,
    ann: Client,
    a: String,
}
impl Sites {
    async fn new() -> Self {
        let app = TestApp::start(sites(), &[]).await;
        let ann = app.person("ann").await;
        let a = ann.account().await;
        Self { app, ann, a }
    }
    async fn site(&self, name: &str, within: Option<&str>) -> String {
        let made = json!({"name": name, "within_id": within});
        let boss = self.app.admin().await;
        text(&boss.post("/api/sites", made).await.ok()["id"])
    }
    async fn gives(&self, role: &str, at: &str, more: Value) -> String {
        let mut over = json!({"scope": "place", "place_kind": "site", "place_id": at});
        let more = more.as_object().unwrap().clone();
        over.as_object_mut().unwrap().extend(more);
        gives(&self.app, &self.a, role, over).await
    }
    /// By which one she signs for it: the same however it is asked.
    async fn signs(&self, site: &str) -> Vec<String> {
        let at = |how: &str| format!("/api/sites/{site}/{how}");
        let by = self.ann.post(&at("sign"), json!({})).await.ok();
        let asked = self.ann.post(&at("ask"), json!({})).await.ok();
        assert_eq!(by, asked);
        ids(&by)
    }
    async fn renames(&self, site: &str, name: &str, within: Option<&str>) -> Vec<String> {
        let it = json!({"name": name, "within_id": within});
        let done = self.ann.put(&format!("/api/sites/{site}"), it).await.ok();
        ids(&done["by"])
    }
}

/// Whichever was given first: each row weighs more than those after it.
#[tokio::test]
async fn of_several_it_is_the_tightest() {
    let it = Sites::new().await;
    let (east, south) = (it.site("East", None).await, it.site("South", None).await);
    let one = it.site("One", Some(&east)).await;
    let two = it.site("Two", Some(&east)).await;
    let three = it.site("Three", Some(&east)).await;
    let all = gives(&it.app, &it.a, "administrator", json!({})).await;
    let in_east = it.gives("lead", &east, json!({})).await;
    let in_two = it.gives("lead", &two, json!({})).await;
    let signer = it.gives("signer", &two, json!({})).await;
    // Fewer places, and of as many the role that gives less.
    assert_eq!(it.signs(&two).await, [signer.as_str()]);
    assert_eq!(
        it.renames(&two, "Two", Some(&east)).await,
        [in_two.as_str()]
    );
    assert_eq!(it.signs(&three).await, [in_east.as_str()]);
    assert_eq!(it.signs(&south).await, [all.as_str()]);
    // In one place whatever it gives before in several what gives less, and that before over everything.
    let signs_in_east = it.gives("signer", &east, json!({})).await;
    let everywhere = gives(&it.app, &it.a, "signer", json!({})).await;
    assert_eq!(it.signs(&three).await, [signs_in_east]);
    assert_eq!(it.signs(&south).await, [everywhere]);
    let in_one = it.gives("lead", &one, json!({})).await;
    assert_eq!(it.signs(&one).await, [in_one]);
    // Roles that give as much. The place alone before the place with what is within it, even where there is nothing.
    let boss = it.app.admin().await;
    for name in ["second", "third", "fourth", "fifth"] {
        role(boss, name, &["sites.sign", "sites.manage"]).await;
    }
    let alone = it.gives("second", &one, json!({"below": false})).await;
    assert_eq!(it.signs(&one).await, [alone]);
    // What ends before what does not, what ends sooner first, and of those that end together the one that was given first.
    let until = |days| json!({"below": false, "until": day(&it.app, days)});
    let later = it.gives("third", &one, until(2)).await;
    assert_eq!(it.signs(&one).await, [later.as_str()]);
    let sooner = it.gives("fourth", &one, until(1)).await;
    assert_eq!(it.signs(&one).await, [sooner.as_str()]);
    it.gives("fifth", &one, until(1)).await;
    assert_eq!(it.signs(&one).await, [sooner.as_str()]);
    // Taken away while she looks: from then on it is by the next, and by none it is not done.
    boss.delete(&format!("/api/grants/{sooner}")).await.ok();
    assert_ne!(it.signs(&one).await, [sooner]);
    // Not asked over what: all that give it, the tightest first.
    let any = it.ann.post("/api/sign", json!({})).await.ok();
    let (any, last) = (ids(&any), ids(&any).pop().unwrap());
    assert_eq!((any.len(), last), (10, all));
    // Whether she may somewhere: the tightest of them alone.
    let some = it.ann.post("/api/sign-somewhere", json!({})).await.ok();
    assert_eq!(ids(&some), any[..1]);
}

fn claims() -> App {
    let look = async |tx: Tx, Path(id): Path<Id<Claim>>| {
        tx.unchanged(&tx.lock(id, may(LOOK)).await?)?;
        Ok(tx.open_maybe(id).await?.map(Json))
    };
    let both = async |tx: Tx, Path(id): Path<Id<Claim>>| {
        let who = may(APPROVE).and(may(EXEMPT));
        tx.unchanged(&tx.lock(id, who).await?)?;
        Ok(Json(tx.by(id)))
    };
    crate::stand_in::app().module(Module::new("desk").routes([
        post("/api/claims/{id}/look", SIGNED_IN, look),
        post("/api/claims/{id}/both", SIGNED_IN, both),
    ]))
}

#[tokio::test]
async fn what_is_his_own_is_before_what_is_in_a_place() {
    let app = TestApp::start(claims(), &[]).await;
    let ann = app.person("ann").await;
    let a = ann.account().await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    let own = gives(&app, &a, "chief", json!({"scope": "own"})).await;
    let hers = claim(&app, &ann, NORTH).await;
    let looks = format!("/api/claims/{hers}/look");
    let by = &ann.post(&looks, json!({})).await.ok()["by"];
    assert_eq!(ids(by), [own]);
    assert_eq!(by["grants"][0]["scope"], json!("own"));
    // What is only looked at is done by nothing.
    let looked = ann.get(&format!("/api/claims/{hers}")).await.ok();
    assert_eq!(looked.get("by"), None);
}

/// Himself first, however widely; and what he is told of another's grant is no more than what it lets him do.
#[tokio::test]
async fn he_who_stands_in_is_told_for_whom_and_nothing_else_of_that_one() {
    let app = TestApp::start(claims(), &[]).await;
    let (ann, ben, stands) = away(&app).await;
    let (cid, dan) = (app.person("cid").await, app.person("dan").await);
    let (a, b, d) = (
        ann.account().await,
        ben.account().await,
        dan.account().await,
    );
    let north = async || claim(&app, &cid, NORTH).await;
    let one = north().await;
    let done = approves(&ben, &one).await.ok();
    let for_ann = json!({"for_id": a, "grants": [{"role": "chief", "title": "Chief", "scope": "place", "place_kind": "office", "place_id": NORTH, "below": true}]});
    assert_eq!(done["by"], for_ann);
    // Of several others the one with the tightest: she is over one office, he over all of them.
    app.grant(&d, "chief", None).await;
    let until = json!({"until": day(&app, 1)});
    stands_in(&dan, &ben, &["chief"], until).await;
    assert_eq!(approves(&ben, &north().await).await.ok()["by"], for_ann);
    let south = claim(&app, &cid, SOUTH).await;
    let by = approves(&ben, &south).await.ok()["by"].clone();
    assert_eq!(by["for_id"], json!(d));
    // The audit has all of it: whose, given by whom, and by which stand-in, though both are over since.
    let hers = grant_of(&app, &a, "chief").await;
    let boss = app.admin().await;
    boss.delete(&format!("/api/stand-ins/{stands}")).await.ok();
    boss.delete(&format!("/api/grants/{hers}")).await.ok();
    let line = of(&audit(&app, &one).await, "claims.post_claims_id_approve");
    assert_eq!(
        (&line["account_id"], &line["acting_id"]),
        (&json!(a), &json!(b))
    );
    let (grant, by) = (&line["by"]["grants"][0], &line["by"]["stand_ins"]);
    assert_eq!(
        (&grant["id"], &grant["account_id"]),
        (&json!(hers), &json!(a))
    );
    assert_eq!(grant["given_by"], given_by(&app, &hers).await);
    assert!(grant["ended_at"].is_string(), "{grant}");
    assert_eq!(by.as_array().unwrap().len(), 1, "{by}");
    assert_eq!(
        (&by[0]["id"], &by[0]["given_by"]),
        (&json!(stands), &json!(a))
    );
    // She lets him no more, the other still does; and once he has one himself it is by that.
    let by = approves(&ben, &north().await).await.ok()["by"].clone();
    assert_eq!(by["for_id"], json!(d));
    gives(&app, &b, "chief", json!({})).await;
    let by = approves(&ben, &north().await).await.ok()["by"].clone();
    assert_eq!(by.get("for_id"), None);
    assert!(by["grants"][0]["id"].is_string());
}

/// What one grant lets him do is by that one, before what takes two together of somebody else, however tight those are.
#[tokio::test]
async fn one_that_is_enough_goes_before_several_together() {
    let app = TestApp::start(claims(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, cid, dan) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
        app.person("dan").await,
    );
    let (a, d) = (ann.account().await, dan.account().await);
    role(
        &boss,
        "whole",
        &["claims.look", "claims.approve", "claims.exempt"],
    )
    .await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    app.grant(&a, "auditor", Some(("office", NORTH))).await;
    app.grant(&d, "whole", None).await;
    let until = json!({"until": day(&app, 1)});
    let does = format!("/api/claims/{}/both", claim(&app, &cid, NORTH).await);
    stands_in(&ann, &ben, &["chief", "auditor"], until.clone()).await;
    let by = ben.post(&does, json!({})).await.ok();
    let roles = |by: &Value| {
        let all = by["grants"].as_array().unwrap().iter();
        all.map(|one| text(&one["role"])).collect::<Vec<_>>()
    };
    // The one whose role gives less first.
    assert_eq!(
        (&by["for_id"], roles(&by)),
        (&json!(a), vec!["auditor".into(), "chief".into()])
    );
    stands_in(&dan, &ben, &["whole"], until).await;
    let by = ben.post(&does, json!({})).await.ok();
    assert_eq!(
        (&by["for_id"], roles(&by)),
        (&json!(d), vec!["whole".into()])
    );
}

async fn audit(app: &TestApp, record: &str) -> Vec<Value> {
    let boss = app.admin().await;
    let at = format!("/api/audit?kind=claim&record_id={record}");
    boss.get(&at).await.ok()["data"].as_array().unwrap().clone()
}
fn of(lines: &[Value], action: &str) -> Value {
    let one = lines.iter().find(|line| line["action"] == action);
    one.unwrap_or_else(|| panic!("{action}: {lines:?}")).clone()
}
async fn given_by(app: &TestApp, grant: &str) -> Value {
    let boss = app.admin().await;
    boss.get(&format!("/api/grants/{grant}")).await.ok()["given_by"].clone()
}

/// Himself all of it, with a key all but who gave it, and with neither what was shared with him or done by the system any.
#[tokio::test]
async fn each_is_told_what_is_his_to_know_and_the_audit_says_the_rest() {
    let app = TestApp::start(claims(), &[("APP_OWN_KEYS", "on")]).await;
    let boss = app.admin().await.copied();
    let (ann, cid, dan) = (
        app.person("ann").await,
        app.person("cid").await,
        app.person("dan").await,
    );
    let a = ann.account().await;
    let until = day(&app, 3);
    let north =
        json!({"scope": "place", "place_kind": "office", "place_id": NORTH, "until": until});
    let hers = gives(&app, &a, "chief", north).await;
    let mut told = json!({"id": hers, "role": "chief", "title": "Chief", "scope": "place", "place_kind": "office", "place_id": NORTH, "below": true, "until": until, "given_by": boss.account().await});
    let one = claim(&app, &cid, NORTH).await;
    assert_eq!(
        approves(&ann, &one).await.ok()["by"],
        json!({"grants": [told]})
    );
    // With a key of hers: who gave it is not for whoever has the key. The audit says which key.
    let key = json!({"name": "her script", "until": day(&app, 30), "permissions": ["claims.look", "claims.approve"]});
    let key = ann.post("/api/me/keys", key).await.ok();
    let key = app.anyone().with_key(key["secret"].as_str().unwrap());
    told.as_object_mut().unwrap().remove("given_by");
    let two = claim(&app, &cid, NORTH).await;
    assert_eq!(
        approves(&key, &two).await.ok()["by"],
        json!({"grants": [told]})
    );
    let line = |lines: &[Value]| of(lines, "claims.post_claims_id_approve")["by"].clone();
    let (by_her, by_key) = (audit(&app, &one).await, audit(&app, &two).await);
    let (by_her, by_key) = (line(&by_her), line(&by_key));
    assert_eq!(
        (&by_her["key"], &by_key["key"]),
        (&json!(null), &json!("her script"))
    );
    assert_eq!(by_her["grants"], by_key["grants"]);
    assert_eq!(by_key["grants"][0]["given_by"], json!(boss.account().await));
    assert_eq!(by_key["stand_ins"], json!([]));
    // What was shared with him takes no grant.
    let three = claim(&app, &cid, NORTH).await;
    let share = json!({"account_id": dan.account().await, "kind": "claim", "record_id": three, "permissions": ["claims.look", "claims.approve"]});
    boss.post("/api/shares", share).await.ok();
    assert_eq!(
        approves(&dan, &three).await.ok()["by"],
        json!({"grants": []})
    );
    let nothing = json!({"grants": [], "stand_ins": [], "key": null});
    assert_eq!(line(&audit(&app, &three).await), nothing);
    // Who does not see it, or may not do it any more, is told nothing.
    let four = claim(&app, &cid, NORTH).await;
    let refused = approves(&dan, &four).await;
    refused.refused(404, "not_found");
    boss.delete(&format!("/api/grants/{hers}")).await.ok();
    approves(&ann, &four).await.refused(404, "not_found");
    approves(&key, &four).await.refused(404, "not_found");
    ann.get("/api/audit").await.refused(403, "not_allowed");
}

/// What the system does by itself: the audit says what had it do so, and that it took no grant.
#[tokio::test]
async fn the_system_does_it_by_no_grant() {
    let app = TestApp::start(claims(), &[]).await;
    let cid = app.person("cid").await;
    let one = claim(&app, &cid, NORTH).await;
    let id: Id<Claim> = one.parse().unwrap();
    let (caller, action) = (
        Caller::system("claims.close_old"),
        Action::new("claims.close_old"),
    );
    let closes = |tx: Tx| async move {
        tx.unchanged(&tx.lock(id, may(LOOK)).await?)?;
        tx.about("claim", id);
        Ok(tx.by(id))
    };
    let done = app.context().transaction(&caller, &action, closes).await;
    let by = done.unwrap();
    assert_eq!((by.for_id, by.grants.len()), (None, 0));
    let line = of(&audit(&app, &one).await, "claims.close_old");
    assert_eq!(line["way"], json!("system"));
    assert_eq!(line["by"]["grants"], json!([]));
}

/// It is read out of what is there already: to say it costs no trip.
#[tokio::test]
async fn to_say_it_costs_no_trip() {
    let app = TestApp::start(sites(), &[]).await;
    let ann = app.person("ann").await;
    let boss = app.admin().await;
    let made = json!({"name": "East", "within_id": null});
    let east = text(&boss.post("/api/sites", made).await.ok()["id"]);
    let costs = async || {
        let before = app.trips();
        let at = format!("/api/sites/{east}/sign");
        ids(&ann.post(&at, json!({})).await.ok());
        app.trips() - before
    };
    app.grant(&ann.account().await, "signer", Some(("site", &east)))
        .await;
    app.grant(&ann.account().await, "manager", Some(("site", &east)))
        .await;
    app.hears(&app).await;
    costs().await;
    let by_one = costs().await;
    app.grant(&ann.account().await, "lead", None).await;
    app.hears(&app).await;
    costs().await;
    assert_eq!((by_one, costs().await), (3, 3));
}
