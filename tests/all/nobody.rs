//! One does what is another's where nobody is there whose it would be; and who holds something in a place is told to whoever asks.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::{
    permissions::{who_holds, who_may},
    prelude::*,
};
use roka_testing::{Client, TestApp, json};

const HALL: Place = Place::new("hall");
const PASS: Permission = Permission::new("wishes.pass", "Pass a wish").in_places(&[HALL]);
const PASS_INSTEAD: Permission = Permission::new(
    "wishes.pass_instead",
    "Pass one where nobody is whose it is",
);
const OPEN: Permission = Permission::new("wishes.open", "Open what is got").in_places(&[HALL]);
const HEAD: Role = Role::new("head", "Runs a hall", &[PASS, OPEN]);
const KEEPER: Role = Role::new("keeper", "Has the keys of a hall", &[OPEN]);
const DEPUTY: Role = Role::new("deputy", "Takes the place of a head", &[PASS_INSTEAD]);

/// A place that is a record itself: what a rule looks up of it is no statement of one's own over it.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hall {
    id: Id<Hall>,
    name: String,
}
impl Resource for Hall {
    const NAME: &'static str = "hall_of_wishes";
    const TABLE: &'static str = "through.hall";
    fn visible() -> Rule<Self> {
        nobody()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Wish {
    id: Id<Wish>,
    hall_id: Id<Wish>,
    made_by: Id<Account>,
    passed: bool,
}
impl Resource for Wish {
    const NAME: &'static str = "wish";
    const TABLE: &'static str = "through.wish";
    const SHAREABLE: bool = true;
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Wish::made_by.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HALL.in_column(Wish::hall_id)]
    }
    fn visible() -> Rule<Self> {
        may(PASS).or(may_anywhere(PASS_INSTEAD))
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![passing()]
    }
}

/// Whoever made it does not pass it: where he alone could, nobody could.
fn passing() -> Operation<Wish> {
    let nobody_else = nobody_holds(PASS, [Wish::made_by.into()]);
    let his = may(PASS).and(not(Wish::made_by.is_caller()));
    Operation::new("pass", his.or(may(PASS_INSTEAD).and(nobody_else)))
}

/// What is got for a wish. It lies in no hall itself: whoever may pass the wish it is for may get it, with a key to anything.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Gift {
    id: Id<Gift>,
    wish_id: Id<Wish>,
    got: bool,
}
impl Resource for Gift {
    const NAME: &'static str = "gift";
    const TABLE: &'static str = "through.gift";
    fn visible() -> Rule<Self> {
        along(Gift::wish_id)
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![getting()]
    }
}
fn getting() -> Operation<Gift> {
    let another_s = may(PASS).and(not(owned()));
    let his = along_only(Gift::wish_id, another_s).and(may_anywhere(OPEN));
    Operation::new("get", his).unaddressed()
}

async fn pass(tx: Tx, Path(id): Path<Id<Wish>>) -> Result<()> {
    let mut one = tx.lock(id, passing()).await?;
    one.passed = true;
    tx.save(&mut one).await
}

/// The same asked by the system.
async fn of_the_system(db: Reader, Path(id): Path<Id<Wish>>) -> Result<Json<bool>> {
    let nobody = nobody_holds(PASS, []).and(Wish::id.is(id));
    Ok(Json(!db.find_all(nobody).await?.is_empty()))
}

async fn may_pass(db: Reader, Path(id): Path<Id<Wish>>) -> Result<Json<Vec<Id<Account>>>> {
    let instead = may(PASS_INSTEAD).and(nobody_holds(PASS, [Wish::made_by.into()]));
    who_may(&db, id, instead).await.map(Json)
}

#[derive(Deserialize, Schema)]
struct Where {
    hall: Option<Id<Wish>>,
}
async fn heads(db: Reader, Query(asked): Query<Where>) -> Result<Json<Vec<Vec<Id<Account>>>>> {
    let over: Scope = asked
        .hall
        .map_or(Scope::Everything, |hall| HALL.at(hall).into());
    Ok(Json(vec![
        who_holds(&db, PASS, over.clone()).await?,
        who_holds(&db, &HEAD, over).await?,
    ]))
}

fn wishes() -> App {
    let module = Module::new("wishes")
        .resource::<Hall>()
        .resource::<Wish>()
        .reminder(Reminder::new(
            "wishes.waits",
            Wish::passed.is(false),
            passing(),
        ))
        .resource::<Gift>()
        .reminder(Reminder::new("gifts.waits", Gift::got.is(false), getting()))
        .shareable::<Wish>()
        .nested_place(HALL, "SELECT id, within_id FROM through.hall")
        .role(HEAD)
        .role(DEPUTY)
        .role(KEEPER)
        .routes([
            list(
                "/api/wishes",
                SIGNED_IN,
                Listing::<Wish>::new().can(["pass"]),
            ),
            post("/api/wishes/{id}/pass", SIGNED_IN, pass),
            get("/api/wishes/{id}/nobody", SIGNED_IN, of_the_system),
            get("/api/wishes/{id}/deputies", SIGNED_IN, may_pass),
            get("/api/heads", SIGNED_IN, heads),
        ]);
    App::new("wishes", "0.1.0")
        .migrations(migrations!("through"))
        .words(
            r#"{
                "wishes.waits": {"en": "A wish is to be passed"},
                "gifts.waits": {"en": "A gift is to be got"}
            }"#,
        )
        .module(module)
}

