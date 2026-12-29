//! What the addresses of the shop answer, asked in one question: the same as they say one by one, to the same people.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use roka::graphql::{Graphql, Known, Limits, Whole};
use roka_testing::{Client, TestApp, Value, json};

use crate::shop::{open_store, order, shop};

async fn asks(who: &Client, question: &str) -> Value {
    who.post("/api/graphql", json!({"query": question}))
        .await
        .ok()
}

/// What is wrong with a question that is not asked at all.
async fn asks_in_vain(who: &Client, question: Value) -> Value {
    let answer = who.post("/api/graphql", question).await;
    assert_eq!(answer.status, 400);
    let said = answer.body;
    assert!(said.get("data").is_none(), "{said}");
    said["errors"][0].clone()
}

#[tokio::test]
async fn one_question_goes_from_record_to_record() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let ann = app.sign_up("ann@example.com").await;
    for quantity in [1, 2] {
        ann.post("/api/orders", order(&store, &product, quantity))
            .await
            .ok();
    }
    let question = r#"query All($first: Int = 1) {
        newest: orders(limit: $first) { data { ...Its } }
        stores { data {
            name
            __typename
            products(limit: 3) { total data { name price { amount currency } } }
            orders(sort: "placed_at") { total data { lines { quantity } } }
        } }
    }
    fragment Its on Order {
        status
        store { name }
        lines { quantity product { label record { stock } } }
    }"#;
    let said = asks(&manager, question).await;
    assert_eq!(
        said,
        json!({"data": {
            "newest": {"data": [{
                "status": "placed",
                "store": {"name": "Corner"},
                "lines": [{"quantity": 2, "product": {"label": "Green tea", "record": {"stock": 17}}}],
            }]},
            "stores": {"data": [{
                "name": "Corner",
                "__typename": "Store",
                "products": {"total": 1, "data": [
                    {"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}}
                ]},
                "orders": {"total": 2, "data": [
                    {"lines": [{"quantity": 1}]}, {"lines": [{"quantity": 2}]}
                ]},
            }]},
        }})
    );
}

#[tokio::test]
async fn it_asks_as_often_of_many_records_as_of_one() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let question = "{ orders { data { store { name } lines { product { record { name } } } } } }";
    let trips = async || {
        asks(&manager, question).await;
        let before = app.trips();
        asks(&manager, question).await;
        app.trips() - before
    };
    let place = async || {
        let order = order(&store, &product, 1);
        manager.post("/api/orders", order).await.ok();
    };
    place().await;
    let of_one = trips().await;
    for _ in 0..4 {
        place().await;
    }
    assert_eq!(trips().await, of_one);
}

#[tokio::test]
async fn everybody_is_told_what_the_addresses_tell_him() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (ann, bob) = (
        app.sign_up("ann@example.com").await,
        app.sign_up("bob@example.com").await,
    );
    ann.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let question = "{ orders { data { address } } stores { data { name orders { total data { address } } } } }";
    let of_store = |orders: Value| json!({"data": [{"name": "Corner", "orders": orders}]});
    let theirs = json!([{"address": "1 High Street"}]);
    let hers = asks(&ann, question).await;
    assert_eq!(hers["data"]["orders"]["data"], theirs);
    assert_eq!(
        hers["data"]["stores"],
        of_store(json!({"total": 1, "data": theirs}))
    );
    let his = asks(&bob, question).await;
    assert_eq!(his["data"]["orders"]["data"], json!([]));
    assert_eq!(
        his["data"]["stores"],
        of_store(json!({"total": 0, "data": []}))
    );
    // Whoever is not signed in is told what is public, and beside it what is not.
    let anyone = asks(&app.anyone(), question).await;
    assert_eq!(anyone["data"]["orders"], Value::Null);
    assert_eq!(anyone["data"]["stores"], of_store(Value::Null));
    let refused = |path: Value| json!({"message": "not_signed_in", "path": path, "extensions": {"status": 401, "code": "not_signed_in"}});
    assert_eq!(
        anyone["errors"],
        json!([
            refused(json!(["orders"])),
            refused(json!(["stores", "data", 0, "orders"]))
        ])
    );
    // What the product cost is hidden from whom does not edit it.
    let cost = "{ products { data { cost { amount } } } }";
    for who in [&manager, &ann] {
        let one_by_one = who.get("/api/products").await.ok();
        let cost_of = &one_by_one["data"][0]["cost"];
        let asked = asks(who, cost).await;
        assert_eq!(
            asked["data"]["products"]["data"][0]["cost"].is_null(),
            cost_of.is_null()
        );
    }
}

