#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::{
    core::{Action, Caller, HangsOn},
    permissions::{who_holds, who_may},
    prelude::*,
};
use roka_testing::{Client, TestApp, json};

pub(crate) const HALL: Place = Place::new("hall");
pub(crate) const PASS: Permission =
    Permission::new("wishes.pass", "Pass a wish").in_places(&[HALL]);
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
pub(crate) struct Wish {
    pub(crate) id: Id<Wish>,
    pub(crate) hall_id: Id<Wish>,
    pub(crate) made_by: Id<Account>,
    pub(crate) passed: bool,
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

pub(crate) fn passes() -> Rule<Wish> {
    let nobody_else = nobody_holds(PASS, [Wish::made_by.into()]);
    let his = may(PASS).and(not(Wish::made_by.is_caller()));
    his.or(may(PASS_INSTEAD).and(nobody_else))
}
fn passing() -> Operation<Wish> {
    Operation::new("pass", passes())
}

/// What is got for a wish. It lies in no hall itself: whoever may pass the wish it is for may get it, with a key to anything.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Gift {
    pub(crate) id: Id<Gift>,
    pub(crate) wish_id: Id<Wish>,
    pub(crate) got: bool,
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
pub(crate) fn gets() -> Rule<Gift> {
    let another_s = may(PASS).and(not(owned()));
    along_only(Gift::wish_id, another_s).and(may_anywhere(OPEN))
}
fn getting() -> Operation<Gift> {
    Operation::new("get", gets()).unaddressed()
}

async fn pass(tx: Tx, Path(id): Path<Id<Wish>>) -> Result<()> {
    let mut one = tx.lock(id, passing()).await?;
    one.passed = true;
    tx.save(&mut one).await
}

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

pub(crate) fn wishes() -> App {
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

pub(crate) struct Halls {
    pub(crate) app: TestApp,
    pub(crate) house: String,
    pub(crate) floor: String,
    pub(crate) other: String,
}

impl Halls {
    async fn open() -> Self {
        Self::of(wishes()).await
    }
    pub(crate) async fn of(app: App) -> Self {
        let app = TestApp::start(app, &[]).await;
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
    async fn wish(&self, by: &str, hall: &str) -> String {
        let made_by: uuid::Uuid = by.parse().unwrap();
        let hall: uuid::Uuid = hall.parse().unwrap();
        let sql = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, $2) RETURNING id::text";
        self.app.sql(sql, &[&hall, &made_by]).await.remove(0)
    }
}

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
    assert_eq!(can_pass(&dan).await, sorted([&floor, &other]));

    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));
    let refused = dan.post(&path(&floor, "pass"), json!({})).await;
    refused.refused(403, "not_allowed");
    let sees = async |id: &str| ann.get(&path(id, "nobody")).await.ok();
    assert_eq!(sees(&floor).await, false);
    let deputies = async |id: &str| ann.get(&path(id, "deputies")).await.ok();
    assert_eq!(deputies(&floor).await, json!([]));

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

    let hers = halls.wish(&ann_id, &halls.floor).await;
    assert_eq!(can_pass(&dan).await, sorted([&hers, &other]));

    app.grant(&bob_id, "head", None).await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));
    app.revoke(&bob_id, "head").await;
    let own = json!({"account_id": bob_id, "role": "head", "scope": "own"});
    admin.post("/api/grants", own).await.ok();
    assert_eq!(can_pass(&dan).await, sorted([&hers, &other]));
    let share = "INSERT INTO roka.share (account_id, kind, record_id, permissions, given_at) VALUES ($1, 'wish', $2::text::uuid, '{wishes.pass}', now()) RETURNING 1";
    let to: uuid::Uuid = bob_id.parse().unwrap();
    app.sql::<i32>(share, &[&to, &hers]).await;
    assert_eq!(can_pass(&dan).await, sorted([&other]));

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
    let can = admin.get("/api/wishes?can=pass").await.ok();
    assert_eq!(can["data"].as_array().unwrap().len(), 3);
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
    app.grant(&bob_id, "keeper", house).await;
    app.revoke(&ann_id, "head").await;
    assert_eq!(reminded(admin).await, sorted([&here, &elsewhere, &hers]));
}

impl Halls {
    async fn by_hand(&self, sql: &str, about: &str) {
        let about: uuid::Uuid = about.parse().unwrap();
        assert_eq!(self.app.sql::<i32>(sql, &[&about]).await, [1], "{sql}");
    }
}