struct Halls {
    app: TestApp,
    /// The house, a floor in it, and another house.
    house: String,
    floor: String,
    other: String,
}

impl Halls {
    async fn open() -> Self {
        let app = TestApp::start(wishes(), &[]).await;
        let sql = "WITH house AS (INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'house') RETURNING id), other AS (INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'other') RETURNING id), floor AS (INSERT INTO through.hall SELECT gen_random_uuid(), id, 'floor' FROM house RETURNING id) SELECT ARRAY[house.id::text, floor.id::text, other.id::text] FROM house, floor, other";
        let mut all = app.sql::<Vec<String>>(sql, &[]).await.remove(0).into_iter();
        let mut next = || all.next().unwrap();
        Self {
            house: next(),
            floor: next(),
            other: next(),
            app,
        }
    }
    /// A wish of somebody, in a hall.
    async fn wish(&self, by: &str, hall: &str) -> String {
        let made_by: uuid::Uuid = by.parse().unwrap();
        let hall: uuid::Uuid = hall.parse().unwrap();
        let sql = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, $2) RETURNING id::text";
        self.app.sql(sql, &[&hall, &made_by]).await.remove(0)
    }
}

/// What the list says he can pass, by their ids; he is reminded of the same.
async fn can_pass(who: &Client) -> Vec<String> {
    let ids = async |from: &str, field: &str| {
        let all = who.get(from).await.ok();
        let all = all["data"].as_array().unwrap().iter();
        let mut ids: Vec<_> = all
            .map(|one| one[field].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    let listed = ids("/api/wishes?can=pass", "id").await;
    assert_eq!(ids("/api/me/reminders", "record_id").await, listed);
    listed
}
fn sorted<const N: usize>(ids: [&String; N]) -> Vec<String> {
    let mut ids: Vec<_> = ids.into_iter().cloned().collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn a_deputy_does_what_is_a_head_s_only_where_no_head_is() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, bob, dan) = (
        app.person("ann").await,
        app.person("bob").await,
        app.person("dan").await,
    );
    app.grant(&dan.account().await, "deputy", None).await;
    let (ann_id, bob_id) = (ann.account().await, bob.account().await);
    let (floor, other) = (
        halls.wish(&bob_id, &halls.floor).await,
        halls.wish(&bob_id, &halls.other).await,
    );
    let path = |id: &str, end: &str| format!("/api/wishes/{id}/{end}");
    // The administrator holds all and is always there: he counts for nobody.
    assert_eq!(can_pass(&dan).await, sorted([&floor, &other]));

    // Ann runs the house, and by that what is in it.
    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));
    let refused = dan.post(&path(&floor, "pass"), json!({})).await;
    refused.refused(403, "not_allowed");
    // The system hears the same as everybody.
    let sees = async |id: &str| ann.get(&path(id, "nobody")).await.ok();
    assert_eq!(sees(&floor).await, false);
    let deputies = async |id: &str| ann.get(&path(id, "deputies")).await.ok();
    assert_eq!(deputies(&floor).await, json!([]));

    // Away, she is not there; back again, she is.
    let admin = app.admin().await;
    let shut = async |how: &str| {
        let to = format!("/api/accounts/{ann_id}/{how}");
        admin.post(&to, json!({})).await.ok()
    };
    shut("disable").await;
    assert_eq!(can_pass(&dan).await, sorted([&floor, &other]));
    dan.post(&path(&floor, "pass"), json!({})).await.ok();
    shut("enable").await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));

    // It is her own wish, and she alone could pass it: she is not counted.
    let hers = halls.wish(&ann_id, &halls.floor).await;
    assert_eq!(can_pass(&dan).await, sorted([&hers, &other]));

    // Over everything, over what is his own, and over what was shared with him.
    app.grant(&bob_id, "head", None).await;
    // Of all but the one Bob made himself.
    assert_eq!(can_pass(&dan).await, sorted([&other]));
    app.revoke(&bob_id, "head").await;
    let own = json!({"account_id": bob_id, "role": "head", "scope": "own"});
    admin.post("/api/grants", own).await.ok();
    // The other is Bob's own, and he made it.
    assert_eq!(can_pass(&dan).await, sorted([&hers, &other]));
    let share = "INSERT INTO roka.share (account_id, kind, record_id, permissions, given_at) VALUES ($1, 'wish', $2::text::uuid, '{wishes.pass}', now()) RETURNING 1";
    let to: uuid::Uuid = bob_id.parse().unwrap();
    app.sql::<i32>(share, &[&to, &hers]).await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));

    // Two heads of one hall: whoever of them made it, the other is there.
    app.revoke(&bob_id, "head").await;
    let there = Some(("hall", halls.other.as_str()));
    app.grant(&bob_id, "head", there).await;
    app.grant(&ann_id, "head", there).await;
    let of_ann = halls.wish(&ann_id, &halls.other).await;
    assert_eq!(can_pass(&dan).await, Vec::<String>::new());
    app.revoke(&bob_id, "head").await;
    assert_eq!(can_pass(&dan).await, sorted([&of_ann]));
}