#[tokio::test]
async fn a_question_that_is_too_large_or_wrong_is_not_asked() {
    let app = shop().await;
    let anyone = app.anyone();
    let deep = format!(
        "{{ stores {{ data {{ products {{ data {{ {} name {} }} }} }} }} }}",
        "store { products { data { ".repeat(4),
        "} } }".repeat(4)
    );
    let wide = "{ stores(limit: 200) { data { products(limit: 200) { data { name } } } } }";
    let of_what = async |question: &str| {
        let wrong = asks_in_vain(&anyone, json!({"query": question})).await;
        assert_eq!(wrong["extensions"]["code"], "question_too_large", "{wrong}");
        wrong["extensions"]["values"]["what"].clone()
    };
    assert_eq!(of_what(&deep).await, "depth");
    assert_eq!(of_what(wide).await, "asks");
    assert_eq!(
        of_what(&format!(
            "{{ stores {{ data {{ {} }} }} }}",
            "name ".repeat(500)
        ))
        .await,
        "fields"
    );
    let wrong = asks_in_vain(&anyone, json!({"query": "{\n  stores { date }\n}"})).await;
    assert_eq!(
        wrong,
        json!({"message": "Stores has no field date", "extensions": {"code": "question_invalid"}, "locations": [{"line": 2, "column": 12}]})
    );
    let changes = json!({"query": "mutation { stores { data { name } } }"});
    asks_in_vain(&anyone, changes).await;
}

#[tokio::test]
async fn known_questions_are_asked_by_their_name() {
    let app = shop().await;
    let (_, store, _) = open_store(&app, "manager@example.com", 20).await;
    let front = json!({"id": "store_front", "variables": {"store": store}});
    let said = app.anyone().post("/api/graphql", front.clone()).await.ok();
    let names = &said["data"]["stores"]["data"][0];
    assert_eq!(names["products"]["data"][0]["name"], "Green tea");
    let at = format!("/api/graphql?id=store_front&variables={{%22store%22:%22{store}%22}}");
    assert_eq!(app.anyone().get(&at).await.ok(), said);

    const KNOWN: &[Known] = &[Known {
        id: "stores",
        question: "{ stores { data { name } } }",
    }];
    let how = Graphql::new().known(KNOWN).only_known();
    let app = TestApp::start(::shop::app().graphql(how), &[]).await;
    let anyone = app.anyone();
    let known = anyone.post("/api/graphql", json!({"id": "stores"})).await;
    assert_eq!(known.ok(), json!({"data": {"stores": {"data": []}}}));
    let own = json!({"query": "{ stores { data { name } } }"});
    let wrong = asks_in_vain(&anyone, own).await;
    assert_eq!(wrong["extensions"]["code"], "question_unknown");
}

#[tokio::test]
async fn a_known_question_that_does_not_fit_keeps_the_program_from_starting() {
    const KNOWN: &[Known] = &[Known {
        id: "shops",
        question: "{ shops { data { name } } }",
    }];
    let how = Graphql::new().known(KNOWN);
    let app = ::shop::app().graphql(how);
    crate::none_begins([(app, "Query has no field shops")]).await;
}

