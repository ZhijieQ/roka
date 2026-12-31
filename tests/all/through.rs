#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, Value, json};

use crate::none_begins_with_a_database;

const DEPOT: Place = Place::new("depot");
const HANDLE: Permission =
    Permission::new("parcels.handle", "Handle the parcels of a depot").in_places(&[DEPOT]);
const HANDLER: Role = Role::new("handler", "Handles parcels", &[HANDLE]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}

impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        through(Parcel::consignment_id)
    }
}

/// The same consignments, seen only through parcels that nothing lets: narrowed, never widened.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Closed {
    id: Id<Closed>,
    name: String,
}

impl Resource for Closed {
    const NAME: &'static str = "closed";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        through_only(Parcel::consignment_id, nobody())
    }
}

/// Seen through a column no index begins with.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Slow {
    id: Id<Slow>,
    name: String,
}

impl Resource for Slow {
    const NAME: &'static str = "slow";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        through(Parcel::depot_id)
    }
}

/// Seen through Back, which is seen through it: a rule without an end.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Forth {
    id: Id<Forth>,
    name: String,
}

impl Resource for Forth {
    const NAME: &'static str = "forth";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        through(Back::consignment_id)
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Back {
    id: Id<Back>,
    consignment_id: Id<Forth>,
    depot_id: Id<Back>,
}

impl Resource for Back {
    const NAME: &'static str = "back";
    const TABLE: &'static str = "through.parcel";
    fn visible() -> Rule<Self> {
        through(Forth::id)
    }
}

/// Seen through the hops that point at it, only those that are seen along the very same column: its own rule within its own.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Narrow {
    id: Id<Narrow>,
    name: String,
}

impl Resource for Narrow {
    const NAME: &'static str = "narrow";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        through_only(Hop::consignment_id, along(Hop::consignment_id))
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hop {
    id: Id<Hop>,
    consignment_id: Id<Narrow>,
    depot_id: Id<Hop>,
}

impl Resource for Hop {
    const NAME: &'static str = "hop";
    const TABLE: &'static str = "through.parcel";
    fn visible() -> Rule<Self> {
        may(HANDLE)
    }
}

/// A parcel seen along its consignment, only where the consignment is seen through such parcels: its rule comes back to itself.
/// Not a kind of any module, so the program starts; an action asks it.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Looping {
    id: Id<Looping>,
    consignment_id: Id<Consignment>,
    depot_id: Id<Looping>,
}

impl Resource for Looping {
    const NAME: &'static str = "looping";
    const TABLE: &'static str = "through.parcel";
    fn visible() -> Rule<Self> {
        along_only(Looping::consignment_id, through(Looping::consignment_id))
    }
}

async fn by_a_broken_rule(db: Reader, Path(id): Path<Id<Consignment>>) -> Result<Json<bool>> {
    Ok(Json(db.lets(&through(Looping::consignment_id), id).await?))
}

#[tokio::test]
async fn a_rule_that_comes_back_to_itself_does_not_start() {
    let with = |module: Module| {
        App::new("through", "0.1.0")
            .migrations(migrations!("through"))
            .module(module)
    };
    none_begins_with_a_database([
        (
            with(Module::new("loop").resource::<Forth>().resource::<Back>()),
            "rules that cannot be made: a rule comes back to itself through another kind: back → forth → back; a rule comes back to itself through another kind: forth → back → forth",
        ),
        (
            with(Module::new("loop").place(DEPOT).role(HANDLER).resource::<Narrow>()),
            "a rule comes back to itself through another kind: narrow → narrow",
        ),
    ])
    .await;
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Parcel {
    id: Id<Parcel>,
    consignment_id: Id<Consignment>,
    depot_id: Id<Parcel>,
}

impl Resource for Parcel {
    const NAME: &'static str = "parcel";
    const TABLE: &'static str = "through.parcel";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![DEPOT.in_column(Parcel::depot_id)]
    }
    fn visible() -> Rule<Self> {
        may(HANDLE)
    }
}

/// What every depot has the same, and none of its own: seen by whoever handles the parcels of any.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Shared {
    id: Id<Shared>,
    name: String,
}

impl Resource for Shared {
    const NAME: &'static str = "shared";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        may_anywhere(HANDLE)
    }
}

async fn read(db: Reader, Path(id): Path<Id<Consignment>>) -> Result<Json<Consignment>> {
    Ok(Json(db.find(id).await?))
}

#[derive(Deserialize, Schema)]
struct Sends {
    depot_id: Id<Parcel>,
}
async fn sends(tx: Tx, Path(id): Path<Id<Parcel>>, Json(to): Json<Sends>) -> Result<Json<Parcel>> {
    let mut parcel = tx.lock(id, may(HANDLE)).await?;
    parcel.depot_id = to.depot_id;
    tx.save(&mut parcel).await?;
    Ok(Json(parcel))
}

fn app() -> App {
    App::new("through", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Consignment>()
                .resource::<Closed>()
                .resource::<Shared>()
                .resource::<Parcel>()
                .place(DEPOT)
                .role(HANDLER)
                .routes([
                    list(
                        "/api/consignments",
                        SIGNED_IN,
                        Listing::<Consignment>::new().sort(Consignment::name),
                    )
                    .live(),
                    list("/api/closed", SIGNED_IN, Listing::<Closed>::new()),
                    list("/api/shared", SIGNED_IN, Listing::<Shared>::new()),
                    get("/api/consignments/{id}", SIGNED_IN, read),
                    get("/api/consignments/{id}/broken", SIGNED_IN, by_a_broken_rule),
                    post("/api/parcels/{id}/sends", HANDLE, sends),
                ]),
        )
}