#[tokio::test]
async fn who_holds_something_in_a_place_is_told_by_permission_and_by_role() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    let (ann_id, bob_id) = (ann.account().await, bob.account().await);
    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    app.grant(&bob_id, "head", Some(("hall", &halls.floor)))
        .await;
    let admin = app.admin().await.account().await;
    let asked = async |hall: Option<&String>| {
        let at = hall.map_or_else(String::new, |hall| format!("?hall={hall}"));
        ann.get(&format!("/api/heads{at}")).await.ok()
    };
    // By the permission the administrator has it too; by the role, those who were given it, there or around it.
    let with = |ids: &[&String]| {
        let mut all: Vec<_> = ids.iter().map(|id| (*id).clone()).collect();
        all.sort();
        all
    };
    let all = json!([with(&[&admin, &ann_id, &bob_id]), with(&[&ann_id, &bob_id])]);
    assert_eq!(asked(Some(&halls.floor)).await, all);
    let of_the_house = json!([with(&[&admin, &ann_id]), with(&[&ann_id])]);
    assert_eq!(asked(Some(&halls.house)).await, of_the_house);
    assert_eq!(asked(Some(&halls.other)).await, json!([[admin], []]));
    assert_eq!(asked(None).await, json!([[admin], []]));
}

#[tokio::test]
async fn the_administrator_is_reminded_only_of_what_falls_to_nobody_else() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, admin) = (app.person("ann").await, app.admin().await);
    let (ann_id, bob_id) = (ann.account().await, app.person("bob").await.account().await);
    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    halls.wish(&bob_id, &halls.floor).await;
    let elsewhere = halls.wish(&bob_id, &halls.other).await;
    // Ann alone could pass this one, and made it.
    let hers = halls.wish(&ann_id, &halls.floor).await;
    let reminded = async || {
        let all = admin.get("/api/me/reminders").await.ok();
        let all = all["data"].as_array().unwrap().iter();
        let mut all: Vec<_> = all
            .map(|one| one["record_id"].as_str().unwrap().to_owned())
            .collect();
        all.sort();
        all
    };
    assert_eq!(reminded().await, sorted([&elsewhere, &hers]));
    // He can pass them all the same.
    let can = admin.get("/api/wishes?can=pass").await.ok();
    assert_eq!(can["data"].as_array().unwrap().len(), 3);
    // What he is given by name is his as it is anybody's.
    app.grant(&ann_id, "administrator", None).await;
    let given = json!({"account_id": admin.account().await, "role": "head", "scope": "place", "place_kind": "hall", "place_id": halls.house});
    ann.post("/api/grants", given).await.ok();
    assert_eq!(reminded().await.len(), 3);
}

#[tokio::test]
async fn what_is_ruled_by_the_record_it_names_falls_to_the_administrator_where_nobody_may_there() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, admin) = (app.person("ann").await, app.admin().await);
    let (ann_id, bob_id) = (ann.account().await, app.person("bob").await.account().await);
    // She runs the house and nothing of the other, and does not get what she wished for herself.
    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    let gift = async |by: &str, hall: &str| {
        let wish: uuid::Uuid = halls.wish(by, hall).await.parse().unwrap();
        let sql = "INSERT INTO through.gift (wish_id) VALUES ($1) RETURNING id::text";
        app.sql::<String>(sql, &[&wish]).await.remove(0)
    };
    let here = gift(&bob_id, &halls.floor).await;
    let elsewhere = gift(&bob_id, &halls.other).await;
    let hers = gift(&ann_id, &halls.floor).await;
    let reminded = async |who: &Client| {
        let all = who.get("/api/me/reminders").await.ok();
        let all = all["data"].as_array().unwrap().iter();
        let gifts = all.filter(|one| one["kind"] == "gifts.waits");
        let mut ids: Vec<_> = gifts
            .map(|one| one["record_id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(reminded(&ann).await, sorted([&here]));
    assert_eq!(reminded(admin).await, sorted([&elsewhere, &hers]));
    // That somebody has one of the two rights is not enough.
    app.grant(&bob_id, "keeper", house).await;
    app.revoke(&ann_id, "head").await;
    assert_eq!(reminded(admin).await, sorted([&here, &elsewhere, &hers]));
}
