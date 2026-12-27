//! One stands in for another for a time (`/api/stand-ins`, `tx.stand_in`): he may do what the other may by those roles, as the other,
//! and nothing more; grants that begin later; what is open hears of it at the moment; and those who hold a role are told by its
//! name (`tx.notify_role`).
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::{
    core::Grant,
    permissions::{InPlaceOf, StandIn, who_may},
    prelude::*,
};
use roka_testing::{Client, PASSWORD, TestApp};
use uuid::Uuid;

pub(crate) const OFFICE: Place = Place::new("office");
pub(crate) const NORTH: &str = "00000000-0000-0000-0000-000000000001";
pub(crate) const SOUTH: &str = "00000000-0000-0000-0000-000000000002";

pub(crate) const LOOK: Permission =
    Permission::new("claims.look", "See claims").in_places(&[OFFICE]);
pub(crate) const APPROVE: Permission =
    Permission::new("claims.approve", "Approve claims").in_places(&[OFFICE]);
pub(crate) const EXEMPT: Permission =
    Permission::new("claims.exempt", "Approve what is over the limit").in_places(&[OFFICE]);
const FILE: Permission = Permission::new("claims.file", "File for somebody").in_places(&[OFFICE]);

pub(crate) const CHIEF: Role = Role::new("chief", "Chief", &[LOOK, APPROVE, FILE]);
pub(crate) const AUDITOR: Role = Role::new("auditor", "Auditor", &[LOOK, EXEMPT]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum State {
    Waiting,
    Approved,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Claim {
    id: Id<Claim>,
    owner_id: Id<Account>,
    office_id: Uuid,
    state: State,
    approved_by: Option<Id<Account>>,
    approved_as: Option<Id<Account>>,
    /// By which grants.
    approved_through: Vec<Id<Grant>>,
    note: String,
}
impl Resource for Claim {
    const NAME: &'static str = "claim";
    const TABLE: &'static str = "through.claim";
    const SHAREABLE: bool = true;
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Claim::owner_id.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![OFFICE.in_column(Claim::office_id)]
    }
    fn visible() -> Rule<Self> {
        owned().or(may(LOOK))
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![approving()]
    }
    fn history() -> Option<Rule<Self>> {
        Some(may(LOOK))
    }
}

/// Nobody approves his own.
fn approving() -> Operation<Claim> {
    Operation::new("approve", may(APPROVE).and(not(owned())))
        .when(Claim::state.is(State::Waiting), "claim_not_waiting")
        .only("exempt", may(EXEMPT))
}

#[derive(Deserialize, Schema)]
struct Approve {
    exempt: Option<bool>,
}

async fn approve(
    tx: Tx,
    Path(id): Path<Id<Claim>>,
    Json(input): Json<Approve>,
) -> Result<Json<Opened<Claim>>> {
    let operation = approving().given(input.exempt.map(|_| "exempt"));
    let mut it = tx.lock(id, operation).await?;
    it.state = State::Approved;
    it.approved_by = Some(tx.account()?);
    let right = tx.by_right(id);
    it.approved_as = right.of;
    it.approved_through = right.grants;
    tx.save(&mut it).await?;
    tx.open(id).await.map(Json)
}

#[derive(Deserialize, Schema)]
struct FileOne {
    owner_id: Id<Account>,
    office_id: Uuid,
}

/// Files one for somebody else: nothing is locked here that says by whose right.
async fn file(tx: Tx, Json(input): Json<FileOne>) -> Result<Created<Claim>> {
    tx.require(FILE, OFFICE.at(input.office_id))?;
    let it = Claim {
        id: tx.new_id(),
        owner_id: input.owner_id,
        office_id: input.office_id,
        state: State::Waiting,
        approved_by: None,
        approved_as: None,
        approved_through: Vec::new(),
        note: String::new(),
    };
    tx.insert(&it).await?;
    Ok(Created(it))
}

#[derive(Deserialize, Schema)]
struct Move {
    office_id: Uuid,
}

/// It is another office's from now on.
async fn hand_on(tx: Tx, Path(id): Path<Id<Claim>>, Json(input): Json<Move>) -> Result<()> {
    let mut it = tx.lock(id, may(FILE)).await?;
    tx.require(FILE, OFFICE.at(input.office_id))?;
    it.office_id = input.office_id;
    tx.save(&mut it).await
}

/// Tells the chiefs: of one claim, of an office, or all of them.
async fn tell(tx: Tx, Json(input): Json<Tell>) -> Result<Json<i64>> {
    let notice = Notice::words("claims.told", json!({}));
    let told = match (input.claim, input.office) {
        (Some(id), _) => tx.notify_role(&CHIEF, notice.about(id)).await?,
        (None, Some(id)) => tx.notify_role(CHIEF.at(OFFICE.at(id)), notice).await?,
        (None, None) => tx.notify_role(&CHIEF, notice).await?,
    };
    Ok(Json(i64::try_from(told).unwrap()))
}

#[derive(Deserialize, Schema)]
struct Tell {
    claim: Option<Id<Claim>>,
    office: Option<Uuid>,
}

#[derive(Deserialize, Schema)]
struct Leave {
    by: Id<Account>,
    until: Timestamp,
}

/// A system that has its own rules for who stands in: here, whoever is named.
async fn on_leave(tx: Tx, Json(input): Json<Leave>) -> Result<Json<Id<StandIn>>> {
    let who = InPlaceOf {
        by: input.by,
        whom: tx.account()?,
    };
    let one = tx.stand_in(who, &[&CHIEF], tx.now(), input.until).await?;
    Ok(Json(one.id))
}
async fn back(tx: Tx, Path(id): Path<Id<StandIn>>) -> Result<()> {
    tx.stand_in_over(id).await
}

async fn who(db: Reader, Path(id): Path<Id<Claim>>) -> Result<Json<Vec<Id<Account>>>> {
    db.find(id).await?;
    who_may(&db, id, may::<Claim>(APPROVE).and(not(owned())))
        .await
        .map(Json)
}

pub(crate) fn app() -> App {
    let claims = Module::new("claims")
        .place(OFFICE)
        .shareable::<Claim>()
        .role(CHIEF)
        .role(AUDITOR)
        .notices(&["claims.told"])
        .routes([
            list(
                "/api/claims",
                SIGNED_IN,
                Listing::<Claim>::new().can(["approve"]),
            )
            .live(),
            get(
                "/api/claims/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Claim>>| db.open(id).await.map(Json),
            ),
            get("/api/claims/{id}/who", SIGNED_IN, who),
            post("/api/claims", FILE, file),
            post("/api/claims/{id}/approve", SIGNED_IN, approve).refuses(&["claim_not_waiting"]),
            post("/api/claims/{id}/hand-on", FILE, hand_on),
            post("/api/tell", SIGNED_IN, tell),
            post("/api/leave", SIGNED_IN, on_leave).refuses(roka::permissions::STANDING),
            post("/api/leave/{id}/back", SIGNED_IN, back),
        ]);
    App::new("claims", "0.1.0")
        .migrations(migrations!("through"))
        .module(claims)
        .words(r#"{"claims.told": {"en": "Something is to be looked at"}}"#)
}

pub(crate) async fn claim(app: &TestApp, owner: &Client, office: &str) -> String {
    let owner = owner.account().await;
    let sql = "INSERT INTO through.claim (id, owner_id, office_id, state) VALUES (gen_random_uuid(), $1::text::uuid, $2::text::uuid, 'waiting') RETURNING id::text";
    app.sql::<String>(sql, &[&owner, &office]).await.remove(0)
}

/// Ann is the chief of the north and stands in for nobody; Ben stands in for her for a day.
pub(crate) async fn away(app: &TestApp) -> (Client, Client, String) {
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    app.grant(&ann.account().await, "chief", Some(("office", NORTH)))
        .await;
    let it = stands_in(&ann, &ben, &["chief"], json!({"until": day(app, 1)})).await;
    (ann, ben, it)
}
pub(crate) fn day(app: &TestApp, days: i64) -> Timestamp {
    app.now() + SignedDuration::from_hours(24 * days)
}
pub(crate) async fn stands_in(
    whose: &Client,
    by: &Client,
    roles: &[&str],
    mut when: Value,
) -> String {
    when["by_id"] = json!(by.account().await);
    when["roles"] = json!(roles);
    let made = whose.post("/api/stand-ins", when).await.ok();
    made["id"].as_str().unwrap().to_owned()
}

fn can(opened: &Value) -> Vec<&str> {
    let all = opened["can"].as_array().unwrap().iter();
    all.map(|one| one["name"].as_str().unwrap()).collect()
}
pub(crate) async fn waiting(who: &Client) -> Vec<String> {
    let all = who.get("/api/claims?can=approve").await.ok();
    let all = all["data"].as_array().unwrap().iter();
    let mut all: Vec<_> = all
        .map(|one| one["id"].as_str().unwrap().to_owned())
        .collect();
    all.sort_unstable();
    all
}
pub(crate) async fn approves(who: &Client, claim: &str) -> roka_testing::Answer {
    who.post(&format!("/api/claims/{claim}/approve"), json!({}))
        .await
}

#[tokio::test]
async fn he_does_what_the_other_may_as_the_other_and_neither_approves_his_own() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let cid = app.person("cid").await;
    let one = claim(&app, &cid, NORTH).await;
    let (anns, bens) = (
        claim(&app, &ann, NORTH).await,
        claim(&app, &ben, NORTH).await,
    );
    let south = claim(&app, &cid, SOUTH).await;
    // What he sees, what waits for him, what he can do with it and who may are one.
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    let open = |id: &str| format!("/api/claims/{id}");
    assert_eq!(can(&ben.get(&open(&one)).await.ok()), ["approve"]);
    assert_eq!(can(&ben.get(&open(&anns)).await.ok()), [""; 0]);
    assert_eq!(can(&ben.get(&open(&bens)).await.ok()), [""; 0]);
    ben.get(&open(&south)).await.refused(404, "not_found");
    let may = ann.get(&format!("/api/claims/{one}/who")).await.ok();
    let admin = app.admin().await.account().await;
    let mut both = vec![ann.account().await, ben.account().await, admin];
    both.sort_unstable();
    assert_eq!(may, json!(both));
    // He is not the other: his turn is not the other's own.
    approves(&ben, &anns).await.refused(403, "not_allowed");
    approves(&ben, &bens).await.refused(403, "not_allowed");
    approves(&ben, &south).await.refused(404, "not_found");
    approves(&ben, &one).await.ok();
    approves(&ben, &one).await.refused(422, "claim_not_waiting");
    // By her right, and he did it: in the record, in its history and in the audit.
    let (a, b) = (ann.account().await, ben.account().await);
    let now = ann.get(&open(&one)).await.ok();
    assert_eq!(now["approved_by"], json!(b));
    assert_eq!(now["approved_as"], json!(a));
    let story = ann
        .get(&format!("/api/history?kind=claim&record_id={one}"))
        .await
        .ok();
    assert_eq!(story["data"][0]["account_id"], json!(a), "{story}");
    assert_eq!(story["data"][0]["acting_id"], json!(b));
    let sql = "SELECT account_id::text || ' ' || coalesce(acting_id::text, '-') FROM roka.audit WHERE action = 'claims.post_claims_id_approve' AND outcome = 'done'";
    assert_eq!(app.sql::<String>(sql, &[]).await, [format!("{a} {b}")]);
    // What no record says by whose right it was goes by the first that was asked for.
    let new = json!({"owner_id": cid.account().await, "office_id": NORTH});
    ben.post("/api/claims", new.clone()).await.ok();
    let sql = "SELECT account_id::text || ' ' || coalesce(acting_id::text, '-') FROM roka.audit WHERE action = 'claims.post_claims'";
    assert_eq!(app.sql::<String>(sql, &[]).await, [format!("{a} {b}")]);
}

#[tokio::test]
async fn what_he_may_do_himself_he_does_himself_and_no_two_rights_are_put_together() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let (cid, b) = (app.person("cid").await, ben.account().await);
    // Himself a chief in the south, and an auditor in the north.
    app.grant(&b, "chief", Some(("office", SOUTH))).await;
    app.grant(&b, "auditor", Some(("office", NORTH))).await;
    let (north, south) = (
        claim(&app, &cid, NORTH).await,
        claim(&app, &cid, SOUTH).await,
    );
    approves(&ben, &south).await.ok();
    let sql =
        "SELECT coalesce(approved_as::text, 'himself') FROM through.claim WHERE id::text = $1";
    assert_eq!(app.sql::<String>(sql, &[&south]).await, ["himself"]);
    let sql = "SELECT count(*) FROM roka.audit WHERE action = 'claims.post_claims_id_approve' AND acting_id IS NOT NULL";
    assert_eq!(app.sql::<i64>(sql, &[]).await, [0]);
    // She may approve and exempts nobody; he may exempt and not approve there.
    let opened = ben.get(&format!("/api/claims/{north}")).await.ok();
    assert_eq!(
        opened["can"],
        json!([{"name": "approve", "without": ["exempt"]}])
    );
    let at = format!("/api/claims/{north}/approve");
    let no = ben.post(&at, json!({"exempt": true})).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "field_not_yours");
    approves(&ben, &north).await.ok();
    // His own in the south is his own; that he stands in for her changes nothing of it.
    let his = claim(&app, &ben, SOUTH).await;
    approves(&ben, &his).await.refused(403, "not_allowed");
    // What a page draws its menu by has both.
    let held = ben.get("/api/me/permissions").await.ok();
    let of = |name: &str| {
        let all = held["permissions"].as_array().unwrap().iter();
        let one = all.clone().find(|p| p["name"] == name).unwrap();
        let at = usize::try_from(one["places"].as_u64().unwrap()).unwrap();
        held["places"][at]["office"].clone()
    };
    assert_eq!(of("claims.approve"), json!([NORTH, SOUTH]));
    assert_eq!(of("claims.exempt"), json!([NORTH]));
    drop(ann);
}

