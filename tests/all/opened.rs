//! What a page is told with a record: what the caller may do with it now and why not, and what was done to it.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, TestApp};

use crate::none_begins_with_a_database;

use crate::shop::{open_store, order, shop};

/// A placed order of Bob's, a clerk who takes payments there, and its manager.
async fn placed(app: &TestApp) -> (Client, Client, Client, String) {
    let (manager, store, product) = open_store(app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let clerk = app.sign_up("clerk@example.com").await;
    let grant = json!({"account_id": clerk.account().await, "role": "store_clerk", "scope": "place", "place_kind": "store", "place_id": store});
    manager.post("/api/grants", grant).await.ok();
    let placed = bob
        .post("/api/orders", order(&store, &product, 2))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    (bob, clerk, manager, id)
}

#[tokio::test]
async fn an_order_says_what_each_may_do_with_it_and_doing_it_says_the_same() {
    let app = shop().await;
    let (bob, clerk, manager, id) = placed(&app).await;
    let at = format!("/api/orders/{id}");
    let can = |who: &Client| {
        let (who, at) = (who.clone(), at.clone());
        async move { who.get(&at).await.ok()["order"]["can"].clone() }
    };
    assert_eq!(
        can(&bob).await,
        json!([{"name": "cancel"}, {"name": "address"}])
    );
    // What is not his at all is not named: the clerk gives no money back. What needs something first is, with what.
    assert_eq!(can(&clerk).await, json!([{"name": "payment"}]));
    assert_eq!(
        can(&manager).await,
        json!([{"name": "payment"}, {"name": "refund", "code": "order_not_paid"}])
    );
    manager
        .post(&format!("{at}/refund"), json!({}))
        .await
        .refused(422, "order_not_paid");
    clerk.post(&format!("{at}/payment"), json!({})).await.ok();
    // What is not there to be done any more is not named either, and refused with why.
    assert_eq!(can(&bob).await, json!([]));
    bob.post(&format!("{at}/cancel"), json!({}))
        .await
        .refused(422, "order_not_open");
    assert_eq!(can(&manager).await, json!([{"name": "refund"}]));
}

#[tokio::test]
async fn what_was_done_to_an_order_is_told_to_whom_its_kind_says_without_what_he_does_not_see_whole()
 {
    let app = shop().await;
    let (bob, clerk, manager, id) = placed(&app).await;
    bob.put(
        &format!("/api/orders/{id}/address"),
        json!({"address": "2 Low Street", "reason": "I move"}),
    )
    .await
    .ok();
    clerk
        .post(&format!("/api/orders/{id}/payment"), json!({}))
        .await
        .ok();
    let of = format!("/api/history?kind=order&record_id={id}");
    let told = manager.get(&of).await.ok();
    let actions: Vec<&str> = told["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "orders.order.payment",
            "orders.put_orders_id_address",
            "orders.post_orders"
        ]
    );
    assert_eq!(
        told["data"][0]["changes"]["status"],
        json!(["placed", "paid"])
    );
    assert_eq!(told["data"][0]["account_id"], clerk.account().await);
    assert_eq!(
        told["data"][1]["changes"]["address"],
        json!(["1 High Street", "2 Low Street"])
    );
    assert_eq!(told["data"][1]["notes"], json!({"reason": "I move"}));
    assert_eq!(told["data"][0]["notes"], json!({}));
    // Its making says what it was made with of what is another now, and nothing of what still stands on it.
    let made = &told["data"][2]["changes"];
    assert_eq!(
        (&made["status"], &made["address"]),
        (&json!([null, "placed"]), &json!([null, "1 High Street"]))
    );
    assert_eq!(made.get("store_id"), None);
    // The clerk sees the address covered: what it was and became is not told him another way.
    let clerks = clerk.get(&of).await.ok();
    assert_eq!(clerks["data"][1]["changes"], json!({}));
    assert_eq!(clerks["data"][2]["changes"].get("address"), None);
    assert_eq!(clerks["next_cursor"], Value::Null);
    let ids = |part: &Value| -> Vec<Value> {
        let data = part["data"].as_array().unwrap().iter();
        data.map(|one| one["id"].clone()).collect()
    };
    let all = ids(&told);
    let part = async |asked: String| manager.get(&format!("{of}&{asked}")).await.ok();
    let first = part("limit=2".to_owned()).await;
    assert_eq!(
        (ids(&first), &first["prev_cursor"]),
        (all[..2].to_vec(), &Value::Null)
    );
    let next = first["next_cursor"].as_str().unwrap();
    let rest = part(format!("limit=2&cursor={next}")).await;
    assert_eq!(
        (ids(&rest), &rest["next_cursor"]),
        (all[2..].to_vec(), &Value::Null)
    );
    // From the one in the midst, and back from there.
    let midst = all[1].as_str().unwrap();
    let there = part(format!("limit=1&around={midst}")).await;
    assert_eq!((ids(&there), &there["at"]), (all[1..2].to_vec(), &json!(0)));
    let prev = there["prev_cursor"].as_str().unwrap();
    let before = part(format!("limit=2&cursor={prev}")).await;
    assert_eq!(
        (ids(&before), &before["prev_cursor"]),
        (all[..1].to_vec(), &Value::Null)
    );
    assert_eq!(before["next_cursor"], Value::Null);
    let behind = there["next_cursor"].as_str().unwrap();
    assert_eq!(ids(&part(format!("cursor={behind}")).await), all[2..]);
    // All of it was done at one moment: from that on, and from one long before.
    let at = told["data"][1]["at"].as_str().unwrap();
    let from = part(format!("limit=2&around={at}")).await;
    assert_eq!((ids(&from), &from["at"]), (all[..2].to_vec(), &json!(0)));
    assert_eq!(from["prev_cursor"], Value::Null);
    let long_ago = part("around=2020-01-01T00:00:00Z".to_owned()).await;
    assert_eq!((ids(&long_ago), &long_ago["at"]), (all.clone(), &json!(3)));
    let strange = [
        (format!("around={}", uuid::Uuid::new_v4()), 404, "not_found"),
        ("around=yesterday".to_owned(), 400, "query_invalid"),
        (
            format!("around={midst}&cursor={next}"),
            400,
            "query_invalid",
        ),
        ("cursor=nothing".to_owned(), 400, "cursor_invalid"),
    ];
    for (asked, status, code) in strange {
        manager
            .get(&format!("{of}&{asked}"))
            .await
            .refused(status, code);
    }
    // Bob sees his order and not who did what in the store; a stranger does not see the order; a store has no history.
    bob.get(&of).await.refused(403, "not_allowed");
    let stranger = app.sign_up("cid@example.com").await;
    stranger.get(&of).await.refused(404, "not_found");
    let store = manager.get(&format!("/api/orders/{id}")).await.ok()["order"]["store_id"].clone();
    let store = store.as_str().unwrap();
    manager
        .get(&format!("/api/history?kind=store&record_id={store}"))
        .await
        .refused(404, "not_found");
    manager
        .get(&format!("/api/history?kind=nothing&record_id={id}"))
        .await
        .refused(404, "not_found");
}