#[tokio::test]
async fn whatever_alters_who_holds_what_counts_from_the_next_request_on_an_instance_that_hears_nothing()
 {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, dan) = (app.person("ann").await, app.person("dan").await);
    let (ann_id, dan_id) = (ann.account().await, dan.account().await);
    app.grant(&dan_id, "deputy", None).await;
    let floor = halls.wish(&dan_id, &halls.floor).await;
    let other = app.again(wishes(), &[]).await;
    let there = other.anyone().in_session(&dan.session());
    let (nobody, somebody) = (vec![floor], Vec::new());
    assert_eq!(can_pass(&there).await, nobody);

    let house = Some(("hall", halls.house.as_str()));
    app.grant(&ann_id, "head", house).await;
    assert_eq!(can_pass(&there).await, somebody);

    let pause = "INSERT INTO roka_permissions.pause (id, account_id, why, begun_at) VALUES (gen_random_uuid(), $1, 'away', '2026-12-31') RETURNING 1";
    halls.by_hand(pause, &ann_id).await;
    assert_eq!(can_pass(&there).await, nobody);
    app.sql::<i32>("TRUNCATE roka_permissions.pause", &[]).await;
    assert_eq!(can_pass(&there).await, somebody);
    let back = "UPDATE roka_permissions.pause SET ended_at = '2027-01-01' WHERE account_id = $1 RETURNING 1";
    let shut = "UPDATE roka_accounts.account SET state = 'disabled' WHERE id = $1 RETURNING 1";
    let open = "UPDATE roka_accounts.account SET state = 'active' WHERE id = $1 RETURNING 1";
    let role = "UPDATE roka_permissions.role SET permissions = '{}' WHERE name = 'head' AND $1::uuid IS NOT NULL RETURNING 1";
    let again = "UPDATE roka_permissions.role SET permissions = '{wishes.pass}' WHERE name = 'head' AND $1::uuid IS NOT NULL RETURNING 1";
    let gone = "DELETE FROM roka_permissions.grant WHERE account_id = $1 RETURNING 1";
    for (sql, can) in [
        (pause, &nobody),
        (back, &somebody),
        (shut, &nobody),
        (open, &somebody),
        (role, &nobody),
        (again, &somebody),
        (gone, &nobody),
    ] {
        halls.by_hand(sql, &ann_id).await;
        assert_eq!(&can_pass(&there).await, can, "{sql}");
        assert_eq!(&can_pass(&dan).await, can, "{sql}");
    }
}

#[tokio::test]
async fn who_holds_what_is_known_anew_where_a_table_of_it_is_emptied_at_once() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    let (ann_id, bob_id) = (ann.account().await, bob.account().await);
    app.grant(&ann_id, "head", None).await;
    let until = app.now() + jiff::SignedDuration::from_hours(24);
    let stands_in = json!({"for_id": ann_id, "by_id": bob_id, "roles": ["head"], "until": until});
    let admin = app.admin().await;
    admin.post("/api/stand-ins", stands_in).await.ok();
    let there = app.again(wishes(), &[]).await;
    let there = there.anyone().in_session(&ann.session());
    let heads = async || {
        let all = there.get("/api/heads").await.ok();
        all[1].as_array().unwrap().len()
    };
    let by_hand = app.owner_connection().await;
    for (table, left) in [("stand_in", 1), ("\"grant\"", 0)] {
        assert_eq!(heads().await, 2, "{table}");
        let empties = format!(
            "CREATE TEMP TABLE was AS TABLE roka_permissions.{table}; TRUNCATE roka_permissions.{table} CASCADE"
        );
        by_hand.batch_execute(&empties).await.unwrap();
        assert_eq!(heads().await, left, "{table}");
        let again = format!("INSERT INTO roka_permissions.{table} TABLE was; DROP TABLE was");
        by_hand.batch_execute(&again).await.unwrap();
    }
    let mark = "SELECT roles::text FROM roka.in_memory";
    let before = app.sql::<String>(mark, &[]).await;
    let empties = "TRUNCATE roka_permissions.role CASCADE";
    by_hand.batch_execute(empties).await.unwrap();
    assert_ne!(app.sql::<String>(mark, &[]).await, before);
    assert_eq!(heads().await, 0);
}

#[tokio::test]
async fn who_holds_what_begins_and_ends_by_the_clock_and_goes_with_a_place_that_moves() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let (ann, dan) = (app.person("ann").await, app.person("dan").await);
    let (ann_id, dan_id) = (ann.account().await, dan.account().await);
    app.grant(&dan_id, "deputy", None).await;
    let (floor, elsewhere) = (
        halls.wish(&dan_id, &halls.floor).await,
        halls.wish(&dan_id, &halls.other).await,
    );
    let day = |days: i64| app.now() + jiff::SignedDuration::from_hours(24 * days);
    let given = json!({"account_id": ann_id, "role": "head", "scope": "place", "place_kind": "hall", "place_id": halls.house, "begins_at": day(1), "until": day(4)});
    let admin = app.admin().await;
    admin.post("/api/grants", given).await.ok();
    assert_eq!(can_pass(&dan).await, sorted([&floor, &elsewhere]));
    let a_day = jiff::SignedDuration::from_hours(24);
    app.later(a_day);
    assert_eq!(can_pass(&dan).await, sorted([&elsewhere]));

    let away = json!({"account_id": ann_id, "until": day(1)});
    admin.post("/api/pauses", away).await.ok();
    assert_eq!(can_pass(&dan).await, sorted([&floor, &elsewhere]));
    app.later(a_day);
    assert_eq!(can_pass(&dan).await, sorted([&elsewhere]));

    let moves = async |within: &str| {
        let ids: Vec<uuid::Uuid> = vec![halls.floor.parse().unwrap(), within.parse().unwrap()];
        let (caller, action) = (Caller::system("test"), Action::new("test"));
        let moved = app.context().transaction(&caller, &action, |tx| {
            let ids = ids.clone();
            async move {
                let sql = "UPDATE through.hall SET within_id = $2 WHERE id = $1";
                let whole = tx.unchecked("a hall has no way of its own to move");
                whole.execute(sql, &[&ids[0], &ids[1]]).await?;
                tx.places_moved();
                Ok(())
            }
        });
        moved.await.unwrap();
    };
    moves(&halls.other).await;
    assert_eq!(can_pass(&dan).await, sorted([&floor, &elsewhere]));
    moves(&halls.house).await;
    assert_eq!(can_pass(&dan).await, sorted([&elsewhere]));

    app.later(a_day);
    app.later(a_day);
    assert_eq!(can_pass(&dan).await, sorted([&floor, &elsewhere]));
}