#[tokio::test]
async fn it_begins_and_ends_when_it_says_and_nothing_is_copied() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let cid = app.person("cid").await;
    let chief = ann.account().await;
    app.grant(&chief, "chief", Some(("office", NORTH))).await;
    let one = claim(&app, &cid, NORTH).await;
    let nothing: [String; 0] = [];
    let in_an_hour = app.now() + SignedDuration::from_hours(1);
    let at = json!({"begins_at": in_an_hour, "until": app.now() + SignedDuration::from_hours(2)});
    stands_in(&ann, &ben, &["chief"], at).await;
    assert_eq!(waiting(&ben).await, nothing);
    app.later(SignedDuration::from_mins(61));
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    app.later(SignedDuration::from_mins(60));
    assert_eq!(waiting(&ben).await, nothing);
    approves(&ben, &one).await.refused(404, "not_found");
    // What is over is there only for who asks for it.
    assert_eq!(ann.get("/api/stand-ins").await.ok()["data"], json!([]));
    let past = ann.get("/api/stand-ins?over=true").await.ok();
    assert_eq!(past["data"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn what_the_other_loses_he_has_no_more_at_the_next_request() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, it) = away(&app).await;
    let (a, cid) = (ann.account().await, app.person("cid").await);
    let one = claim(&app, &cid, NORTH).await;
    let nothing: [String; 0] = [];
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    // Taken back by either of the two, and once only; whoever is neither knows nothing of it.
    let gone = format!("/api/stand-ins/{it}");
    cid.delete(&gone).await.refused(404, "not_found");
    ben.delete(&gone).await.ok();
    assert_eq!(waiting(&ben).await, nothing);
    ann.delete(&gone).await.refused(404, "not_found");
    let until = json!({"until": day(&app, 1)});
    stands_in(&ann, &ben, &["chief"], until.clone()).await;
    // The role itself, for all who hold it.
    let role = json!({"title": "Chief", "permissions": ["claims.look"], "disabled": false});
    let all = json!({"title": "Chief", "permissions": ["claims.look", "claims.approve"], "disabled": false});
    boss.put("/api/roles/chief", role).await.ok();
    assert_eq!(waiting(&ben).await, nothing);
    boss.put("/api/roles/chief", all).await.ok();
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    // Her account: shut out she is stood in for by nobody, and is again once she is back.
    let account = |does: &str| format!("/api/accounts/{a}/{does}");
    boss.post(&account("disable"), json!({})).await.ok();
    assert_eq!(waiting(&ben).await, nothing);
    boss.post(&account("enable"), json!({})).await.ok();
    let ann = app.anyone().signed_in("ann", PASSWORD).await;
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    // Her grant.
    let grants = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let grant = grants["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert_eq!(waiting(&ben).await, nothing);
    approves(&ben, &one).await.refused(404, "not_found");
    // Given again, he has it again; what the system says is over is over.
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    assert_eq!(waiting(&ben).await, [one.as_str()]);
    let all = "SELECT id::text FROM roka_permissions.stand_in WHERE ended_at IS NULL";
    let it = app.sql::<String>(all, &[]).await.remove(0);
    let back = format!("/api/leave/{it}/back");
    ann.post(&back, json!({})).await.ok();
    ann.post(&back, json!({})).await.ok();
    assert_eq!(waiting(&ben).await, nothing);
    // Her account is closed: nothing is left of it.
    let leave = json!({"by": ben.account().await, "until": day(&app, 1)});
    ann.post("/api/leave", leave).await.ok();
    ann.post("/api/me/close", json!({})).await.ok();
    assert!(app.sql::<String>(all, &[]).await.is_empty());
}

#[tokio::test]
async fn what_he_has_by_standing_in_he_hands_to_nobody() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let ann = app.person("ann").await;
    let (ben, cid) = (app.person("ben").await, app.person("cid").await);
    let (a, b, c) = (
        ann.account().await,
        ben.account().await,
        cid.account().await,
    );
    let gives = json!({"name": "giver", "title": "Giver", "permissions": ["permissions.manage_grants", "claims.look", "claims.approve", "records.share"]});
    boss.post("/api/roles", gives).await.ok();
    app.grant(&a, "giver", None).await;
    let until = json!({"until": day(&app, 1)});
    stands_in(&ann, &ben, &["giver"], until.clone()).await;
    let one = claim(&app, &ann, NORTH).await;
    ben.get(&format!("/api/claims/{one}")).await.ok();
    // Not to be stood in for in turn, nor a grant, nor a share: each would outlive it.
    let next = json!({"by_id": c, "roles": ["giver"], "until": day(&app, 1)});
    ben.post("/api/stand-ins", next.clone())
        .await
        .refused(422, "role_not_held");
    let mut for_her = next.clone();
    for_her["for_id"] = json!(a);
    ben.post("/api/stand-ins", for_her)
        .await
        .refused(403, "not_allowed");
    let grant = json!({"account_id": c, "role": "giver", "scope": "everything"});
    let no = ben.post("/api/grants", grant).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "not_yours_to_give");
    let share =
        json!({"account_id": c, "kind": "claim", "record_id": one, "permissions": ["claims.look"]});
    ben.post("/api/shares", share.clone())
        .await
        .refused(403, "not_allowed");
    ann.post("/api/shares", share).await.ok();
    // What was shared with her is hers alone, and what she has by standing in for another too.
    let bens = claim(&app, &ben, SOUTH).await;
    ben.post("/api/shares", json!({"account_id": c, "kind": "claim", "record_id": bens, "permissions": ["claims.look"]})).await.ok();
    let dan = app.person("dan").await;
    app.grant(&c, "auditor", Some(("office", NORTH))).await;
    stands_in(&cid, &dan, &["auditor"], until.clone()).await;
    dan.get(&format!("/api/claims/{bens}"))
        .await
        .refused(404, "not_found");
    dan.get(&format!("/api/claims/{one}")).await.ok();
    let no = json!({"by_id": b, "roles": ["auditor"], "until": day(&app, 1)});
    dan.post("/api/stand-ins", no)
        .await
        .refused(422, "role_not_held");
    // Whoever gives roles everywhere says it for one who is ill, not for one who holds more than he does.
    let ill = json!({"for_id": c, "by_id": b, "roles": ["auditor"], "until": day(&app, 1)});
    ann.post("/api/stand-ins", ill.clone())
        .await
        .refused(403, "not_allowed");
    boss.post("/api/stand-ins", ill).await.ok();
    assert_eq!(
        boss.get("/api/stand-ins").await.ok()["data"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        cid.get("/api/stand-ins").await.ok()["data"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let of_b = format!("/api/stand-ins?account={b}");
    assert_eq!(
        cid.get(&of_b).await.ok()["data"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test]
async fn what_cannot_be_is_refused_and_who_looks_as_him_has_not_the_other_as_well() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, _) = away(&app).await;
    let (a, b) = (ann.account().await, ben.account().await);
    let refused = async |who: &Client, body: Value, code: &str| {
        who.post("/api/stand-ins", body).await.refused(422, code);
    };
    let until = day(&app, 1);
    let one = json!({"by_id": a, "roles": ["chief"], "until": until});
    refused(&ann, one, "stands_in_for_himself").await;
    let past = json!({"by_id": b, "roles": ["chief"], "until": app.now()});
    refused(&ann, past, "until_has_passed").await;
    let backwards =
        json!({"by_id": b, "roles": ["chief"], "begins_at": day(&app, 2), "until": until});
    refused(&ann, backwards, "until_has_passed").await;
    let other = json!({"by_id": b, "roles": ["auditor"], "until": until});
    refused(&ann, other, "role_not_held").await;
    let admin = json!({"by_id": b, "roles": ["administrator"], "until": until});
    refused(&boss, admin, "role_not_to_stand_in").await;
    let nobody = json!({"by_id": Uuid::from_u128(7), "roles": ["chief"], "until": until});
    refused(&ann, nobody, "account_unknown").await;
    // Whoever looks as Ben sees what is Ben's: of three nobody could say who let it be done.
    let cid = app.person("cid").await;
    let one = claim(&app, &cid, NORTH).await;
    ben.get(&format!("/api/claims/{one}")).await.ok();
    let look = json!({"why": "he sees nothing"});
    boss.post(&format!("/api/accounts/{b}/look"), look)
        .await
        .ok();
    boss.get(&format!("/api/claims/{one}"))
        .await
        .refused(404, "not_found");
}

#[tokio::test]
async fn a_grant_may_begin_later() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, cid) = (app.person("ann").await, app.person("cid").await);
    let a = ann.account().await;
    let one = claim(&app, &cid, NORTH).await;
    let give = |begins: Option<Timestamp>, until: Option<Timestamp>| json!({"account_id": a, "role": "chief", "scope": "place", "place_kind": "office", "place_id": NORTH, "begins_at": begins, "until": until});
    let hour = SignedDuration::from_hours(1);
    let (begins, until) = (app.now() + hour, app.now() + hour * 2);
    boss.post("/api/grants", give(Some(until), Some(begins)))
        .await
        .refused(422, "until_has_passed");
    let given = boss
        .post("/api/grants", give(Some(begins), Some(until)))
        .await
        .ok();
    assert_eq!(given["begins_at"], json!(begins));
    let nothing: [String; 0] = [];
    assert_eq!(waiting(&ann).await, nothing);
    // The administrator may always.
    let may = format!("/api/claims/{one}/who");
    let who = async || cid.get(&may).await.ok().as_array().unwrap().len();
    assert_eq!(who().await, 1);
    // Given anew it begins at once. What is to begin later would then take what he has now.
    boss.post("/api/grants", give(None, Some(until))).await.ok();
    assert_eq!(waiting(&ann).await, [one.as_str()]);
    boss.post("/api/grants", give(Some(begins), None))
        .await
        .refused(422, "held_already");
    let grants = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let grant = grants["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    boss.post("/api/grants", give(Some(begins), Some(until)))
        .await
        .ok();
    app.later(hour);
    assert_eq!(waiting(&ann).await, [one.as_str()]);
    assert_eq!(who().await, 2);
    app.later(hour);
    assert_eq!(waiting(&ann).await, nothing);
}

/// What a page has open is sent again at the very moment, by the clock and by what is done.
#[tokio::test]
async fn what_is_open_hears_of_it_at_once() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let (a, cid) = (ann.account().await, app.person("cid").await);
    claim(&app, &cid, NORTH).await;
    let soon = Duration::from_secs(5);
    let mut open = ben.live("/api/claims").await;
    let mut menu = ben.live("/api/me/permissions").await;
    let how_many = |said: Option<Value>| said.unwrap()["data"].as_array().unwrap().len();
    let has = |said: Option<Value>| said.unwrap()["permissions"].as_array().unwrap().len();
    assert_eq!(how_many(open.next(soon).await), 0);
    assert_eq!(has(menu.next(soon).await), 0);
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    let second = SignedDuration::from_secs(1);
    let when = json!({"begins_at": app.now() + second * 3, "until": app.now() + second * 6});
    let begun = std::time::Instant::now();
    stands_in(&ann, &ben, &["chief"], when).await;
    // Heard of, and asked again: nothing is another yet. The clock of a test stands; what is open wakes by itself all the same.
    tokio::time::sleep(Duration::from_secs(2)).await;
    app.later(second * 3);
    assert_eq!(how_many(open.next(soon).await), 1);
    assert_eq!(has(menu.next(soon).await), 3);
    app.later(second * 3);
    assert_eq!(how_many(open.next(soon).await), 0);
    assert_eq!(has(menu.next(soon).await), 0);
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
    // By what is done: of whom he stands in for too.
    stands_in(&ann, &ben, &["chief"], json!({"until": day(&app, 1)})).await;
    assert_eq!(how_many(open.next(soon).await), 1);
    let grants = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let grant = grants["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert_eq!(how_many(open.next(soon).await), 0);
}

/// Who holds a role is told by its name, wherever he holds it, and who stands in for him.
#[tokio::test]
async fn those_who_hold_a_role_are_told_by_its_name() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let (cid, dan) = (app.person("cid").await, app.person("dan").await);
    let all = app.person("all").await;
    app.grant(&all.account().await, "chief", None).await;
    app.grant(&cid.account().await, "chief", Some(("office", SOUTH)))
        .await;
    // He sees the north, and by another role.
    app.grant(&dan.account().await, "auditor", None).await;
    app.grant(&cid.account().await, "auditor", None).await;
    let (program, _) = app.program("robot").await;
    let one = claim(&app, &dan, NORTH).await;
    let tell = async |what: Value| dan.post("/api/tell", what).await.ok();
    assert_eq!(tell(json!({"claim": one})).await, json!(3));
    assert_eq!(tell(json!({"office": NORTH})).await, json!(3));
    assert_eq!(tell(json!({"office": SOUTH})).await, json!(2));
    assert_eq!(tell(json!({})).await, json!(4));
    let told = async |who: &Client| {
        let id = who.account().await;
        let sql = "SELECT count(*) FROM roka_notices.notice WHERE account_id::text = $1";
        app.sql::<i64>(sql, &[&id]).await[0]
    };
    let each = [
        told(&ann).await,
        told(&ben).await,
        told(&cid).await,
        told(&all).await,
        told(&dan).await,
    ];
    assert_eq!(each, [3, 3, 2, 4, 0]);
    // Nobody: it is said how many, and whoever says it decides.
    app.sql::<i64>(
        "WITH gone AS (UPDATE roka_permissions.grant SET ended_at = now() WHERE role = 'chief' RETURNING 1) SELECT count(*) FROM gone",
        &[],
    )
    .await;
    assert_eq!(tell(json!({"claim": one})).await, json!(0));
    drop(program);
}