#[tokio::test]
async fn what_a_page_begins_with_is_asked_at_once_by_a_name_and_answered_as_each_address_answers() {
    const AT_ONCE: &[&str] = &[
        "/api/stores?page_size=1",
        "/api/me",
        "/api/me/kept",
        "/api/system",
    ];
    let whole: &[Whole] = &[Whole {
        id: "begins",
        addresses: AT_ONCE,
    }];
    let how = Graphql::new().whole(whole).only_known();
    let app = TestApp::start(::shop::app().graphql(how), &[("APP_REGISTRATION", "open")]).await;
    let nora = app.sign_up("nora@example.com").await;
    for name in ["North", "South"] {
        let store = nora.post("/api/stores", json!({"name": name})).await;
        store.ok();
    }
    let told = nora.get("/api/graphql?id=begins").await.ok();
    for at in AT_ONCE {
        assert_eq!(told["data"][at], nora.get(at).await.ok(), "{at}");
    }
    assert_eq!(told.get("errors"), None);

    // Who has not signed in is told what is public, and of the other what its address would say.
    let told = app.anyone().get("/api/graphql?id=begins").await.ok();
    assert!(told["data"]["/api/system"].is_object());
    assert_eq!(told["data"]["/api/me"], Value::Null);
    let no = &told["errors"][0];
    let (at, status, code) = (
        &no["path"],
        &no["extensions"]["status"],
        &no["extensions"]["code"],
    );
    let own = app.anyone().get("/api/me").await;
    assert_eq!((at, status), (&json!(["/api/me"]), &json!(own.status)));
    assert_eq!(code, own.code());
}

#[tokio::test]
async fn what_cannot_be_asked_at_once_keeps_the_program_from_starting() {
    let of = |whole| ::shop::app().graphql(Graphql::new().whole(whole));
    let two = Whole {
        id: "one",
        addresses: &["/api/me"],
    };
    let all: [(&'static [Whole], &str); 3] = [
        (
            &[Whole {
                id: "a",
                addresses: &["/api/stores/{id}"],
            }],
            "/api/stores/{id} is no address",
        ),
        (
            &[Whole {
                id: "a",
                addresses: &["/api/stores?colour=red"],
            }],
            "/api/stores takes no colour=red",
        ),
        (Vec::leak(vec![two, two]), "two questions are called one"),
    ];
    crate::none_begins(all.map(|(whole, why)| (of(whole), why))).await;
}

#[tokio::test]
async fn limits_are_those_of_the_system() {
    let limits = Limits {
        rows: 60,
        ..Limits::default()
    };
    let app = TestApp::start(::shop::app().graphql(Graphql::new().limits(limits)), &[]).await;
    let two = json!({"query": "{ stores { data { name } } products { data { name } } }"});
    let wrong = asks_in_vain(&app.anyone(), two).await;
    let values = json!({"what": "rows", "is": 100, "most": 60});
    assert_eq!(wrong["extensions"]["values"], values);
}

#[tokio::test]
async fn what_there_is_to_ask_for_is_told_where_the_interface_is() {
    let question =
        "{ __type(name: \"Money\") { name fields { name type { kind ofType { name } } } } }";
    let app = shop().await;
    let anyone = app.anyone();
    let money = asks(&anyone, question).await;
    let field = |name: &str, of: &str| json!({"name": name, "type": {"kind": "NON_NULL", "ofType": {"name": of}}});
    assert_eq!(
        money["data"]["__type"],
        json!({"name": "Money", "fields": [field("amount", "Long"), field("currency", "String")]})
    );
    let written = anyone.get("/api/graphql/schema").await.ok();
    assert!(written["schema"].as_str().unwrap().contains("type Order {"));

    let production = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let real = TestApp::start(::shop::app(), &production).await;
    let told = asks(&real.anyone(), question).await;
    assert_eq!(told["errors"][0]["message"], "not_told");
    let gone = real.anyone().get("/api/graphql/schema").await;
    gone.refused(404, "not_found");
}

#[tokio::test]
async fn where_the_system_does_not_say_so_there_is_none() {
    let app = TestApp::start(readings::app(), &[]).await;
    let question = json!({"query": "{ __typename }"});
    assert_eq!(
        app.anyone().post("/api/graphql", question).await.status,
        404
    );
}

#[tokio::test]
async fn a_question_in_an_address_is_answered_anew_as_it_changes() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let question = "/api/graphql?query={stores{data{orders{total}}}products{data{stock}}}";
    let mut heard = manager.live(question).await;
    let within = std::time::Duration::from_secs(10);
    let of = |total: u8, stock: u8| {
        json!({"data": {
            "stores": {"data": [{"orders": {"total": total}}]},
            "products": {"data": [{"stock": stock}]},
        }})
    };
    assert_eq!(heard.next(within).await, Some(of(0, 20)));
    let two = order(&store, &product, 2);
    manager.post("/api/orders", two).await.ok();
    while let Some(said) = heard.next(within).await {
        if said == of(1, 18) {
            return;
        }
    }
    unreachable!("the order was not told");
}