#[tokio::test]
async fn what_is_given_while_somebody_is_at_work_counts_for_the_next() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let ann = app.person("ann").await.account().await;
    let floor = halls.wish(&ann, &halls.floor).await;
    let (wish, his): (Id<Wish>, Id<Account>) = (
        Id::new(floor.parse().unwrap()),
        Id::new(ann.parse().unwrap()),
    );
    let house = HALL.at(halls.house.parse::<uuid::Uuid>().unwrap());
    let (caller, action) = (Caller::system("test"), Action::new("test"));
    let (house, app, at) = (&house, &app, halls.house.as_str());
    let is_nobody_s = async |db: &Reader| {
        let nobody = nobody_holds(PASS, []).and(Wish::id.is(wish));
        db.find_all(nobody).await.map(|all| !all.is_empty())
    };
    let seen = app
        .context()
        .transaction(&caller, &action, |tx| async move {
            let before = is_nobody_s(&tx).await?;
            app.grant(&his.to_string(), "head", Some(("hall", at)))
                .await;
            let meanwhile = is_nobody_s(&tx).await?;
            app.revoke(&his.to_string(), "head").await;
            Ok((before, meanwhile))
        });
    assert_eq!(seen.await.unwrap(), (true, true));

    let seen = app
        .context()
        .transaction(&caller, &action, |tx| async move {
            let before = is_nobody_s(&tx).await?;
            tx.grant(his, &HEAD, *house).await?;
            let given = is_nobody_s(&tx).await?;
            Err::<(), _>(anyhow::anyhow!("{before} {given}").into())
        });
    let undone = seen.await.unwrap_err();
    assert!(format!("{undone:?}").contains("true false"), "{undone:?}");
    let db = Reader::begin(app.context(), caller.clone(), action.clone());
    assert!(is_nobody_s(&db.await.unwrap()).await.unwrap());
}

#[tokio::test]
async fn what_was_shared_does_not_count_while_all_he_holds_is_paused() {
    let halls = Halls::open().await;
    let app = &halls.app;
    let boss = app.admin().await;
    let ann = app.person("ann").await.account().await;
    let wish = halls.wish(&boss.account().await, &halls.floor).await;
    let share = json!({"account_id": ann, "kind": "wish", "record_id": wish, "permissions": ["wishes.pass"]});
    boss.post("/api/shares", share).await.ok();
    let hers = async || {
        let those = [Id::<Account>::new(ann.parse().unwrap())];
        let (cx, action) = (app.context(), Action::new("test"));
        let db = Reader::begin_for_many(cx, action, Some(&those));
        let db = db.await.unwrap();
        let mut params = roka::core::Params::default();
        let rule = db.says(&may::<Wish>(PASS), "through.wish.", &mut params);
        let sql =
            "SELECT him.id FROM through.wish CROSS JOIN {him} WHERE {visible:wish} AND {rule:may}";
        let rules = [("may", &rule)];
        let all = db.all_of_many::<Whose>(sql, &rules, params).await;
        let all = all.unwrap().unwrap().into_iter();
        all.map(|one| one.id.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(hers().await, [ann.as_str()]);
    let pause = json!({"account_id": ann, "why": "looked into"});
    boss.post("/api/pauses", pause).await.ok();
    assert!(hers().await.is_empty());
}
#[derive(Record)]
struct Whose {
    id: Id<Account>,
}

#[test]
fn a_rule_says_by_itself_what_it_hangs_on() {
    let open: Rule<Wish> = Wish::passed.is(false).and(anyone());
    assert_eq!(open.hangs_on(), HangsOn::Nobody);
    for rule in [
        may(PASS),
        may_anywhere(PASS),
        owned(),
        passing().can(),
        nobody_holds(PASS, []),
    ] {
        assert_eq!(rule.hangs_on(), HangsOn::ItsRow);
    }
    let of_its_own: Rule<Wish> = Rule::new(vec![PASS], |_| "now() > '2027-01-01'".to_owned());
    assert_eq!(of_its_own.hangs_on(), HangsOn::More);
    assert_eq!(getting().can().hangs_on(), HangsOn::More);
}