/// Taken back while he does it: whoever comes first is right, and nothing is done after it by a right that is gone.
#[tokio::test]
async fn at_once_and_after_a_restart_it_is_as_it_was_said() {
    let app = TestApp::start(app(), &[]).await;
    app.admin().await;
    let (ann, ben, it) = away(&app).await;
    let cid = app.person("cid").await;
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(claim(&app, &cid, NORTH).await);
    }
    // Another instance, as after a restart: nothing of it is in memory only.
    let other = app.again(self::app(), &[]).await;
    let there = other.anyone().signed_in("ben", PASSWORD).await;
    assert_eq!(waiting(&there).await.len(), 8);
    let both = at_once(&ann, [&ben, &there], &it, &ids).await;
    assert!(
        both.iter().all(|status| [200, 404].contains(status)),
        "{both:?}"
    );
    let sql = "SELECT count(*) FROM through.claim WHERE state = 'approved'";
    let done = both.iter().filter(|status| **status == 200).count();
    assert_eq!(
        app.sql::<i64>(sql, &[]).await,
        [i64::try_from(done).unwrap()]
    );
    let nothing: [String; 0] = [];
    assert_eq!(waiting(&ben).await, nothing);
    assert_eq!(waiting(&there).await, nothing);
}

/// He approves all of them, on either instance, while she takes it back.
async fn at_once(ann: &Client, ben: [&Client; 2], it: &str, claims: &[String]) -> Vec<u16> {
    let mut all = tokio::task::JoinSet::new();
    for (claim, ben) in claims.iter().zip(ben.into_iter().cycle()) {
        let (ben, claim) = (ben.copied(), claim.clone());
        all.spawn(async move { approves(&ben, &claim).await.status });
    }
    ann.delete(&format!("/api/stand-ins/{it}")).await.ok();
    all.join_all().await
}