/// A box anybody may rename; how heavy it is only who weighs says.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}
const WEIGH: Permission = Permission::new("consignments.weigh", "Say how heavy one is");

impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![renaming()]
    }
}
fn renaming() -> Operation<Consignment> {
    Operation::new("change", anyone()).only("weight", may(WEIGH))
}

#[derive(Deserialize, Schema)]
struct Renamed {
    name: String,
    weight: Option<i64>,
}

async fn rename(
    tx: Tx,
    Path(id): Path<Id<Consignment>>,
    Json(input): Json<Renamed>,
) -> Result<Json<Consignment>> {
    let sent = input.weight.map(|_| "weight");
    let mut it = tx.lock(id, renaming().given(sent)).await?;
    it.name = input.name;
    tx.save(&mut it).await?;
    Ok(Json(it))
}

#[tokio::test]
async fn a_field_that_is_only_for_some_is_said_beforehand_and_refused_from_the_others() {
    let app = App::new("opened", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("consignments")
                .resource::<Consignment>()
                .role(Role::new("weigher", "Weighs", &[WEIGH]))
                .routes([
                    get(
                        "/api/consignments/{id}",
                        SIGNED_IN,
                        async |db: Reader, Path(id): Path<Id<Consignment>>| {
                            db.open(id).await.map(Json)
                        },
                    ),
                    put("/api/consignments/{id}", SIGNED_IN, rename),
                ]),
        );
    let app = TestApp::start(app, &[]).await;
    let id: String = app
        .sql(
            "INSERT INTO through.consignment (id, name) VALUES (gen_random_uuid(), 'one') RETURNING id::text",
            &[],
        )
        .await
        .remove(0);
    let at = format!("/api/consignments/{id}");
    let ann = app.person("ann").await;
    let ben = app.person("ben").await;
    app.grant(&ben.account().await, "weigher", None).await;
    assert_eq!(
        ann.get(&at).await.ok(),
        json!({"id": id, "name": "one", "can": [{"name": "change", "without": ["weight"]}]})
    );
    assert_eq!(ben.get(&at).await.ok()["can"], json!([{"name": "change"}]));
    let no = ann.put(&at, json!({"name": "two", "weight": 3})).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "field_not_yours");
    assert_eq!(
        no.body["faults"],
        json!([{"field": "weight", "code": "locked"}])
    );
    ann.put(&at, json!({"name": "two"})).await.ok();
    ben.put(&at, json!({"name": "three", "weight": 3}))
        .await
        .ok();
}