#[test]
fn what_lets_one_see_it_through_another_is_no_permission_over_it() {
    let rule = Consignment::visible();
    assert!(rule.permissions().is_empty());
    assert_eq!(rule.via(), [HANDLE]);
    assert_eq!(rule.searched(), [("through.parcel", "consignment_id")]);
}

#[tokio::test]
#[should_panic(expected = "no index begins with: through.parcel.depot_id")]
async fn a_rule_that_looks_up_by_a_column_without_an_index_does_not_start() {
    let app = App::new("through", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Slow>()
                .resource::<Parcel>()
                .place(DEPOT),
        );
    TestApp::start(app, &[]).await;
}

#[tokio::test]
async fn a_broken_rule_an_action_asks_fails_the_request_and_never_lets_nobody_without_a_word() {
    let app = TestApp::start(app(), &[]).await;
    let c = uuid::Uuid::new_v4();
    app.owner_connection()
        .await
        .execute("INSERT INTO through.consignment VALUES ($1, 'c')", &[&c])
        .await
        .unwrap();
    let ann = app.person("ann").await;
    assert_eq!(
        ann.get(&format!("/api/consignments/{c}/broken"))
            .await
            .status,
        500
    );
}

#[tokio::test]
async fn a_consignment_is_seen_by_whoever_sees_one_of_its_parcels() {
    let app = TestApp::start(app(), &[]).await;
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let db = app.owner_connection().await;
    let [only_a, only_b, both, none] = [0, 1, 2, 3].map(|_| uuid::Uuid::new_v4());
    for (id, name) in [(only_a, "a"), (only_b, "b"), (both, "both"), (none, "none")] {
        db.execute(
            "INSERT INTO through.consignment VALUES ($1, $2)",
            &[&id, &name],
        )
        .await
        .unwrap();
    }
    for (consignment, depot) in [(only_a, a), (only_b, b), (both, a), (both, b)] {
        db.execute(
            "INSERT INTO through.parcel VALUES ($1, $2, $3)",
            &[&uuid::Uuid::new_v4(), &consignment, &depot],
        )
        .await
        .unwrap();
    }
    let ann = app.person("ann").await;
    app.grant(
        &ann.account().await,
        "handler",
        Some(("depot", &a.to_string())),
    )
    .await;
    let listed = ann.get("/api/consignments?sort=name").await.ok();
    let names: Vec<&str> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a", "both"]);
    ann.get(&format!("/api/consignments/{only_a}")).await.ok();
    ann.get(&format!("/api/consignments/{only_b}"))
        .await
        .refused(404, "not_found");
    ann.get(&format!("/api/consignments/{none}"))
        .await
        .refused(404, "not_found");
    let bob = app.person("bob").await;
    assert_eq!(bob.get("/api/consignments").await.ok()["data"], json!([]));
    app.grant(&bob.account().await, "handler", None).await;
    assert_eq!(
        bob.get("/api/consignments").await.ok()["data"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(bob.get("/api/closed").await.ok()["data"], json!([]));
}

#[tokio::test]
async fn a_list_that_is_open_hears_of_what_is_seen_by_another() {
    let app = TestApp::start(app(), &[]).await;
    let [one, parcel, a, b] = [0; 4].map(|_| uuid::Uuid::new_v4());
    let db = app.owner_connection().await;
    let sql = "INSERT INTO through.consignment VALUES ($1, 'one')";
    db.execute(sql, &[&one]).await.unwrap();
    let sql = "INSERT INTO through.parcel VALUES ($1, $2, $3)";
    db.execute(sql, &[&parcel, &one, &a]).await.unwrap();
    let ann = app.person("ann").await;
    let depot = a.to_string();
    let his = Some(("depot", depot.as_str()));
    app.grant(&ann.account().await, "handler", his).await;
    let mut open = ann.live("/api/consignments").await;
    let soon = std::time::Duration::from_secs(8);
    let many = |now: Option<Value>| now.map(|now| now["data"].as_array().unwrap().len());
    assert_eq!(many(open.next(soon).await), Some(1));
    let sent = format!("/api/parcels/{parcel}/sends");
    app.admin()
        .await
        .post(&sent, json!({ "depot_id": b }))
        .await
        .ok();
    assert_eq!(many(open.next(soon).await), Some(0));
}

#[tokio::test]
async fn what_lies_in_no_place_is_seen_by_whoever_holds_the_permission_in_any() {
    assert!(Shared::visible().permissions().is_empty());
    assert_eq!(Shared::visible().via(), [HANDLE]);
    let app = TestApp::start(app(), &[]).await;
    let (id, depot) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    app.owner_connection()
        .await
        .execute("INSERT INTO through.consignment VALUES ($1, 'c')", &[&id])
        .await
        .unwrap();
    let ann = app.person("ann").await;
    assert_eq!(ann.get("/api/shared").await.ok()["data"], json!([]));
    app.grant(
        &ann.account().await,
        "handler",
        Some(("depot", &depot.to_string())),
    )
    .await;
    assert_eq!(ann.get("/api/shared").await.ok()["data"][0]["name"], "c");
}