/// One that is in sight while it is called mine.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Handed {
    id: Id<Handed>,
    name: String,
}
impl Resource for Handed {
    const NAME: &'static str = "handed";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        Handed::name.is("mine")
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![handing()]
    }
}
fn handing() -> Operation<Handed> {
    Operation::new("hand", anyone())
}

#[tokio::test]
async fn what_is_done_and_not_his_to_see_any_more_is_answered_with_nothing() {
    let hand = async |tx: Tx, Path(id): Path<Id<Handed>>, Json(to): Json<Renamed>| {
        let mut it: Handed = tx.lock(id, handing()).await?;
        it.name = to.name;
        tx.save(&mut it).await?;
        Ok(tx.open_maybe(id).await?.map(Json))
    };
    let module = Module::new("handing").resource::<Handed>().routes([post(
        "/api/handed/{id}/hand",
        SIGNED_IN,
        hand,
    )]);
    let app = App::new("handing", "0.1.0")
        .migrations(migrations!("through"))
        .module(module);
    let app = TestApp::start(app, &[]).await;
    let id: String = app
        .sql(
            "INSERT INTO through.consignment (id, name) VALUES (gen_random_uuid(), 'mine') RETURNING id::text",
            &[],
        )
        .await
        .remove(0);
    let at = format!("/api/handed/{id}/hand");
    let ann = app.person("ann").await;
    let kept = ann.post(&at, json!({"name": "mine"})).await;
    assert_eq!((kept.status, &kept.body["name"]), (200, &json!("mine")));
    let gone = ann.post(&at, json!({"name": "hers"})).await;
    assert_eq!((gone.status, gone.body), (204, Value::Null));
    ann.post(&at, json!({"name": "mine"}))
        .await
        .refused(404, "not_found");
    let said = app.program.server.describe("handing", "1");
    let said = &said["paths"]["/api/handed/{id}/hand"]["post"]["responses"];
    assert!(said["200"].is_object() && said["204"].is_object(), "{said}");
}

mod boxes {
    use roka::prelude::*;

    #[derive(Clone, Debug, Serialize, Schema, Record)]
    pub(super) struct Crate {
        pub id: Id<Crate>,
        pub can: bool,
    }
    impl Resource for Crate {
        const NAME: &'static str = "crate";
        const TABLE: &'static str = "boxes.crate";
        fn visible() -> Rule<Self> {
            anyone()
        }
        fn operations() -> Vec<Operation<Self>> {
            vec![Operation::new("open", anyone()).unaddressed()]
        }
    }

    #[derive(Clone, Debug, Serialize, Schema, Record)]
    pub(super) struct Sack {
        pub id: Id<Sack>,
    }
    impl Resource for Sack {
        const NAME: &'static str = "sack";
        const TABLE: &'static str = "boxes.sack";
        fn visible() -> Rule<Self> {
            anyone()
        }
        fn operations() -> Vec<Operation<Self>> {
            vec![
                Operation::new("open", anyone()).unaddressed(),
                Operation::new("open", nobody()).unaddressed(),
            ]
        }
    }
}

#[tokio::test]
async fn a_kind_whose_operations_nobody_could_tell_apart_does_not_start() {
    let with = |module: Module| App::new("boxes", "0.1.0").module(module);
    none_begins_with_a_database([
        (
            with(Module::new("boxes").resource::<boxes::Crate>()),
            "crate has a field called can",
        ),
        (
            with(Module::new("boxes").resource::<boxes::Sack>()),
            "sack says the operation open twice",
        ),
    ])
    .await;
}
