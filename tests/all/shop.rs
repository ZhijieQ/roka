//! The shop as its customers and those who run it use it, over HTTP, against a database of its own.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::{Client, Device, Method, SignedDuration, TestApp, Value, json};

pub(crate) use crate::open_shop::{open_store, order, shop};
use crate::picture::PIXEL;

#[tokio::test]
async fn somebody_signs_up_by_the_link_in_his_mail_and_nobody_learns_who_has_an_account() {
    let app = shop().await;
    let anyone = app.anyone();
    anyone
        .post("/api/auth/register", json!({"email": "ann@example.com"}))
        .await
        .ok();
    app.work().await;
    let link = app.link_to("ann@example.com");
    // Too soon after it none goes out, and that is said.
    anyone
        .post("/api/auth/register", json!({"email": "ann@example.com"}))
        .await
        .refused(429, "letter_just_sent");
    // One asked for again does not void the one before: anybody may ask for it. One used voids all.
    app.later(SignedDuration::from_mins(2));
    anyone
        .post("/api/auth/register", json!({"email": "ann@example.com"}))
        .await
        .ok();
    app.work().await;
    let newer = app.link_to("ann@example.com");
    let complete = |secret: &str| json!({"secret": secret, "password": "a long one, really"});
    // Whose it is he reads before he thinks up a password.
    let whose = async |secret: &str| {
        anyone
            .post("/api/auth/link", json!({"secret": secret}))
            .await
    };
    for link in [&link, &newer] {
        let said = whose(link).await.ok();
        assert_eq!(said, json!({"logins": ["ann@example.com"]}));
    }
    let made = anyone
        .post("/api/auth/register/complete", complete(&newer))
        .await
        .ok();
    assert_eq!(anyone.get("/api/me").await.ok()["id"], made["account_id"]);
    // Good once.
    for link in [&link, &newer] {
        whose(link).await.refused(422, "link_void");
        app.anyone()
            .post("/api/auth/register/complete", complete(link))
            .await
            .refused(422, "link_void");
    }
    // Whoever tries her address again is answered as anybody, and she is told.
    app.later(SignedDuration::from_mins(2));
    let again = app
        .anyone()
        .post("/api/auth/register", json!({"email": "ann@example.com"}))
        .await;
    assert_eq!(again.status, 204);
    app.work().await;
    let mails = app.mails();
    assert!(
        mails
            .iter()
            .any(|m| m.to == "ann@example.com" && m.subject.contains("already")),
        "{mails:?}"
    );
    // Asked for an address nobody has, or one that has an account, the answer is the same and only the owner gets mail.
    app.later(SignedDuration::from_mins(2));
    let nobody = app
        .anyone()
        .post("/api/auth/recover", json!({"email": "nobody@example.com"}))
        .await;
    let her = app
        .anyone()
        .post("/api/auth/recover", json!({"email": "ann@example.com"}))
        .await;
    assert_eq!((nobody.status, nobody.body), (her.status, her.body));
    for address in ["nobody@example.com", "ann@example.com"] {
        app.anyone()
            .post("/api/auth/recover", json!({"email": address}))
            .await
            .refused(429, "letter_just_sent");
    }
    app.work().await;
    let mails = app.mails();
    assert_eq!(
        mails.iter().map(|m| m.to.as_str()).collect::<Vec<_>>(),
        ["ann@example.com"]
    );
}

#[tokio::test]
async fn a_password_link_is_void_once_the_address_is_another() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    // One letter a minute goes to an address, whoever asks.
    app.later(SignedDuration::from_mins(2));
    app.anyone()
        .post("/api/auth/recover", json!({"email": "ann@example.com"}))
        .await
        .ok();
    app.work().await;
    let old = app.link_to("ann@example.com");
    ann.put("/api/me/email", json!({"email": "ann@new.example"}))
        .await
        .ok();
    app.work().await;
    let change = app.link_to("ann@new.example");
    app.anyone()
        .post("/api/auth/email/complete", json!({"secret": change}))
        .await
        .ok();
    let set = json!({"secret": old, "password": "somebody else's now"});
    app.anyone()
        .post("/api/auth/recover/complete", set)
        .await
        .refused(422, "link_void");
    app.anyone()
        .signed_in("ann@new.example", roka_testing::PASSWORD)
        .await;
}

#[tokio::test]
async fn wrong_passwords_wait_and_say_nothing_of_who_is_there() {
    let app = shop().await;
    app.sign_up("ann@example.com").await;
    let try_once = |login: &'static str| {
        let anyone = app.anyone();
        async move {
            anyone
                .post(
                    "/api/auth/login",
                    json!({"login": login, "password": "wrong guess"}),
                )
                .await
        }
    };
    let (her, nobody) = (
        try_once("ann@example.com").await,
        try_once("nobody@example.com").await,
    );
    assert_eq!(
        (her.status, her.body.clone()),
        (nobody.status, nobody.body),
        "{}",
        her.body
    );
    for _ in 0..9 {
        try_once("ann@example.com")
            .await
            .refused(401, "login_failed");
    }
    try_once("ann@example.com")
        .await
        .refused(429, "too_many_attempts");
    // Even the right one waits; until an administrator, who knows it was not she, ends the wait.
    let right = json!({"login": "ann@example.com", "password": roka_testing::PASSWORD});
    app.anyone()
        .post("/api/auth/login", right.clone())
        .await
        .refused(429, "too_many_attempts");
    let admin = app.admin().await;
    let found = admin.get("/api/accounts?search=ann@example.com").await.ok();
    let id = found["data"][0]["id"].as_str().unwrap().to_owned();
    // He sees who waits; an account nobody guessed at does not.
    assert_eq!(found["data"][0]["waits"], true);
    let own = admin.account().await;
    let own = admin.get(&format!("/api/accounts/{own}")).await.ok();
    assert_eq!(own["waits"], false);
    admin
        .post(&format!("/api/accounts/{id}/unlock"), json!({}))
        .await
        .ok();
    let after = admin.get(&format!("/api/accounts/{id}")).await.ok();
    assert_eq!(after["waits"], false);
    app.anyone().post("/api/auth/login", right).await.ok();
}

#[tokio::test]
async fn the_same_order_sent_twice_is_placed_once() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 5).await;
    let bob = app.sign_up("bob@example.com").await;
    let first = bob
        .post_with_key("/api/orders", order(&store, &product, 2), "order-1")
        .await;
    let again = bob
        .post_with_key("/api/orders", order(&store, &product, 2), "order-1")
        .await;
    assert_eq!((first.status, again.status), (201, 201));
    assert_eq!(first.body, again.body);
    assert_eq!(again.headers.get("idempotent-replayed").unwrap(), "true");
    let other = bob
        .post_with_key("/api/orders", order(&store, &product, 1), "order-1")
        .await;
    other.refused(409, "idempotency_conflict");
    // Sent again before the first was answered: a second click, or a line that broke.
    let at_once = || bob.post_with_key("/api/orders", order(&store, &product, 1), "order-2");
    let (one, two) = tokio::join!(at_once(), at_once());
    assert_eq!((one.status, two.status), (201, 201), "{}", two.body);
    assert_eq!(one.body, two.body);
    let without = bob
        .send(
            Method::POST,
            "/api/orders",
            Some(order(&store, &product, 1)),
            None,
        )
        .await;
    without.refused(400, "idempotency_key_missing");
    let stock = app
        .anyone()
        .get(&format!("/api/products/{product}"))
        .await
        .ok()["stock"]
        .clone();
    assert_eq!(stock, 2);
}

#[tokio::test]
async fn the_last_one_is_sold_once() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 1).await;
    let (bob, cid) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("cid@example.com").await,
    );
    let (one, two) = tokio::join!(
        bob.post("/api/orders", order(&store, &product, 1)),
        cid.post("/api/orders", order(&store, &product, 1))
    );
    let mut statuses = [one.status, two.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 422], "{} {}", one.body, two.body);
    assert!([one.code(), two.code()].contains(&"not_in_stock"));
}

#[tokio::test]
async fn each_sees_and_does_only_what_is_his_to() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let (other_manager, other_store, _) = open_store(&app, "other@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let cid = app.sign_up("cid@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 3))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    let at = |what: &str| format!("/api/orders/{id}{what}");
    // Another customer, and the manager of another store, do not see it: it is not there for them.
    cid.get(&at("")).await.refused(404, "not_found");
    other_manager.get(&at("")).await.refused(404, "not_found");
    cid.post(&at("/cancel"), json!({}))
        .await
        .refused(404, "not_found");
    other_manager
        .post(&at("/payment"), json!({}))
        .await
        .refused(404, "not_found");
    // He sees it, and cannot say it was paid: that is for the store.
    assert_eq!(bob.get(&at("")).await.ok()["order"]["status"], "placed");
    bob.post(&at("/payment"), json!({}))
        .await
        .refused(403, "not_allowed");
    // The manager takes on a clerk, who may take the payment and not give the money back.
    let clerk = app.sign_up("clerk@example.com").await;
    let clerk_id = clerk.account().await;
    let grant = json!({"account_id": clerk_id, "role": "store_clerk", "scope": "place", "place_kind": "store", "place_id": store});
    manager.post("/api/grants", grant.clone()).await.ok();
    // Not in another store, and nothing he does not hold himself.
    let elsewhere = json!({"account_id": clerk_id, "role": "store_clerk", "scope": "place", "place_kind": "store", "place_id": other_store});
    manager
        .post("/api/grants", elsewhere)
        .await
        .refused(403, "not_allowed");
    let everything =
        json!({"account_id": clerk_id, "role": "administrator", "scope": "everything"});
    manager
        .post("/api/grants", everything)
        .await
        .refused(403, "not_allowed");
    let paid = clerk.post(&at("/payment"), json!({})).await.ok();
    assert_eq!(paid["status"], "paid");
    let no = clerk.post(&at("/refund"), json!({})).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["permission"], "orders.refund");
    // Paid: he cannot cancel it any more; the manager gives the money back, and the goods are on the shelf again.
    bob.post(&at("/cancel"), json!({}))
        .await
        .refused(422, "order_not_open");
    assert_eq!(
        manager.post(&at("/refund"), json!({})).await.ok()["status"],
        "refunded"
    );
    let stock = app
        .anyone()
        .get(&format!("/api/products/{product}"))
        .await
        .ok()["stock"]
        .clone();
    assert_eq!(stock, 10);
    // The receipt went to him once the payment was committed.
    app.work().await;
    assert!(
        app.mails()
            .iter()
            .any(|m| m.to == "bob@example.com" && m.subject == "Your receipt")
    );
    // Lists show the same as what can be opened.
    let listed = |who: &Client| {
        let who = who.clone();
        async move {
            let all = who.get("/api/orders").await.ok()["data"].clone();
            all.as_array()
                .unwrap()
                .iter()
                .map(|o| o["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(listed(&bob).await, std::slice::from_ref(&id));
    assert_eq!(listed(&manager).await, std::slice::from_ref(&id));
    assert_eq!(listed(&clerk).await, std::slice::from_ref(&id));
    assert!(listed(&cid).await.is_empty());
    assert!(listed(&other_manager).await.is_empty());
    // Of an order whose money he took himself he does not give it back, and his page says so.
    let placed = bob.post("/api/orders", order(&store, &product, 1)).await;
    let id = placed.ok()["order"]["id"].as_str().unwrap().to_owned();
    let own = |what: &str| format!("/api/orders/{id}{what}");
    // Until it is paid, whoever takes payments in its store is reminded of it.
    let reminded = async |who: &Client| {
        let all = who.get("/api/me/reminders").await.ok();
        all["data"].as_array().unwrap().len()
    };
    assert_eq!(
        (
            reminded(&clerk).await,
            reminded(&bob).await,
            reminded(&other_manager).await
        ),
        (1, 0, 0)
    );
    let paid = manager.post(&own("/payment"), json!({})).await.ok();
    assert_eq!(reminded(&clerk).await, 0);
    let same = "done_by_the_same";
    assert_eq!(paid["can"], json!([{"name": "refund", "code": same}]));
    manager
        .post(&own("/refund"), json!({}))
        .await
        .refused(403, same);
}

#[tokio::test]
async fn what_is_not_published_is_seen_by_those_who_edit_it() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 1).await;
    let hidden = json!({"name": "Black tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": false});
    let hidden = manager
        .post(&format!("/api/stores/{store}/products"), hidden)
        .await
        .ok();
    let id = hidden["id"].as_str().unwrap();
    app.anyone()
        .get(&format!("/api/products/{id}"))
        .await
        .refused(404, "not_found");
    manager.get(&format!("/api/products/{id}")).await.ok();
    let found = app.anyone().get("/api/products?search=tea").await.ok();
    assert_eq!(found["data"].as_array().unwrap().len(), 1, "{found}");
    let found = manager
        .get("/api/products?search=tea&sort=price")
        .await
        .ok();
    assert_eq!(found["data"][0]["name"], "Black tea");
    // The database makes small letters of large ones by its own rules, for the index and for what is looked for.
    let sent = json!({"name": "İzmir figs", "price": {"amount": 300, "currency": "EUR"}, "stock": 1, "published": true});
    let products = format!("/api/stores/{store}/products");
    manager.post(&products, sent).await.ok();
    let search = "/api/products?search=%C4%B0zmir";
    let found = app.anyone().get(search).await.ok();
    assert_eq!(found["data"][0]["name"], "İzmir figs");
    app.anyone()
        .get("/api/products?colour=green")
        .await
        .refused(400, "query_invalid");
    // What is sent wrong is told field by field.
    let wrong = json!({"name": "", "price": {"amount": 900, "currency": "eur"}, "stock": -1, "published": true, "colour": 1});
    let answer = manager
        .post(&format!("/api/stores/{store}/products"), wrong)
        .await;
    answer.refused(422, "input_invalid");
    let faults: Vec<_> = answer.body["faults"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            format!(
                "{} {}",
                f["field"].as_str().unwrap(),
                f["code"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        faults,
        [
            "name required",
            "price.currency invalid",
            "stock too_small",
            "colour unknown"
        ]
    );
}

#[tokio::test]
async fn a_role_changed_counts_from_the_next_request() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 5).await;
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap();
    let admin = app.admin().await;
    let roles = admin.get("/api/roles").await.ok();
    let role = roles
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "store_manager")
        .unwrap();
    let without: Vec<_> = role["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| *p != "orders.view")
        .cloned()
        .collect();
    admin
        .put(
            "/api/roles/store_manager",
            json!({"title": "Store manager", "permissions": without, "disabled": false}),
        )
        .await
        .ok();
    manager
        .get(&format!("/api/orders/{id}"))
        .await
        .refused(404, "not_found");
    // Nobody puts what he does not hold into a role, and the administrator stays.
    manager
        .put(
            "/api/roles/store_manager",
            json!({"title": "x", "permissions": [], "disabled": false}),
        )
        .await
        .refused(403, "not_allowed");
    admin
        .put(
            "/api/roles/administrator",
            json!({"title": "x", "permissions": [], "disabled": true}),
        )
        .await
        .refused(422, "administrator_stays");
    // A role made while the system runs holds from the next request too.
    admin
        .post(
            "/api/roles",
            json!({"name": "auditor", "title": "Auditor", "permissions": ["orders.view"]}),
        )
        .await
        .ok();
    let carl = app.sign_up("carl@example.com").await;
    carl.get(&format!("/api/orders/{id}"))
        .await
        .refused(404, "not_found");
    app.grant(&carl.account().await, "auditor", Some(("store", &store)))
        .await;
    carl.get(&format!("/api/orders/{id}")).await.ok();
}

/// A role whose permissions are over everything or not at all does nothing in a store: it is not given there, and one given
/// before they were told apart holds nothing, so that no page offers what he then may not do.
#[tokio::test]
async fn a_role_is_given_only_where_it_does_something() {
    let app = shop().await;
    let (_, store, _) = open_store(&app, "manager@example.com", 10).await;
    let admin = app.admin().await;
    let role = |name: &str, permissions: &[&str]| json!({"name": name, "title": name, "permissions": permissions});
    for one in [
        role("caretaker", &["tasks.manage"]),
        role("both", &["tasks.manage", "orders.view"]),
    ] {
        admin.post("/api/roles", one).await.ok();
    }
    let all = admin.get("/api/roles").await.ok();
    let places = |name: &str| {
        let one = all.as_array().unwrap().iter().find(|r| r["name"] == name);
        (
            one.unwrap()["places"].clone(),
            one.unwrap()["nested"].clone(),
        )
    };
    assert_eq!(places("caretaker"), (json!([]), json!([])));
    // A store has none within it: nobody is asked whether those count too.
    assert_eq!(places("both"), (json!(["store"]), json!([])));
    let carl = app.sign_up("carl@example.com").await;
    let id = carl.account().await;
    let give = |role: &str| json!({"account_id": id, "role": role, "scope": "place", "place_kind": "store", "place_id": store});
    admin
        .post("/api/grants", give("caretaker"))
        .await
        .refused(422, "role_not_for_place");
    admin.post("/api/grants", give("both")).await.ok();
    let held = carl.get("/api/me/permissions").await.ok();
    let names: Vec<_> = held["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["orders.view"]);
    // Where: which of the places said beside, each of which is said once.
    assert_eq!(held["permissions"][0]["places"], 0);
    assert_eq!(held["places"], json!([{"store": [store]}]));
    // Those of several are asked for at once.
    let of = admin
        .get(&format!("/api/grants?accounts={id},{id}"))
        .await
        .ok();
    assert_eq!(of["data"].as_array().unwrap().len(), 1);
    admin
        .get("/api/grants?accounts=me")
        .await
        .refused(422, "input_invalid");
}

#[tokio::test]
async fn whoever_closes_his_account_cannot_sign_in_and_the_last_administrator_cannot() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let bob_id = bob.account().await;
    bob.put(
        "/api/me/customer",
        json!({"name": "Bob", "address": "1 High Street"}),
    )
    .await
    .ok();
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    bob.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    // Nothing is left of where he came from, where things went to him, or how to call him; what he did stays.
    let addresses: Vec<i64> = app
        .sql("SELECT count(*) FROM roka.audit WHERE account_id = $1::text::uuid AND (address IS NOT NULL OR agent <> '')", &[&bob_id])
        .await;
    assert_eq!(addresses[0], 0);
    let left: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM shop.customers WHERE id = $1::text::uuid",
            &[&bob_id],
        )
        .await;
    assert_eq!(left[0], 0);
    let order_id = placed["order"]["id"].as_str().unwrap();
    let kept: Vec<String> = app
        .sql(
            "SELECT address FROM shop.orders WHERE id = $1::text::uuid",
            &[&order_id],
        )
        .await;
    assert_eq!(kept, [""]);
    bob.get("/api/me").await.refused(401, "not_signed_in");
    let again = json!({"login": "bob@example.com", "password": roka_testing::PASSWORD});
    app.anyone()
        .post("/api/auth/login", again)
        .await
        .refused(401, "login_failed");
    // The address can sign up anew: it is his to show again.
    app.later(SignedDuration::from_mins(2));
    app.sign_up("bob@example.com").await;
    let admin = app.admin().await;
    admin
        .post("/api/me/close", json!({}))
        .await
        .refused(422, "last_administrator");
}

#[tokio::test]
async fn the_interface_describes_itself() {
    let app = shop().await;
    let all = app.program.server.describe("shop", "1");
    let paths = all["paths"].as_object().unwrap();
    for path in [
        "/api/orders",
        "/api/orders/{id}/refund",
        "/api/auth/login",
        "/api/grants",
    ] {
        assert!(paths.contains_key(path), "{path}");
    }
    let refund = &paths["/api/orders/{id}/refund"]["post"];
    assert_eq!(refund["x-permission"], "orders.refund");
    assert!(
        refund["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "Idempotency-Key")
    );
    assert!(
        all["components"]["schemas"]["orders.Order"]["properties"]["status"]["enum"].is_array()
    );
    // How a list is asked is said as it has to be written: of a moment that is no day.
    let asked = |name: &str| {
        let all = paths["/api/orders"]["get"]["parameters"]
            .as_array()
            .unwrap();
        let one = all.iter().find(|p| p["name"] == name).unwrap();
        one["description"].as_str().unwrap().to_owned()
    };
    assert!(asked("placed_at").starts_with("`date-time`, "));
    assert!(asked("store_id").starts_with("`uuid`, "));
    assert!(asked("status").starts_with("One of `placed`, "));
}

#[tokio::test]
async fn the_system_says_what_it_is_made_of() {
    let app = shop().await;
    let parts = app.program.parts().unwrap();
    let named = |what: &str, name: &str| {
        let all = parts[what].as_array().unwrap();
        let found = all.iter().find(|one| one["name"] == name);
        found.unwrap_or_else(|| panic!("{what}: no {name}")).clone()
    };
    let refund = parts["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["method"] == "POST" && o["path"] == "/api/orders/{id}/refund");
    assert_eq!(refund.unwrap()["access"], "orders.refund");
    let at = |path: &str| {
        let all = parts["operations"].as_array().unwrap();
        all.iter().find(|o| o["path"] == path).unwrap()["access"].clone()
    };
    assert_eq!(at("/api/auth/login"), "public");
    assert_eq!(at("/api/me"), "signed_in");
    assert_eq!(
        named("permissions", "orders.refund")["name"],
        "orders.refund"
    );
    let fields = named("records", "order")["fields"].clone();
    assert!(
        fields.as_array().unwrap().contains(&json!("status")),
        "{fields}"
    );
    assert_eq!(named("roles", "administrator")["everything"], true);
    assert_eq!(
        named("rounds", "roka.prune")["when"]
            .as_str()
            .unwrap()
            .split(' ')
            .next(),
        Some("every")
    );
    assert!(!parts["settings"].as_array().unwrap().is_empty());
    assert!(!parts["tasks"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn an_order_and_a_list_cost_few_trips_to_the_database_however_much_there_is() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 1000).await;
    let bob = app.sign_up("bob@example.com").await;
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let mut costs = Vec::new();
    for _ in 0..2 {
        // What is told of the one before goes out a moment after it, in the background.
        app.hears(&app).await;
        let before = app.trips();
        bob.post("/api/orders", order(&store, &product, 1))
            .await
            .ok();
        let placed = app.trips() - before;
        let before = app.trips();
        manager.get("/api/orders?page_size=50").await.ok();
        costs.push((placed, app.trips() - before));
    }
    // Counted for the whole process: nextest runs each test in one of its own.
    // Who is calling (1); the beginning, the key and what the form lets be chosen (1); the goods, locked (1); their stock, each in its history (1); the order and
    // its lines, sent together (1, or 2 where the first is answered before the second goes out: on a busy machine);
    // what the goods are called (1); the audit, the answer and the commit (1). A list: who is calling, and count and page together.
    for (placed, listed) in costs {
        assert!(
            (7..=8).contains(&placed) && listed == 2,
            "{placed} {listed}"
        );
    }
}

/// Twenty things in an order are locked, taken from the stock and put in as one is, and come back so.
#[tokio::test]
async fn an_order_of_many_lines_costs_no_more_trips_than_one_of_two() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 1).await;
    let mut lines = Vec::new();
    for n in 0..20 {
        let product = json!({"name": format!("Tea {n}"), "price": {"amount": 100, "currency": "EUR"}, "stock": 5, "published": true});
        let to = format!("/api/stores/{store}/products");
        let product = manager.post(&to, product).await.ok();
        lines.push(json!({"product_id": product["id"], "quantity": 1}));
    }
    let bob = app.sign_up("bob@example.com").await;
    let mut costs = Vec::new();
    // The first reads what is kept from then on.
    for lines in [&lines[..2], &lines[..2], &lines[..]] {
        app.hears(&app).await;
        let before = app.trips();
        let order = json!({"store_id": store, "lines": lines, "address": "1 High Street"});
        let order = bob.post("/api/orders", order).await.ok();
        // The order and its lines go out together, in one trip or two; what all the products are called comes in one more.
        let placed = (app.trips() - before).max(8);
        app.hears(&app).await;
        let before = app.trips();
        let cancel = format!(
            "/api/orders/{}/cancel",
            order["order"]["id"].as_str().unwrap()
        );
        bob.post(&cancel, json!({})).await.ok();
        costs.push((placed, app.trips() - before));
    }
    assert_eq!(costs[1], costs[2]);
    let stock = "SELECT count(*) FROM shop.products WHERE stock = 5";
    assert_eq!(app.sql::<i64>(stock, &[]).await, [20]);
}

/// People with roles in some stores, everywhere or nowhere, and orders of several customers in several stores: what each opens one by
/// one, what his list has, and what the roles say he may see are the same.
#[tokio::test]
async fn what_is_opened_one_by_one_and_what_is_listed_is_the_same_for_anybody() {
    let app = shop().await;
    let mut stores = Vec::new();
    for n in 0..3 {
        stores.push(open_store(&app, &format!("manager{n}@example.com"), 100).await);
    }
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % below
    };
    // Each one is a customer, and holds a role in some stores, everywhere, or none.
    let mut people = Vec::new();
    for n in 0..6 {
        let who = app.sign_up(&format!("person{n}@example.com")).await;
        let id = who.account().await;
        let mut sees = vec![false; stores.len()];
        match next(4) {
            0 => {}
            1 => {
                app.grant(&id, "store_clerk", None).await;
                sees = vec![true; stores.len()];
            }
            _ => {
                for (s, (_, store, _)) in stores.iter().enumerate() {
                    if next(2) == 0 {
                        let role = if next(2) == 0 {
                            "store_clerk"
                        } else {
                            "store_manager"
                        };
                        app.grant(&id, role, Some(("store", store))).await;
                        sees[s] = true;
                    }
                }
            }
        }
        people.push((who, id, sees));
    }
    let mut orders = Vec::new();
    for _ in 0..24 {
        let (customer, s) = (next(people.len()), next(stores.len()));
        let (_, store, product) = &stores[s];
        let placed = people[customer]
            .0
            .post("/api/orders", order(store, product, 1))
            .await
            .ok();
        orders.push((
            placed["order"]["id"].as_str().unwrap().to_owned(),
            customer,
            s,
        ));
    }
    for (p, (who, _, sees)) in people.iter().enumerate() {
        let mut expected: Vec<&str> = orders
            .iter()
            .filter(|(_, c, s)| *c == p || sees[*s])
            .map(|(id, _, _)| id.as_str())
            .collect();
        let mut opened = Vec::new();
        for (id, _, _) in &orders {
            let answer = who.get(&format!("/api/orders/{id}")).await;
            match answer.status {
                200 => opened.push(id.as_str()),
                404 => {}
                other => panic!("{other} {}", answer.body),
            }
        }
        let listed = who.get("/api/orders?page_size=200").await.ok();
        let mut listed: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        let listed: Vec<String> = {
            listed.sort_unstable();
            listed.iter().map(|s| (*s).to_owned()).collect()
        };
        expected.sort_unstable();
        opened.sort_unstable();
        assert_eq!(opened, expected, "person {p}: opened");
        assert_eq!(listed, expected, "person {p}: listed");
    }
}

#[tokio::test]
async fn a_picture_of_a_product_is_seen_by_whoever_sees_the_product() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 1).await;
    let sent = manager.upload("tea.png", PIXEL.to_vec()).await.ok();
    let photo = sent["id"].as_str().unwrap().to_owned();
    // Until it belongs to a product, only who sent it has it; and nobody else can attach it.
    assert_eq!(manager.bytes(&format!("/api/files/{photo}")).await.0, 200);
    assert_eq!(
        app.anyone().bytes(&format!("/api/files/{photo}")).await.0,
        404
    );
    let other = app.sign_up("other@example.com").await;
    let theirs = other
        .post("/api/stores", json!({"name": "Theirs"}))
        .await
        .ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stolen = json!({"name": "x", "price": {"amount": 100, "currency": "EUR"}, "stock": 1, "published": true, "photo_id": photo});
    other
        .post(&format!("/api/stores/{theirs}/products"), stolen)
        .await
        .refused(422, "file_unknown");
    let product = json!({"name": "Green tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": false, "photo_id": photo});
    let product = manager
        .post(&format!("/api/stores/{store}/products"), product)
        .await
        .ok();
    let id = product["id"].as_str().unwrap();
    // Not published: only those who edit it see its picture; published, everybody.
    assert_eq!(
        app.anyone().bytes(&format!("/api/files/{photo}")).await.0,
        404
    );
    let (status, bytes) = manager.bytes(&format!("/api/files/{photo}")).await;
    assert_eq!((status, &bytes[..4]), (200, &b"\x89PNG"[..]));
    let published = json!({"name": "Green tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true, "photo_id": photo});
    manager
        .put(&format!("/api/products/{id}"), published)
        .await
        .ok();
    assert_eq!(
        app.anyone().bytes(&format!("/api/files/{photo}")).await.0,
        200
    );
    assert_eq!(
        app.anyone()
            .bytes(&format!("/api/files/{photo}?small"))
            .await
            .0,
        200
    );
    // What is no picture is not taken for one.
    manager
        .upload("notes.png", b"just words".to_vec())
        .await
        .refused(422, "file_type_not_allowed");
}

#[tokio::test]
async fn a_store_sets_how_much_one_order_may_have() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 100).await;
    let (_, other_store, other_product) = open_store(&app, "other@example.com", 100).await;
    let bob = app.sign_up("bob@example.com").await;
    bob.post("/api/orders", order(&store, &product, 3))
        .await
        .ok();
    let most = "/api/settings/orders.most_items";
    let here = format!("{most}?place_kind=store&place_id={store}");
    manager.put(&here, json!({"value": 2})).await.ok();
    // One line alone is more than its form offers; two together are more than the whole order may have.
    let no = bob.post("/api/orders", order(&store, &product, 3)).await;
    no.refused(422, "input_invalid");
    let most_of_it =
        json!([{"field": "lines.0.quantity", "code": "too_large", "values": {"most": 2}}]);
    assert_eq!(no.body["faults"], most_of_it);
    let mut two = order(&store, &product, 2);
    let line = two["lines"][0].clone();
    two["lines"].as_array_mut().unwrap().push(line);
    let no = bob.post("/api/orders", two).await;
    no.refused(422, "too_many_items");
    assert_eq!(no.body["values"], json!({"most": 2}));
    bob.post("/api/orders", order(&other_store, &other_product, 3))
        .await
        .ok();
    // Not elsewhere, not for everything, not what does not fit.
    let elsewhere = format!("{most}?place_kind=store&place_id={other_store}");
    manager
        .put(&elsewhere, json!({"value": 1}))
        .await
        .refused(403, "not_allowed");
    manager
        .put(most, json!({"value": 1}))
        .await
        .refused(403, "not_allowed");
    for (value, why) in [(0, "too_small"), (1001, "too_large")] {
        let no = manager.put(&here, json!({"value": value})).await;
        no.refused(422, "setting_does_not_fit");
        assert_eq!(no.body["faults"], json!([{"field": "value", "code": why}]));
    }
    let seen = manager.get("/api/settings").await.ok();
    let mine = seen
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "orders.most_items")
        .unwrap();
    assert_eq!(
        (mine["usual"].clone(), mine["set"][0]["value"].clone()),
        (json!(50), json!(2))
    );
    manager.delete(&here).await.ok();
    bob.post("/api/orders", order(&store, &product, 3))
        .await
        .ok();
}

#[tokio::test]
async fn a_module_says_who_changes_its_settings_and_who_did_is_told() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 1).await;
    let (_, other, _) = open_store(&app, "other@example.com", 1).await;
    let admin = app.admin().await;
    let most = "/api/settings/orders.most_items";
    let at = |store: &str| format!("{most}?place_kind=store&place_id={store}");
    admin.put(most, json!({"value": 40})).await.ok();
    admin.put(&at(&other), json!({"value": 30})).await.ok();
    for value in [20, 25] {
        manager.put(&at(&store), json!({"value": value})).await.ok();
    }
    manager.delete(&at(&store)).await.ok();
    manager.put(&at(&store), json!({"value": 10})).await.ok();

    // Those of the module alone, and of what is set his own store and what counts for all.
    let seen = manager.get("/api/settings").await.ok();
    let seen = seen.as_array().unwrap();
    assert!(seen.iter().all(|s| s["module"] == "orders"));
    let mine = seen.iter().find(|s| s["name"] == "orders.most_items");
    let mine = mine.unwrap();
    assert_eq!(mine["permission"], "orders.settings");
    let set = mine["set"].as_array().unwrap();
    let mut values: Vec<_> = set.iter().map(|s| s["value"].clone()).collect();
    values.sort_by_key(Value::as_i64);
    assert_eq!(values, [json!(10), json!(40)]);

    let told = async |by: &Client| -> Vec<Value> {
        let page = by.get(&format!("{most}/changes")).await.ok();
        let lines = page["data"].as_array().unwrap().iter();
        lines.map(|l| json!([l["was"], l["became"]])).collect()
    };
    let his = [
        json!([[], [10]]),
        json!([[25], []]),
        json!([[20], [25]]),
        json!([[], [20]]),
    ];
    let mut expected = his.to_vec();
    expected.push(json!([[], [40]]));
    assert_eq!(told(&manager).await, expected);
    expected.insert(4, json!([[], [30]]));
    assert_eq!(told(admin).await, expected);

    // What is not of his module is not his, and who changes none is told so.
    for other in ["audit.warm_after_days", "work_days.week"] {
        let there = format!("/api/settings/{other}/changes");
        manager.get(&there).await.refused(403, "not_allowed");
    }
    let bob = app.sign_up("bob@example.com").await;
    for path in ["/api/settings", &format!("{most}/changes")] {
        bob.get(path).await.refused(403, "not_allowed");
    }
    admin
        .get("/api/settings/no.such/changes")
        .await
        .refused(404, "not_found");
}

#[tokio::test]
async fn whoever_paid_is_told_in_his_inbox_and_by_mail_where_he_chose_it() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let (bob, cid) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("cid@example.com").await,
    );
    let pay = |order: &Value| {
        format!(
            "/api/orders/{}/payment",
            order["order"]["id"].as_str().unwrap()
        )
    };
    let first = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    manager.post(&pay(&first), json!({})).await.ok();
    app.work().await;
    let inbox = bob.get("/api/me/notices").await.ok();
    assert_eq!(
        (inbox["unread"].clone(), inbox["data"][0]["kind"].clone()),
        (json!(1), json!("shop.order_paid"))
    );
    assert_eq!(cid.get("/api/me/notices").await.ok()["unread"], 0);
    // Fifty at a time, and no page after the last.
    let copy = "INSERT INTO roka_notices.notice (id, account_id, kind, said, link, at, shown)
        SELECT gen_random_uuid(), account_id, kind, said, link, at, shown FROM roka_notices.notice, generate_series(1, 50) WHERE account_id = $1::text::uuid RETURNING 1";
    let copied: Vec<i32> = app.sql(copy, &[&bob.account().await]).await;
    assert_eq!(copied.len(), 50);
    let full = bob.get("/api/me/notices").await.ok();
    assert_eq!(full["data"].as_array().unwrap().len(), 50);
    let next = format!(
        "/api/me/notices?cursor={}",
        full["next_cursor"].as_str().unwrap()
    );
    let last = bob.get(&next).await.ok();
    assert_eq!(
        (last["data"].as_array().unwrap().len(), &last["next_cursor"]),
        (1, &Value::Null)
    );
    // Not by mail before he chose it.
    assert!(
        !app.mails()
            .iter()
            .any(|m| m.to == "bob@example.com" && m.text.contains("is paid"))
    );
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "mail"}]}),
    )
    .await
    .ok();
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "pigeon"}]}),
    )
    .await
    .refused(422, "channel_unknown");
    let second = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    manager.post(&pay(&second), json!({})).await.ok();
    app.work().await;
    assert!(
        app.mails()
            .iter()
            .any(|m| m.to == "bob@example.com" && m.text.contains("is paid"))
    );
    bob.post("/api/me/notices/read", json!({})).await.ok();
    assert_eq!(bob.get("/api/me/notices").await.ok()["unread"], 0);
}

#[tokio::test]
async fn what_not_everybody_sees_whole_stays_whole_for_who_does() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let clerk = app.sign_up("clerk@example.com").await;
    let grant = json!({"account_id": clerk.account().await, "role": "store_clerk", "scope": "place", "place_kind": "store", "place_id": store});
    manager.post("/api/grants", grant).await.ok();
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    // The phone is sealed in the database, and covered in every answer.
    assert_eq!(placed["order"]["phone"], "••••");
    let kept: Vec<Vec<u8>> = app
        .sql(
            "SELECT phone FROM shop.orders WHERE id = $1::text::uuid",
            &[&id],
        )
        .await;
    assert!(!String::from_utf8_lossy(&kept[0]).contains("7946"));
    // The address: whole for him and the manager, covered for the clerk, also in a list.
    let at = format!("/api/orders/{id}");
    assert_eq!(bob.get(&at).await.ok()["order"]["address"], "1 High Street");
    assert_eq!(
        manager.get(&at).await.ok()["order"]["address"],
        "1 High Street"
    );
    assert_eq!(clerk.get(&at).await.ok()["order"]["address"], "1••••");
    assert_eq!(
        clerk.get("/api/orders").await.ok()["data"][0]["address"],
        "1••••"
    );
    // What the clerk changes leaves what he did not see as it was.
    clerk.post(&format!("{at}/payment"), json!({})).await.ok();
    assert_eq!(
        manager.get(&at).await.ok()["order"]["address"],
        "1 High Street"
    );
    // The whole phone for who may, in the audit; not for the clerk.
    assert_eq!(
        bob.get(&format!("{at}/phone")).await.ok()["phone"],
        "+44 20 7946 0000"
    );
    assert_eq!(
        manager.get(&format!("{at}/phone")).await.ok()["phone"],
        "+44 20 7946 0000"
    );
    clerk
        .get(&format!("{at}/phone"))
        .await
        .refused(403, "not_allowed");
    let seen: Vec<i64> = app.sql("SELECT count(*) FROM roka.audit WHERE action = 'reveal' AND record_id = $1::text::uuid", &[&id]).await;
    assert_eq!(seen[0], 2);
    // What a product cost the store is for those who edit it.
    let cost = json!({"name": "Black tea", "price": {"amount": 900, "currency": "EUR"}, "cost": {"amount": 400, "currency": "EUR"}, "stock": 3, "published": true});
    let made = manager
        .post(&format!("/api/stores/{store}/products"), cost)
        .await
        .ok();
    let path = format!("/api/products/{}", made["id"].as_str().unwrap());
    assert_eq!(manager.get(&path).await.ok()["cost"]["amount"], 400);
    assert!(app.anyone().get(&path).await.ok()["cost"].is_null());
}

#[tokio::test]
async fn what_an_old_key_sealed_is_sealed_anew_by_the_new_one() {
    let old = format!("old:{}", "cd".repeat(32));
    let app = TestApp::start(
        shop::app(),
        &[("APP_REGISTRATION", "open"), ("APP_KEYS", &old)],
    )
    .await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let id = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok()["order"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // What Roka keeps itself as well: the secrets of a webhook and of a source.
    let admin = app.admin().await;
    let (_, program) = app.program("payments").await;
    let program = program.to_string();
    let hook =
        json!({"url": "https://hooks.example.com/in", "kinds": ["order"], "account_id": program});
    admin.post("/api/hooks", hook).await.ok();
    let source = json!({"account_id": program, "secret": "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"});
    let to = "/api/inbound/sources/payments";
    admin.put(to, source).await.ok();
    let both = format!("new:{},{old}", "ef".repeat(32));
    let changed = app.again(shop::app(), &[("APP_KEYS", &both)]).await;
    let program = &changed.program;
    assert_eq!(program.sealed_by_older().await.unwrap(), (3, 0));
    let place = roka::core::sealed_place("shop.orders", "phone", false);
    let done = program.seal_anew().await.unwrap();
    for place in [place, roka::hooks::SEALED[0], roka::hooks::SEALED[2]] {
        let (_, done) = done.iter().find(|(at, _)| *at == place).unwrap();
        assert_eq!((done.rows, done.shut.len()), (1, 0), "{place:?}");
    }
    assert_eq!(program.sealed_by_older().await.unwrap(), (0, 0));
    // The old key can go now: the new one alone opens it.
    let new_only = format!("new:{}", "ef".repeat(32));
    let later = changed.again(shop::app(), &[("APP_KEYS", &new_only)]).await;
    let bob = later
        .anyone()
        .signed_in("bob@example.com", roka_testing::PASSWORD)
        .await;
    assert_eq!(
        bob.get(&format!("/api/orders/{id}/phone")).await.ok()["phone"],
        "+44 20 7946 0000"
    );
}

/// What his telephone would show now.
pub(crate) fn code_of(app: &TestApp, secret: &str) -> String {
    let secret = totp_rs::Secret::try_from_base32(secret).unwrap();
    let codes = totp_rs::Builder::new().with_secret(secret).build().unwrap();
    codes
        .generate(u64::try_from(app.now().as_second()).unwrap())
        .to_string()
}

#[tokio::test]
async fn where_a_second_factor_is_wanted_nothing_else_is_done_before_it() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_SECOND_FACTOR", "required"),
        ],
    )
    .await;
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/orders")
        .await
        .refused(403, "second_factor_missing");
    bob.post("/api/stores", json!({"name": "Corner"}))
        .await
        .refused(403, "second_factor_missing");
    let begun = bob.post("/api/me/factor", json!({})).await.ok();
    let secret = begun["secret"].as_str().unwrap().to_owned();
    bob.post("/api/me/factor/verify", json!({"code": "000000"}))
        .await
        .refused(422, "code_wrong");
    let codes = bob
        .post(
            "/api/me/factor/verify",
            json!({"code": code_of(&app, &secret)}),
        )
        .await
        .ok();
    assert_eq!(codes["recovery_codes"].as_array().unwrap().len(), 10);
    bob.get("/api/orders").await.ok();
    // Signing in again: the password alone is not enough, a code used once is not good twice, one written down is.
    let password = roka_testing::PASSWORD;
    let anyone = app.anyone();
    anyone
        .post(
            "/api/auth/login",
            json!({"login": "bob@example.com", "password": password}),
        )
        .await
        .refused(401, "code_required");
    app.later(SignedDuration::from_secs(30));
    let code = code_of(&app, &secret);
    anyone
        .post(
            "/api/auth/login",
            json!({"login": "bob@example.com", "password": password, "code": code}),
        )
        .await
        .ok();
    anyone.get("/api/orders").await.ok();
    app.anyone()
        .post(
            "/api/auth/login",
            json!({"login": "bob@example.com", "password": password, "code": code}),
        )
        .await
        .refused(401, "code_wrong");
    let written = codes["recovery_codes"][0].as_str().unwrap();
    let again = app.anyone();
    again
        .post(
            "/api/auth/login",
            json!({"login": "bob@example.com", "password": password, "code": written}),
        )
        .await
        .ok();
    again.get("/api/orders").await.ok();
}

/// A report reads the copy that follows the database where it answers; where it does not, the database itself, and the program
/// is ready all the same.
#[tokio::test]
async fn a_report_reads_the_database_itself_where_its_copy_does_not_answer() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            (
                "APP_DATABASE_URL_REPORTS",
                "postgres://nobody@127.0.0.1:1/none",
            ),
        ],
    )
    .await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 5).await;
    let buyer = app.sign_up("buyer@example.com").await;
    buyer
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let counted = manager.get("/api/orders/by-status").await.ok();
    assert_eq!(counted["statuses"][0]["orders"], 1, "{counted}");
    let ready = app.anyone().get("/readyz").await;
    assert_eq!(ready.status, 200);
}

#[tokio::test]
async fn what_is_kept_of_a_store_is_another_as_soon_as_a_product_is() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 1).await;
    // That its product was added is heard a moment later, and has what is kept of the store forgotten: before it is kept.
    app.hears(&app).await;
    let page = format!("/api/stores/{store}");
    assert_eq!(app.anyone().get(&page).await.ok()["products"], 1);
    // Kept: the database is not asked again.
    let before = app.trips();
    app.anyone().get(&page).await.ok();
    let asked = app.trips() - before;
    let hidden = json!({"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}, "stock": 1, "published": false});
    manager
        .put(&format!("/api/products/{product}"), hidden)
        .await
        .ok();
    assert_eq!(app.anyone().get(&page).await.ok()["products"], 0);
    let more = json!({"name": "Black tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true});
    manager
        .post(&format!("/api/stores/{store}/products"), more)
        .await
        .ok();
    assert_eq!(app.anyone().get(&page).await.ok()["products"], 1);
    // The store itself (one trip, nobody signed in), and nothing for the count.
    assert_eq!(asked, 1);
}

/// The way to a service on which the first answer to each new connection comes later than who asks would wait for it.
async fn late_at_first(url: &str) -> String {
    let (service, database) = url
        .strip_prefix("redis://")
        .and_then(|rest| rest.split_once('/'))
        .expect("APP_TEST_CACHE_URL is as redis://host:port/0");
    let service = service.to_owned();
    let way = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = format!("redis://{}/{database}", way.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((asks, _)) = way.accept().await {
            let answers = tokio::net::TcpStream::connect(&service).await.unwrap();
            tokio::spawn(async move {
                let (mut asked, mut answer) = asks.into_split();
                let (mut answered, mut ask) = answers.into_split();
                let there = tokio::io::copy(&mut asked, &mut ask);
                let back = async {
                    answered.readable().await?;
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    tokio::io::copy(&mut answered, &mut answer).await
                };
                tokio::join!(there, back)
            });
        }
    });
    here
}

/// Two instances with a service beside them: what one has read the other need not, and what one forgets both do.
#[tokio::test]
async fn two_instances_share_what_is_kept_and_forget_it_together() {
    let cache = std::env::var("APP_TEST_CACHE_URL")
        .unwrap_or_else(|_| "redis://127.0.0.1:56379/0".to_owned());
    let cache = late_at_first(&cache).await;
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_CACHE_URL", cache.as_str()),
    ];
    let one = TestApp::start(shop::app(), &settings).await;
    let two = one.again(shop::app(), &[]).await;
    let (manager, store, _) = open_store(&one, "manager@example.com", 1).await;
    // That its product was added is heard a moment later, and has what is kept of the store forgotten: before it is kept.
    one.hears(&one).await;
    two.hears(&one).await;
    let page = format!("/api/stores/{store}");
    assert_eq!(one.anyone().get(&page).await.ok()["products"], 1);
    let before = two.trips();
    assert_eq!(
        two.anyone().get(&page).await.ok()["products"],
        1,
        "or there is no Redis or Valkey at {cache}"
    );
    assert_eq!(two.trips() - before, 1, "read by the other instance");
    let more = json!({"name": "Black tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true});
    manager
        .post(&format!("/api/stores/{store}/products"), more)
        .await
        .ok();
    // Whoever changed it sees it at once, the other instance as soon as it has heard.
    assert_eq!(one.anyone().get(&page).await.ok()["products"], 2);
    two.hears(&one).await;
    assert_eq!(two.anyone().get(&page).await.ok()["products"], 2);
}

/// Asks the device for a passkey, as the page does, and keeps it.
pub(crate) async fn passkey(client: &Client, device: &Device, name: &str) -> Value {
    let asked = client
        .post("/api/me/passkeys/begin", json!({"name": name}))
        .await
        .ok();
    client
        .post(
            "/api/me/passkeys",
            json!({"ceremony": asked["ceremony"], "credential": device.create(&asked["options"])}),
        )
        .await
        .ok()
}

/// Signs in by whichever passkey the device offers; `as_user`: saying it is of another account.
pub(crate) async fn by_passkey(
    app: &TestApp,
    device: &Device,
    as_user: Option<&[u8]>,
) -> (Client, Value, roka_testing::Answer) {
    let browser = app.anyone();
    let asked = browser
        .post("/api/auth/passkey/begin", json!({}))
        .await
        .ok();
    let answer = json!({"ceremony": asked["ceremony"], "credential": device.get(&asked["options"], as_user)});
    let done = browser.post("/api/auth/passkey", answer.clone()).await;
    (browser, answer, done)
}

#[tokio::test]
async fn a_passkey_signs_in_here_once_for_what_was_asked_and_only_for_its_own() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_SECOND_FACTOR", "required"),
        ],
    )
    .await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new("https://example.test");
    let made = passkey(&bob, &laptop, "laptop").await;
    assert_eq!(made["name"], "laptop");
    // It is his second factor: he may go on.
    bob.get("/api/orders").await.ok();
    let (browser, answer, done) = by_passkey(&app, &laptop, None).await;
    done.ok();
    assert_eq!(browser.account().await, bob.account().await);
    browser.get("/api/orders").await.ok();
    // What it signed once is no good twice.
    app.anyone()
        .post("/api/auth/passkey", answer)
        .await
        .refused(422, "passkey_not_asked");
    // Signed on another site, for what this one asked: as a site that looks like it would forward it.
    let (_, _, done) = by_passkey(&app, &laptop.at("https://example-test.example"), None).await;
    done.refused(401, "login_failed");
    // Ann's passkey, saying it is Bob's.
    let ann = app.sign_up("ann@example.com").await;
    let hers = Device::new("https://example.test");
    passkey(&ann, &hers, "phone").await;
    let (_, _, done) = by_passkey(&app, &hers, Some(&laptop.user())).await;
    done.refused(401, "login_failed");
    // Nor does hers show anew that Bob is Bob.
    let asked = bob
        .post("/api/auth/confirm/passkey/begin", json!({}))
        .await
        .ok();
    bob.post(
        "/api/auth/confirm/passkey",
        json!({"ceremony": asked["ceremony"], "credential": hers.get(&asked["options"], None)}),
    )
    .await
    .refused(403, "somebody_else");
}

#[tokio::test]
async fn whoever_shows_anew_that_it_is_he_goes_on_under_a_new_session_and_keeps_one_factor() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_SECOND_FACTOR", "required"),
        ],
    )
    .await;
    let bob = app.sign_up("bob@example.com").await;
    let laptop = Device::new("https://example.test");
    let first = passkey(&bob, &laptop, "laptop").await;
    // Showing it anew by his passkey: a session stolen before is no good after.
    let stolen = bob.copied();
    stolen.get("/api/orders").await.ok();
    let asked = bob
        .post("/api/auth/confirm/passkey/begin", json!({}))
        .await
        .ok();
    bob.post(
        "/api/auth/confirm/passkey",
        json!({"ceremony": asked["ceremony"], "credential": laptop.get(&asked["options"], None)}),
    )
    .await
    .ok();
    bob.get("/api/orders").await.ok();
    stolen
        .post("/api/orders", json!({}))
        .await
        .refused(401, "not_signed_in");
    app.later(SignedDuration::from_secs(31));
    stolen
        .get("/api/orders")
        .await
        .refused(401, "not_signed_in");
    // By his password as well.
    let stolen = bob.copied();
    bob.post(
        "/api/auth/confirm",
        json!({"password": roka_testing::PASSWORD}),
    )
    .await
    .ok();
    app.later(SignedDuration::from_secs(31));
    stolen
        .get("/api/orders")
        .await
        .refused(401, "not_signed_in");
    // The one he has he keeps; with another, either may go, and he is signed out elsewhere.
    let (elsewhere, _, done) = by_passkey(&app, &laptop, None).await;
    done.ok();
    let id = first["id"].as_str().unwrap();
    bob.delete(&format!("/api/me/passkeys/{id}"))
        .await
        .refused(422, "last_second_factor");
    let phone = Device::new("https://example.test");
    let second = passkey(&bob, &phone, "phone").await;
    let listed = bob.get("/api/me/passkeys").await.ok();
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["laptop", "phone"]);
    bob.delete(&format!("/api/me/passkeys/{id}")).await.ok();
    elsewhere
        .get("/api/orders")
        .await
        .refused(401, "not_signed_in");
    let (_, _, done) = by_passkey(&app, &laptop, None).await;
    done.refused(401, "login_failed");
    by_passkey(&app, &phone, None).await.2.ok();
    // With the code of his telephone, the last passkey may go; then the code may not.
    let begun = bob.post("/api/me/factor", json!({})).await.ok();
    let secret = begun["secret"].as_str().unwrap().to_owned();
    bob.post(
        "/api/me/factor/verify",
        json!({"code": code_of(&app, &secret)}),
    )
    .await
    .ok();
    let id = second["id"].as_str().unwrap();
    bob.delete(&format!("/api/me/passkeys/{id}")).await.ok();
    bob.delete("/api/me/factor")
        .await
        .refused(422, "last_second_factor");
}

/// Opened by a number, as in an office without names: no passkeys, for a passkey is made for a name; all else as ever.
#[tokio::test]
async fn where_it_is_opened_by_a_number_there_are_no_passkeys() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_PUBLIC_URL", "http://10.0.0.7:8080"),
        ],
    )
    .await;
    let bob = app.sign_up("bob@example.com").await;
    bob.get("/api/orders").await.ok();
    bob.post("/api/me/passkeys/begin", json!({"name": "laptop"}))
        .await
        .refused(503, "passkeys_unavailable");
    app.anyone()
        .post("/api/auth/passkey/begin", json!({}))
        .await
        .refused(503, "passkeys_unavailable");
}

/// Behind a proxy what it adds last counts, and all whose address cannot be told are one: none goes uncounted.
#[tokio::test]
async fn behind_a_proxy_the_address_it_adds_counts_and_an_unknown_one_is_one() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_CLIENT_IP_HEADER", "x-forwarded-for"),
            ("APP_RATE", "1"),
            ("APP_BURST", "1"),
        ],
    )
    .await;
    // What the client writes before the proxy's own is not taken.
    let one = app
        .anyone()
        .with_header("x-forwarded-for", "10.0.0.1, 192.0.2.9");
    let other = app
        .anyone()
        .with_header("x-forwarded-for", "10.0.0.2, 192.0.2.9");
    let elsewhere = app
        .anyone()
        .with_header("x-forwarded-for", "10.0.0.2, 192.0.2.10");
    for _ in 0..8 {
        one.get("/api/stores").await;
    }
    assert_eq!(other.get("/api/stores").await.status, 429);
    assert_eq!(elsewhere.get("/api/stores").await.status, 200);
    // Without the header: nobody knows from where, and all of those are counted together.
    let (a, b) = (app.anyone(), app.anyone());
    for _ in 0..8 {
        a.get("/api/stores").await;
    }
    assert_eq!(b.get("/api/stores").await.status, 429);
}

/// What he changed of his own personal data is in the audit until his account goes: then what it was and became go with it.
#[tokio::test]
async fn the_audit_forgets_his_address_with_his_account() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 5).await;
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    bob.put(
        &format!("/api/orders/{id}/address"),
        json!({"address": "2 Low Road"}),
    )
    .await
    .ok();
    let kept = "SELECT count(*) FROM roka.audit WHERE changes ? 'address' AND personal_of IS NOT NULL AND credential = 'session'";
    assert_eq!(app.sql::<i64>(kept, &[]).await[0], 1);
    // One who did much, and to whose records much was done: more than is cleared at once.
    app.sql::<i32>(
        "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, kind, record_id, op, agent, address, account_id, changes, personal_of, personal)
         SELECT gen_random_uuid(), at, action, outcome, codes, way, cause, kind, record_id, op, agent, '10.1.2.3', account_id, changes, personal_of, personal
         FROM roka.audit, generate_series(1, 2100) WHERE changes ? 'address' AND personal_of IS NOT NULL RETURNING 1",
        &[],
    )
    .await;
    let me = bob.account().await;
    // Of nobody who is still there, and only by the function that looks.
    let runs = app.context().write.get().await.unwrap();
    for (forgets, no) in [
        ("roka_accounts.forget", "only of an account that is closed"),
        ("roka.forget_in_audit", "permission denied"),
    ] {
        let sql = format!(
            "SELECT {forgets}('{me}', now(), '{}', 1000)",
            uuid::Uuid::nil()
        );
        let refused = runs.batch_execute(&sql).await.unwrap_err();
        let said = refused.as_db_error().unwrap().message().to_owned();
        assert!(said.contains(no), "{forgets}: {said}");
    }
    drop(runs);
    bob.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    let left = "SELECT count(*) FROM roka.audit WHERE changes::text LIKE '%Low Road%' OR changes::text LIKE '%High Street%'";
    assert_eq!(app.sql::<i64>(left, &[]).await[0], 0);
    let from = "SELECT count(*) FROM roka.audit WHERE account_id = $1::text::uuid AND (address IS NOT NULL OR agent <> '')";
    assert_eq!(app.sql::<i64>(from, &[&me]).await[0], 0);
    let said = "SELECT sum(rows)::bigint FROM roka.removal WHERE account_id = $1::text::uuid";
    assert!(app.sql::<i64>(said, &[&me]).await[0] > 4200);
}

/// Somebody to whom an order and a product not yet out are nothing asks every route about them: each refuses, and says nothing.
#[tokio::test]
async fn a_stranger_asking_every_route_about_others_records_learns_nothing() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 5).await;
    let hidden = json!({"name": "Hidden tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": false});
    let hidden = manager
        .post(&format!("/api/stores/{store}/products"), hidden)
        .await
        .ok();
    let hidden = hidden["id"].as_str().unwrap().to_owned();
    let (_, other_store, product) = open_store(&app, "other@example.com", 5).await;
    let bob = app.sign_up("bob@example.com").await;
    let bob_order = bob
        .post("/api/orders", order(&other_store, &product, 1))
        .await
        .ok();
    let order_id = bob_order["order"]["id"].as_str().unwrap().to_owned();
    let stranger = app.sign_up("eve@example.com").await;
    let mine = json!({"name": "Mine now", "price": {"amount": 1, "currency": "EUR"}, "stock": 1, "published": true});
    let bodies = [
        ("POST", "/api/orders", order(&other_store, &product, 1)),
        ("POST", "/api/stores/{store}/products", mine.clone()),
        ("PUT", "/api/products/{id}", mine),
    ];
    let found = app
        .strangers(
            &stranger,
            &[&order_id, &hidden, &store],
            &bodies,
            &["1 High Street", "Hidden tea"],
        )
        .await;
    // Everybody sees the stores, and buys there; nobody but its manager puts anything in.
    let everybodys = ["GET /api/stores/{id} 200", "POST /api/orders 201"];
    assert_eq!(found.let_in, everybodys);
    assert!(found.not_reached.is_empty(), "{:?}", found.not_reached);
    assert!(found.not_given.is_empty(), "{:?}", found.not_given);
}

/// Signed in on a device: a token instead of a cookie, listed with his browsers, ended from any of them.
#[tokio::test]
async fn a_device_signs_in_by_a_token_that_its_owner_can_end_from_anywhere() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let answer = app
        .anyone()
        .post(
            "/api/auth/login",
            json!({"login": "ann@example.com", "password": roka_testing::PASSWORD, "device": "Ann's telephone"}),
        )
        .await;
    assert!(answer.headers.get("set-cookie").is_none());
    let token = answer.ok()["token"].as_str().unwrap().to_owned();
    let phone = app
        .anyone()
        .with_header("authorization", &format!("Bearer {token}"));
    assert_eq!(phone.account().await, ann.account().await);
    phone
        .put(
            "/api/me/customer",
            json!({"name": "Ann", "address": "1 High Street"}),
        )
        .await
        .ok();
    // Shown anew on the telephone, it goes on under a new token.
    let again = phone
        .post(
            "/api/auth/confirm",
            json!({"password": roka_testing::PASSWORD}),
        )
        .await
        .ok();
    let renewed = again["token"].as_str().unwrap().to_owned();
    // What it did is known in the audit to be done by a token.
    let by = "SELECT credential FROM roka.audit WHERE action = 'accounts.confirm'";
    assert_eq!(
        app.sql::<Option<String>>(by, &[]).await,
        [Some("token".to_owned())]
    );
    let old = phone;
    let phone = app
        .anyone()
        .with_header("authorization", &format!("Bearer {renewed}"));
    // The former one changes nothing from now on, and is good for looking only a moment longer.
    old.put("/api/me/language", json!({"language": "zh"}))
        .await
        .refused(401, "not_signed_in");
    app.later(SignedDuration::from_secs(31));
    old.get("/api/me").await.refused(401, "not_signed_in");
    phone.get("/api/me").await.ok();
    // Her browser sees it, and ends it.
    let all = ann.get("/api/me/sessions").await.ok();
    let all = all.as_array().unwrap();
    let device = all.iter().find(|s| s["kind"] == "device").unwrap();
    assert_eq!(
        (all.len(), device["name"].as_str()),
        (2, Some("Ann's telephone"))
    );
    assert!(
        all.iter()
            .any(|s| s["kind"] == "browser" && s["this"] == true)
    );
    ann.delete(&format!(
        "/api/me/sessions/{}",
        device["id"].as_str().unwrap()
    ))
    .await
    .ok();
    phone.get("/api/me").await.refused(401, "not_signed_in");
    // Nobody else ends hers.
    let browser = all.iter().find(|s| s["kind"] == "browser").unwrap();
    let eve = app.sign_up("eve@example.com").await;
    eve.delete(&format!(
        "/api/me/sessions/{}",
        browser["id"].as_str().unwrap()
    ))
    .await
    .refused(404, "not_found");
    ann.get("/api/me").await.ok();
}

/// Pages of a site that is listed may call with a token; of another, not. No cookie is ever taken from them.
#[tokio::test]
async fn only_the_sites_listed_may_call_from_their_pages() {
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_CORS_ORIGINS", "https://app.example.org"),
        ],
    )
    .await;
    app.sign_up("ann@example.com").await;
    let from = |site: &str| app.anyone().with_header("origin", site);
    let (before, _) = from("https://app.example.org")
        .with_header("access-control-request-method", "POST")
        .raw(
            Method::OPTIONS,
            "/api/auth/login",
            roka_testing::Body::empty(),
            "",
        )
        .await;
    assert_eq!(before.status, 204);
    assert_eq!(
        before.headers["access-control-allow-origin"],
        "https://app.example.org"
    );
    // Whoever edits a record says which version of it he saw.
    let headers = before.headers["access-control-allow-headers"]
        .to_str()
        .unwrap();
    assert!(headers.split(", ").any(|h| h == "if-match"), "{headers}");
    assert!(
        before
            .headers
            .get("access-control-allow-credentials")
            .is_none()
    );
    let login = json!({"login": "ann@example.com", "password": roka_testing::PASSWORD, "device": "Ann's tablet"});
    let listed = from("https://app.example.org")
        .post("/api/auth/login", login.clone())
        .await;
    assert_eq!(
        listed.headers["access-control-allow-origin"],
        "https://app.example.org"
    );
    // A page reads only the headers it is told it may.
    let may = listed.headers["access-control-expose-headers"].to_str();
    assert!(may.unwrap().contains("retry-after"));
    let token = listed.ok()["token"].as_str().unwrap().to_owned();
    from("https://elsewhere.example.net")
        .post("/api/auth/login", login)
        .await
        .refused(403, "cross_site");
    let (other, _) = from("https://elsewhere.example.net")
        .with_header("access-control-request-method", "POST")
        .raw(
            Method::OPTIONS,
            "/api/auth/login",
            roka_testing::Body::empty(),
            "",
        )
        .await;
    assert!(other.headers.get("access-control-allow-origin").is_none());
    let tablet =
        from("https://app.example.org").with_header("authorization", &format!("Bearer {token}"));
    tablet
        .put(
            "/api/me/customer",
            json!({"name": "Ann", "address": "1 High Street"}),
        )
        .await
        .ok();
}

/// What shows nothing true counts against where it comes from as much as anything else: a flood of made-up tokens is held back.
#[tokio::test]
async fn made_up_tokens_count_against_where_they_come_from() {
    let app = TestApp::start(shop::app(), &[("APP_RATE", "1"), ("APP_BURST", "3")]).await;
    let mut said = Vec::new();
    let from = app.anyone();
    // Somebody not signed in has fifteen at once, as the limits are counted.
    for n in 0..20 {
        let guess = from
            .clone()
            .with_header("authorization", &format!("Bearer rk_{n:064}"));
        said.push(guess.get("/api/me").await.status);
    }
    assert_eq!(said[..15], [401; 15]);
    assert_eq!(said[16..], [429; 4]);
}

/// What is sealed is shown only once that it was seen is written down; what came out of the audit is kept as it was; the half
/// year goes by the database's clock, not the program's.
#[tokio::test]
async fn the_audit_cannot_be_got_round() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 5).await;
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let at = format!(
        "/api/orders/{}/phone",
        placed["order"]["id"].as_str().unwrap()
    );
    let runs = app.context().write.get().await.unwrap();
    // The program cannot change or take out what was taken out of the audit.
    assert!(
        runs.execute("UPDATE roka.removal SET rows = 0", &[])
            .await
            .is_err()
    );
    assert!(runs.execute("DELETE FROM roka.removal", &[]).await.is_err());
    // Where it cannot be written down, the phone is not shown.
    app.sql::<i32>("REVOKE INSERT ON roka.audit FROM roka_app", &[])
        .await;
    let shown = bob.get(&at).await;
    assert_eq!(shown.status, 500, "{}", shown.body);
    assert!(!shown.body.to_string().contains("7946"));
}

/// The audit says what became of a record, and what one that went was.
#[tokio::test]
async fn the_audit_says_what_became_of_a_record_and_what_a_gone_one_was() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 5).await;
    let added = manager
        .post(
            &format!("/api/stores/{store}/products"),
            json!({"name": "Oolong", "price": {"amount": 700, "currency": "EUR"}, "stock": 2, "published": false}),
        )
        .await
        .ok();
    let id = added["id"].as_str().unwrap().to_owned();
    let dearer = json!({"name": "Oolong", "price": {"amount": 800, "currency": "EUR"}, "stock": 2, "published": false});
    let at = format!("/api/products/{id}");
    manager.put(&at, dearer).await.ok();
    manager.delete(&at).await.ok();
    let opened: Vec<String> = app
        .sql(
            "SELECT action FROM roka.audit WHERE kind = 'store' AND record_id = $1::text::uuid",
            &[&store],
        )
        .await;
    assert_eq!(opened, ["stores.post_stores"]);
    let ops: Vec<String> = app
        .sql(
            "SELECT op FROM roka.audit WHERE record_id = $1::text::uuid ORDER BY id",
            &[&id],
        )
        .await;
    assert_eq!(ops, ["insert", "update", "delete"]);
    let changes: Vec<Value> = app
        .sql("SELECT changes FROM roka.audit WHERE action = 'products.put_products_id' AND record_id = $1::text::uuid", &[&id])
        .await;
    // Only what changed. A product has a version, which went up with it.
    let price = |amount: i64| json!({"amount": amount, "currency": "EUR"});
    assert_eq!(
        changes,
        [json!({"price": [price(700), price(800)], "version": [1, 2]})]
    );
    let was: Vec<Value> = app
        .sql(
            "SELECT changes FROM roka.audit WHERE record_id = $1::text::uuid AND op = 'delete'",
            &[&id],
        )
        .await;
    assert_eq!(was[0]["name"], json!(["Oolong", null]));
    assert_eq!(was[0]["stock"], json!([2, null]));
}

/// Leafing through, how many there are is counted on the first page, and on another only where it is asked for.
#[tokio::test]
async fn a_list_counts_on_its_first_page_or_when_asked() {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 5).await;
    for n in 0..3 {
        let product = json!({"name": format!("Tea {n}"), "price": {"amount": 100, "currency": "EUR"}, "stock": 1, "published": true});
        manager
            .post(&format!("/api/stores/{store}/products"), product)
            .await
            .ok();
    }
    let page = |q: &str| format!("/api/products?store_id={store}&page_size=2{q}");
    let first = app.anyone().get(&page("")).await.ok();
    assert_eq!(first["total"], 4);
    let second = app.anyone().get(&page("&page=2")).await.ok();
    assert!(second.get("total").is_none(), "{second}");
    let asked = app.anyone().get(&page("&page=2&count=1")).await.ok();
    assert_eq!(asked["total"], 4);
}

/// By what right this was done to a record the last time, as the audit has it.
async fn done_by(app: &TestApp, action: &str) -> Value {
    let at = format!("/api/audit?action={action}&outcome=done&kind=order");
    let lines = app.admin().await.get(&at).await.ok();
    lines["data"][0]["by"].clone()
}

/// A program that takes payments in a store, as the shop's admin sets it up.
pub(crate) async fn payer(app: &TestApp, store: &str) -> String {
    let (_, account) = app.program("payments").await;
    let account = account.to_string();
    app.grant(&account, "store_clerk", Some(("store", store)))
        .await;
    account
}

#[tokio::test]
async fn another_system_is_told_what_became_of_orders_it_sees_signed_and_nothing_more() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let (_, elsewhere, far) = open_store(&app, "far@example.com", 10).await;
    let admin = app.admin().await;
    let eyes = payer(&app, &store).await;
    // Only to the open internet, or to what the deployment names.
    for url in [
        "https://127.0.0.1/hook",
        "http://hooks.example.com/",
        "https://10.0.0.1/",
    ] {
        let refused = admin
            .post(
                "/api/hooks",
                json!({"url": url, "kinds": ["order"], "account_id": eyes}),
            )
            .await;
        refused.refused(422, "input_invalid");
    }
    admin
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["nothing"], "account_id": eyes}),
        )
        .await
        .refused(422, "input_invalid");
    let made = admin
        .post(
            "/api/hooks",
            json!({"url": format!("{}/in", other.url), "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    let secret = made["secret"].as_str().unwrap().to_owned();
    let bob = app.sign_up("bob@example.com").await;
    let mine = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let theirs = bob
        .post("/api/orders", order(&elsewhere, &far, 1))
        .await
        .ok();
    let id = mine["order"]["id"].as_str().unwrap().to_owned();
    manager
        .post(&format!("/api/orders/{id}/payment"), json!({}))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 2).await;
    let got = other.take();
    // Placed and paid, of the store it sees; nothing of the other store's.
    assert_eq!(got.len(), 2, "{got:?}");
    let told: Vec<Value> = got
        .iter()
        .map(|g| serde_json::from_slice(&g.body).unwrap())
        .collect();
    assert_eq!(told[0]["type"], "order.created");
    assert_eq!(told[1]["type"], "order.updated");
    assert_eq!(told[1]["data"]["id"], id.as_str());
    assert!(
        !told
            .iter()
            .any(|t| t["data"]["id"] == theirs["order"]["id"])
    );
    // Only which one: what is in it is fetched with the other's own key.
    assert!(told[1]["data"].get("address").is_none() && told[1]["data"].get("total").is_none());
    for one in &got {
        let header = |n: &str| one.headers.get(n).unwrap().to_str().unwrap().to_owned();
        let at: i64 = header("webhook-timestamp").parse().unwrap();
        assert_eq!(
            header("webhook-signature"),
            roka::hooks::signature(&[&secret], &header("webhook-id"), at, &one.body)
        );
        assert_eq!(one.path, "/in");
    }
    // A new secret: both sign for a day.
    let hook = made["hook"]["id"].as_str().unwrap();
    let newer = admin
        .post(&format!("/api/hooks/{hook}/secret"), json!({}))
        .await
        .ok();
    bob.post(&format!("/api/orders/{id}/cancel"), json!({}))
        .await
        .refused(422, "order_not_open");
    // Not by who took the payment.
    admin
        .post(&format!("/api/orders/{id}/refund"), json!({}))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    let got = other.take();
    let signed = got[0]
        .headers
        .get("webhook-signature")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(signed.split(' ').count(), 2, "{signed}");
    let newer = newer["secret"].as_str().unwrap();
    let at: i64 = got[0].headers["webhook-timestamp"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let id_of = got[0].headers["webhook-id"].to_str().unwrap();
    assert!(signed.starts_with(&roka::hooks::signature(&[newer], id_of, at, &got[0].body)));
    let deliveries = admin
        .get(&format!("/api/hooks/{hook}/deliveries"))
        .await
        .ok();
    let states: Vec<&str> = deliveries["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["state"].as_str().unwrap())
        .collect();
    assert!(
        states.contains(&"not_seen") && states.iter().filter(|s| **s == "sent").count() == 3,
        "{states:?}"
    );
}

#[tokio::test]
async fn whoever_made_a_hook_and_does_not_look_after_the_system_is_told_that_it_stopped() {
    let other = roka_testing::Receiver::start().await;
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_OUTGOING_ALLOW", &*other.allow()),
    ];
    let app = TestApp::start(shop::app(), &settings).await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let eyes = payer(&app, &store).await;
    let new = json!({"url": other.url, "kinds": ["order"], "account_id": eyes});
    app.admin().await.post("/api/hooks", new).await.ok();
    let bob = app.sign_up("bob@example.com").await;
    let sql = "UPDATE roka_hooks.hook SET created_by = $1::text::uuid, failing_since = $2, failures = 9 RETURNING failures";
    let since = app.now() - SignedDuration::from_hours(96);
    let _: Vec<i32> = app.sql(sql, &[&bob.account().await, &since]).await;
    other.answers(500);
    let new = order(&store, &product, 1);
    bob.post("/api/orders", new).await.ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    app.work().await;
    let mine = bob.get("/api/me/notices").await.ok();
    let all = mine["data"].as_array().unwrap().iter();
    let stopped = all.filter(|n| n["kind"] == "roka.hooks.stopped");
    assert_eq!(stopped.count(), 1, "{mine}");
}

#[tokio::test]
async fn a_hook_that_fails_is_tried_again_stopped_after_three_days_and_given_what_waited() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let admin = app.admin().await;
    let eyes = payer(&app, &store).await;
    let made = admin
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    let hook = made["hook"]["id"].as_str().unwrap().to_owned();
    other.answers(500);
    let bob = app.sign_up("bob@example.com").await;
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    assert_eq!(other.take().len(), 1);
    // Tried again for about a day; then it waits for a person, who can send it again.
    for _ in 0..24 {
        app.later(SignedDuration::from_hours(2));
        app.rounds().await;
        app.work().await;
    }
    let tried = other.take().len();
    assert_eq!(tried, 6, "six times again, over a day and a half at most");
    assert_eq!(admin.get("/api/hooks").await.ok()[0]["active"], true);
    // What fails on after three days on end stops it.
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    for _ in 0..4 {
        app.later(SignedDuration::from_hours(8));
        app.rounds().await;
        app.work().await;
    }
    other.take();
    let hooks = admin.get("/api/hooks").await.ok();
    assert_eq!(hooks[0]["active"], false, "three days on end: stopped");
    let inbox = manager.get("/api/me/notices").await.ok();
    assert!(
        inbox["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["kind"] != "roka.hooks.stopped")
    );
    let mine = admin.get("/api/me/notices").await.ok();
    // He made it and looks after the system too: he is told as that, and not twice.
    let all = mine["data"].as_array().unwrap().iter();
    let of_it = all.filter(|n| n["text"].as_str().unwrap().contains("stopped"));
    let kinds: Vec<&Value> = of_it.map(|n| &n["kind"]).collect();
    assert_eq!(kinds, ["roka.watch"], "{mine}");
    // While it is off what changes waits; on again, it goes.
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let held = || async {
        let held: Vec<i64> = app
            .sql(
                "SELECT count(*) FROM roka_hooks.delivery WHERE state = 'held'",
                &[],
            )
            .await;
        held[0]
    };
    for _ in 0..100 {
        app.program.run_round("hooks.tail").await.unwrap();
        if held().await == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    app.work().await;
    assert!(other.take().is_empty());
    other.answers(200);
    admin
        .post(
            "/api/auth/confirm",
            json!({"password": roka_testing::PASSWORD}),
        )
        .await
        .ok();
    admin
        .put(
            &format!("/api/hooks/{hook}"),
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes, "active": true}),
        )
        .await
        .ok();
    app.work().await;
    // The one that was failing when it stopped, and the one made while it was off.
    assert_eq!(other.take().len(), 2);
    let failed = admin
        .get(&format!("/api/hooks/{hook}/deliveries"))
        .await
        .ok();
    let failed = failed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["state"] == "failed" || d["state"] == "sent")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    admin
        .post(&format!("/api/hooks/deliveries/{failed}/again"), json!({}))
        .await
        .ok();
    app.work().await;
    assert_eq!(other.take().len(), 1);
}

#[tokio::test]
async fn a_hook_is_not_led_inward_by_a_redirect() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let admin = app.admin().await;
    let eyes = payer(&app, &store).await;
    admin
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    // It answers: go to the metadata of the cloud machine. That is no answer that went through, and it is not followed.
    other.answers(307);
    app.sign_up("bob@example.com")
        .await
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    assert_eq!(other.take().len(), 1);
    let deliveries = admin.get("/api/hooks").await.ok();
    assert!(deliveries[0]["failing_since"].is_string());
}

pub(crate) fn signed(
    secret: &str,
    id: &str,
    at: i64,
    body: &Value,
) -> (Vec<(String, String)>, Vec<u8>) {
    let bytes = serde_json::to_vec(body).unwrap();
    let headers = vec![
        ("webhook-id".to_owned(), id.to_owned()),
        ("webhook-timestamp".to_owned(), at.to_string()),
        (
            "webhook-signature".to_owned(),
            roka::hooks::signature(&[secret], id, at, &bytes),
        ),
    ];
    (headers, bytes)
}

pub(crate) async fn sent_in(app: &TestApp, headers: &[(String, String)], body: Vec<u8>) -> u16 {
    let mut from = app.anyone();
    for (n, v) in headers {
        from = from.with_header(n, v);
    }
    let (answer, _) = from
        .raw(
            Method::POST,
            "/api/inbound/payments",
            roka_testing::Body::from(body),
            "application/json",
        )
        .await;
    answer.status
}

#[tokio::test]
async fn what_the_payment_provider_sends_is_taken_once_when_it_is_signed_and_new() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let account = payer(&app, &store).await;
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    let now = app.now().as_second();
    let (headers, body) = signed(secret, "msg_1", now, &json!({"order": id}));
    // Nobody said as whom it is done: nobody is let in.
    assert_eq!(sent_in(&app, &headers, body.clone()).await, 401);
    app.admin()
        .await
        .put(
            "/api/inbound/sources/payments",
            json!({"account_id": account, "secret": secret}),
        )
        .await
        .ok();
    // A byte changed, an old one, another secret: refused, and kept nowhere.
    let mut changed = body.clone();
    changed.push(b' ');
    assert_eq!(sent_in(&app, &headers, changed).await, 401);
    let (old, old_body) = signed(secret, "msg_2", now - 600, &json!({"order": id}));
    assert_eq!(sent_in(&app, &old, old_body).await, 401);
    let (other, other_body) = signed(
        "whsec_bm90IHRoZSBzZWNyZXQgb2YgdGhlbQ==",
        "msg_3",
        now,
        &json!({"order": id}),
    );
    assert_eq!(sent_in(&app, &other, other_body).await, 401);
    // Three times the same: done once.
    for _ in 0..3 {
        assert_eq!(sent_in(&app, &headers, body.clone()).await, 204);
    }
    app.work().await;
    let seen = bob.get(&format!("/api/orders/{id}")).await.ok();
    assert_eq!(seen["order"]["status"], "paid");
    // By the grant of the account it is taken as.
    let by = done_by(&app, "payments.inbound").await;
    assert_eq!(by["grants"][0]["role"], "store_clerk");
    assert_eq!(by["grants"][0]["account_id"], json!(account));
    let refused: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka.audit WHERE action = 'hooks.arrive' AND outcome = 'refused'",
            &[],
        )
        .await;
    // One line of the audit a minute, however many came.
    assert_eq!(refused, [1]);
    let kept: Vec<i64> = app
        .sql("SELECT count(*) FROM roka_hooks.received", &[])
        .await;
    assert_eq!(kept, [1]);
    // The same said again in another message is nothing new, and nobody has to look at it.
    let (again, again_body) = signed(secret, "msg_0", now, &json!({"order": id}));
    assert_eq!(sent_in(&app, &again, again_body).await, 204);
    app.work().await;
    let stuck = app.admin().await.get("/api/inbound/stuck").await.ok()["data"].take();
    assert_eq!(stuck, json!([]));
    let receipts =
        "SELECT count(*) FROM roka.audit WHERE action = 'payments.inbound' AND op = 'update'";
    assert_eq!(app.sql::<i64>(receipts, &[]).await, [1]);
    // What cannot be done waits for a person, and is done again when asked: it was cancelled before.
    let cancelled = async || {
        let placed = bob.post("/api/orders", order(&store, &product, 1)).await;
        let id = placed.ok()["order"]["id"].as_str().unwrap().to_owned();
        let cancel = format!("/api/orders/{id}/cancel");
        bob.post(&cancel, json!({})).await.ok();
        id
    };
    let id = cancelled().await;
    let (again, again_body) = signed(secret, "msg_4", now, &json!({"order": id}));
    assert_eq!(sent_in(&app, &again, again_body).await, 204);
    app.work().await;
    let stuck = app.admin().await.get("/api/inbound/stuck").await.ok()["data"].take();
    assert_eq!(stuck[0]["their_id"], "msg_4");
    assert!(stuck[0]["body"].as_str().unwrap().contains(&id));
    assert_eq!(
        stuck[0]["refusal"],
        json!({"status": 422, "code": "order_not_open"})
    );
    // Whoever has it done again sees what came of it.
    let admin = app.admin().await;
    let at = format!("/api/inbound/received/{}", stuck[0]["id"].as_str().unwrap());
    admin.post(&format!("{at}/again"), json!({})).await.ok();
    let waiting = admin.get(&at).await.ok();
    assert_eq!(
        (&waiting["state"], &waiting["error"]),
        (&json!("waiting"), &json!(null))
    );
    app.work().await;
    let seen = admin.get(&at).await.ok();
    assert_eq!(
        (&seen["state"], &seen["refusal"]["code"]),
        (&json!("stuck"), &json!("order_not_open"))
    );
    app.sql::<i32>(
        "UPDATE shop.orders SET status = 'placed', paid_at = NULL WHERE id = $1::text::uuid RETURNING 1",
        &[&id],
    )
    .await;
    admin.post(&format!("{at}/again"), json!({})).await.ok();
    app.work().await;
    let seen = admin.get(&at).await.ok();
    assert_eq!(
        (&seen["state"], &seen["error"]),
        (&json!("done"), &json!(null))
    );
    // One nobody wants any more waits for nobody: it is known again, not done, and who let it go said why.
    let id = cancelled().await;
    let (twice, twice_body) = signed(secret, "msg_5", now, &json!({"order": id}));
    assert_eq!(sent_in(&app, &twice, twice_body.clone()).await, 204);
    app.work().await;
    let stuck = admin.get("/api/inbound/stuck").await.ok()["data"].take();
    let at = format!("/api/inbound/received/{}", stuck[0]["id"].as_str().unwrap());
    let why = json!({"why": "paid by hand"});
    bob.post(&format!("{at}/drop"), why.clone())
        .await
        .refused(403, "not_allowed");
    admin.post(&format!("{at}/drop"), why.clone()).await.ok();
    assert_eq!(
        admin.get("/api/inbound/stuck").await.ok()["data"],
        json!([])
    );
    assert_eq!(sent_in(&app, &twice, twice_body).await, 204);
    app.work().await;
    let seen = admin.get(&at).await.ok();
    assert_eq!(
        (&seen["state"], &seen["dropped"], &seen["refusal"]["code"]),
        (
            &json!("dropped"),
            &json!("paid by hand"),
            &json!("order_not_open")
        )
    );
    for does in ["again", "drop"] {
        admin
            .post(&format!("{at}/{does}"), why.clone())
            .await
            .refused(422, "not_stuck");
    }
    let said: Vec<String> = app
        .sql(
            "SELECT detail->>'why' FROM roka.audit WHERE action = 'hooks.post_inbound_received_id_drop' AND outcome = 'done'",
            &[],
        )
        .await;
    assert_eq!(said, ["paid by hand"]);
}

#[tokio::test]
async fn whoever_reads_in_chinese_is_told_in_chinese_and_the_rest_in_english() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    // Signing up asks in Chinese: the letter is in Chinese, with HTML beside it.
    let ann = app
        .anyone()
        .with_header("accept-language", "zh-CN,zh;q=0.9,en;q=0.5");
    ann.post("/api/auth/register", json!({"email": "ann@example.com"}))
        .await
        .ok();
    app.work().await;
    let letter = app.mails().pop().unwrap();
    assert_eq!(
        (letter.language.as_str(), letter.subject.as_str()),
        ("zh", "shop：你的账号")
    );
    assert!(
        letter
            .html
            .as_deref()
            .unwrap()
            .contains("<a href=\"https://example.test")
    );
    let bob = app.sign_up("bob@example.com").await;
    bob.put("/api/me/language", json!({"language": "zh"}))
        .await
        .ok();
    bob.put("/api/me/language", json!({"language": "tlh"}))
        .await
        .refused(422, "language_unknown");
    assert_eq!(bob.get("/api/me").await.ok()["language"], "zh");
    let cid = app.sign_up("cid@example.com").await;
    for who in [&bob, &cid] {
        let placed = who
            .post("/api/orders", order(&store, &product, 1))
            .await
            .ok();
        let id = placed["order"]["id"].as_str().unwrap().to_owned();
        manager
            .post(&format!("/api/orders/{id}/payment"), json!({}))
            .await
            .ok();
    }
    app.work().await;
    let bobs = bob.get("/api/me/notices").await.ok();
    assert!(
        bobs["data"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("你的订单")
    );
    let cids = cid.get("/api/me/notices").await.ok();
    assert!(
        cids["data"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Your order")
    );
    let receipts = app.mails();
    let to = |a: &str| receipts.iter().find(|m| m.to == a).unwrap().clone();
    assert_eq!(to("bob@example.com").subject, "你的收据");
    assert_eq!(to("cid@example.com").subject, "Your receipt");
}

#[tokio::test]
async fn quiet_hours_hold_what_goes_out_and_ten_minutes_gather_the_rest() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let bob = app.sign_up("bob@example.com").await;
    app.mails();
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "mail"}]}),
    )
    .await
    .ok();
    // The clock stands at 09:00 UTC: quiet from 08:00 to 10:00 there.
    bob.put(
        "/api/me/notices/quiet",
        json!({"starts": "08:00", "ends": "10:00", "zone": "UTC"}),
    )
    .await
    .ok();
    let pay = |order: Value| {
        let manager = &manager;
        async move {
            let id = order["order"]["id"].as_str().unwrap().to_owned();
            manager
                .post(&format!("/api/orders/{id}/payment"), json!({}))
                .await
                .ok();
        }
    };
    pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    app.work().await;
    let paid = |mails: Vec<roka_testing::Sent>| {
        mails
            .into_iter()
            .filter(|m| m.text.contains("is paid"))
            .collect::<Vec<_>>()
    };
    assert!(paid(app.mails()).is_empty(), "quiet");
    assert_eq!(
        bob.get("/api/me/notices").await.ok()["unread"],
        1,
        "the inbox has it at once"
    );
    app.later(SignedDuration::from_hours(1));
    app.work().await;
    assert_eq!(paid(app.mails()).len(), 1);
    // Two more within ten minutes go together at the end of them.
    pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    app.work().await;
    assert!(paid(app.mails()).is_empty());
    app.later(SignedDuration::from_mins(10));
    app.work().await;
    let gathered = app.mails();
    assert_eq!(gathered.len(), 1, "{gathered:?}");
    assert!(
        gathered[0].text.contains("2 of the same kind"),
        "{}",
        gathered[0].text
    );
}

/// What is told of changes waits only for transactions of this database: one left open in another database of the same server
/// (another system's, or another test's) holds nothing back.
#[tokio::test]
async fn a_transaction_open_in_another_database_of_the_server_holds_no_change_back() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let after = manager.get("/api/changes?kinds=order").await.ok()["after"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = roka_database::single(&roka_testing::server())
        .await
        .unwrap();
    other
        .batch_execute("BEGIN; SELECT pg_current_xact_id()")
        .await
        .unwrap();
    let bob = app.sign_up("bob@example.com").await;
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let mut told = 0;
    for _ in 0..40 {
        let got = manager
            .get(&format!("/api/changes?kinds=order&after={after}"))
            .await
            .ok();
        told = got["data"].as_array().unwrap().len();
        if told > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    other.batch_execute("COMMIT").await.unwrap();
    assert_eq!(told, 1, "held back by a transaction of another database");
}

#[tokio::test]
async fn whoever_fetches_the_changes_learns_only_of_what_he_sees_gone_ones_too() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let (bob, cid) = (
        app.sign_up("bob@example.com").await,
        app.sign_up("cid@example.com").await,
    );
    let start = |c: &Client| {
        let c = c.clone();
        async move {
            c.get("/api/changes?kinds=order,product").await.ok()["after"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (from_bob, from_manager) = (start(&bob).await, start(&manager).await);
    let mine = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    cid.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let hidden = json!({"name": "Not yet", "price": {"amount": 100, "currency": "EUR"}, "stock": 1, "published": false});
    let hidden = manager
        .post(&format!("/api/stores/{store}/products"), hidden)
        .await
        .ok();
    let hidden = hidden["id"].as_str().unwrap().to_owned();
    manager
        .delete(&format!("/api/products/{hidden}"))
        .await
        .ok();
    // Until the transactions of others on the same server are over, nothing more is known: asked again until it is. "From now
    // on" begins at the oldest transaction still under way on the server, so a change from just before may come too.
    let fetch = |c: Client, after: String, done: fn(&[Value], &str) -> bool, hidden: String| async move {
        for _ in 0..100 {
            let got = c
                .get(&format!("/api/changes?kinds=order,product&after={after}"))
                .await
                .ok();
            if done(got["data"].as_array().unwrap(), &hidden) {
                return got;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("what was waited for did not come");
    };
    let bobs = fetch(
        bob.clone(),
        from_bob,
        |all, _| all.iter().any(|c| c["kind"] == "order"),
        hidden.clone(),
    )
    .await;
    let data = bobs["data"].as_array().unwrap();
    let his: Vec<&Value> = data
        .iter()
        .filter(|c| c["kind"] == "order")
        .map(|c| &c["id"])
        .collect();
    assert_eq!(
        his,
        [&mine["order"]["id"]],
        "his order only, not cid's: {bobs}"
    );
    assert!(
        !data.iter().any(|c| c["id"] == hidden.as_str()),
        "not what only editors saw: {bobs}"
    );
    // Two orders, and the product that is gone: its making is told no more, for it is not there to be seen.
    let managers = fetch(
        manager.clone(),
        from_manager,
        |all, hidden| all.iter().any(|c| c["id"] == hidden && c["op"] == "delete"),
        hidden.clone(),
    )
    .await;
    let data = managers["data"].as_array().unwrap();
    assert_eq!(
        data.iter().filter(|c| c["kind"] == "order").count(),
        2,
        "{managers}"
    );
    assert!(
        !data
            .iter()
            .any(|c| c["id"] == hidden.as_str() && c["op"] == "insert"),
        "{managers}"
    );
    // Asked again from where it ended, nothing more.
    let after = managers["after"].as_str().unwrap();
    let again = manager
        .get(&format!("/api/changes?kinds=order,product&after={after}"))
        .await
        .ok();
    assert!(again["data"].as_array().unwrap().is_empty());
    bob.get("/api/changes?kinds=nothing")
        .await
        .refused(422, "kind_unknown");
}

#[tokio::test]
async fn mail_that_comes_back_stops_going_there_and_he_is_told_to_give_another_address() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "mail"}]}),
    )
    .await
    .ok();
    let (_, reporter) = app.program("mail_reports").await;
    let token = "the token the mail provider shows";
    app.admin()
        .await
        .put(
            "/api/inbound/sources/mail_reports",
            json!({"account_id": reporter.to_string(), "secret": token}),
        )
        .await
        .ok();
    let report = serde_json::to_vec(&json!({"id": "r1", "address": "bob@example.com"})).unwrap();
    let (answer, _) = app
        .anyone()
        .with_header("x-report-token", "a guess")
        .raw(
            Method::POST,
            "/api/inbound/mail_reports",
            roka_testing::Body::from(report.clone()),
            "application/json",
        )
        .await;
    assert_eq!(answer.status, 401);
    let (answer, _) = app
        .anyone()
        .with_header("x-report-token", token)
        .raw(
            Method::POST,
            "/api/inbound/mail_reports",
            roka_testing::Body::from(report),
            "application/json",
        )
        .await;
    assert_eq!(answer.status, 204);
    app.work().await;
    // Once may be the other side's mistake.
    assert_eq!(bob.get("/api/me").await.ok()["email_bounced"], false);
    let again = serde_json::to_vec(&json!({"id": "r2", "address": "bob@example.com"})).unwrap();
    let (answer, _) = app
        .anyone()
        .with_header("x-report-token", token)
        .raw(
            Method::POST,
            "/api/inbound/mail_reports",
            roka_testing::Body::from(again),
            "application/json",
        )
        .await;
    assert_eq!(answer.status, 204);
    app.work().await;
    assert_eq!(bob.get("/api/me").await.ok()["email_bounced"], true);
    let inbox = bob.get("/api/me/notices").await.ok();
    assert_eq!(inbox["data"][0]["kind"], "roka.notices.address_bounced");
    app.mails();
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    manager
        .post(&format!("/api/orders/{id}/payment"), json!({}))
        .await
        .ok();
    app.work().await;
    assert!(
        !app.mails().iter().any(|m| m.to == "bob@example.com"),
        "nothing goes there any more"
    );
    // Who manages accounts says it takes mail again.
    let bobs = bob.account().await;
    app.admin()
        .await
        .post(&format!("/api/accounts/{bobs}/email/takes"), json!({}))
        .await
        .ok();
    assert_eq!(bob.get("/api/me").await.ok()["email_bounced"], false);
    // It bounces twice again, and he verifies the same address anew.
    for nth in ["r3", "r4"] {
        let report = serde_json::to_vec(&json!({"id": nth, "address": "bob@example.com"})).unwrap();
        let (answer, _) = app
            .anyone()
            .with_header("x-report-token", token)
            .raw(
                Method::POST,
                "/api/inbound/mail_reports",
                roka_testing::Body::from(report),
                "application/json",
            )
            .await;
        assert_eq!(answer.status, 204);
        app.work().await;
    }
    assert_eq!(bob.get("/api/me").await.ok()["email_bounced"], true);
    bob.post(
        "/api/auth/confirm",
        json!({"password": roka_testing::PASSWORD}),
    )
    .await
    .ok();
    app.mails();
    // One letter a minute goes to an address.
    app.later(SignedDuration::from_mins(2));
    bob.put("/api/me/email", json!({"email": "bob@example.com"}))
        .await
        .ok();
    app.work().await;
    let again = app.link_to("bob@example.com");
    app.anyone()
        .post("/api/auth/email/complete", json!({"secret": again}))
        .await
        .ok();
    assert_eq!(bob.get("/api/me").await.ok()["email_bounced"], false);
}

#[tokio::test]
async fn what_is_the_same_for_all_is_known_again_by_its_print_and_packed_and_what_is_for_one_only_for_our_pages()
 {
    let app = shop().await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 10).await;
    // Enough of them that packing pays.
    for n in 0..20 {
        let product = json!({"name": format!("Tea number {n}"), "price": {"amount": 1250, "currency": "EUR"}, "stock": 1, "published": true});
        manager
            .post(&format!("/api/stores/{store}/products"), product)
            .await
            .ok();
    }
    let ask = |who: Client, headers: Vec<(&'static str, String)>| async move {
        let mut who = who;
        for (n, v) in headers {
            who = who.with_header(n, &v);
        }
        who.raw(
            Method::GET,
            "/api/products?limit=50",
            roka_testing::Body::empty(),
            "",
        )
        .await
    };
    let (first, bytes) = ask(app.anyone(), vec![]).await;
    let print = first.headers["etag"].to_str().unwrap().to_owned();
    assert_eq!(first.headers["cache-control"], "no-cache");
    assert!(
        first.headers.get("content-encoding").is_none(),
        "nobody asked for it packed"
    );
    let (again, nothing) = ask(app.anyone(), vec![("if-none-match", print.clone())]).await;
    assert_eq!((again.status, nothing.len()), (304, 0));
    let (packed, small) = ask(app.anyone(), vec![("accept-encoding", "gzip".to_owned())]).await;
    assert_eq!(packed.headers["content-encoding"], "gzip");
    assert!(
        small.len() < bytes.len() / 2,
        "{} of {}",
        small.len(),
        bytes.len()
    );
    // Another print once something changed.
    manager
        .post(&format!("/api/stores/{store}/products"), json!({"name": "One more", "price": {"amount": 100, "currency": "EUR"}, "stock": 1, "published": true}))
        .await
        .ok();
    let (changed, _) = ask(app.anyone(), vec![("if-none-match", print.clone())]).await;
    assert_eq!(changed.status, 200);
    // Who is somebody may see more than others: his answer has no print, is not kept, is not packed for whoever had it asked.
    let (his, _) = ask(
        manager.clone(),
        vec![
            ("accept-encoding", "gzip".to_owned()),
            ("if-none-match", print),
        ],
    )
    .await;
    assert_eq!(his.status, 200);
    assert!(his.headers.get("etag").is_none() && his.headers.get("content-encoding").is_none());
    assert_eq!(his.headers["cache-control"], "no-store");
    // But where one of our own pages asked for it: no other site has his browser do that.
    for (from, packed) in [("same-origin", true), ("cross-site", false)] {
        let headers = vec![
            ("accept-encoding", "gzip".to_owned()),
            ("sec-fetch-site", from.to_owned()),
        ];
        let (his, small) = ask(manager.clone(), headers).await;
        assert_eq!(his.status, 200, "{from}");
        assert_eq!(
            his.headers.get("content-encoding").is_some(),
            packed,
            "{from}"
        );
        assert_eq!(small.len() < bytes.len() / 2, packed, "{from}");
    }
}

#[tokio::test]
async fn two_who_edit_a_product_at_once_the_second_is_told_it_changed_meanwhile() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let clerk = app.sign_up("clerk@example.com").await;
    app.grant(
        &clerk.account().await,
        "store_clerk",
        Some(("store", &store)),
    )
    .await;
    let seen = manager.get(&format!("/api/products/{product}")).await.ok();
    assert_eq!(seen["version"], 1);
    let edit = |name: &str| json!({"name": name, "price": {"amount": 1300, "currency": "EUR"}, "stock": 10, "published": true});
    let path = format!("/api/products/{product}");
    // Both saw the first version; the first to save makes it the second.
    let first = manager
        .clone()
        .with_header("if-match", "\"1\"")
        .put(&path, edit("Green tea, new"))
        .await
        .ok();
    assert_eq!(first["version"], 2);
    clerk
        .clone()
        .with_header("if-match", "\"1\"")
        .put(&path, edit("Green tea, other"))
        .await
        .refused(409, "changed_meanwhile");
    assert_eq!(manager.get(&path).await.ok()["name"], "Green tea, new");
    // He looks again and saves what he saw.
    let again = clerk
        .clone()
        .with_header("if-match", "2")
        .put(&path, edit("Green tea, other"))
        .await
        .ok();
    assert_eq!(again["version"], 3);
    // Who says nothing saves over it, as before.
    assert_eq!(
        manager.put(&path, edit("Green tea")).await.ok()["version"],
        4
    );
    manager
        .clone()
        .with_header("if-match", "soon")
        .put(&path, edit("x"))
        .await
        .refused(400, "if_match_invalid");
    // What the audit kept says the version, and so does what others are told.
    let changes: Vec<serde_json::Value> = app
        .sql(
            "SELECT changes FROM roka.audit WHERE kind = 'product' AND op = 'update' ORDER BY id",
            &[],
        )
        .await;
    assert_eq!(changes[0]["version"], json!([1, 2]));
}

#[tokio::test]
async fn who_is_about_to_go_is_shown_what_goes_and_may_take_all_that_is_known_of_him() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    bob.put(
        "/api/me/customer",
        json!({"name": "Bob", "address": "1 High Street"}),
    )
    .await
    .ok();
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    let preview = bob.get("/api/me/close").await.ok();
    let names = |part: &str| -> Vec<String> {
        preview[part]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        names("goes"),
        ["account", "notices", "customer", "provider.signed_in"]
    );
    assert_eq!(names("stays"), ["audit"]);
    assert!(preview["stays"][0]["why"].is_string());
    assert_eq!(
        preview["emptied"],
        json!([{"kind": "order", "count": 1, "fields": ["address", "phone"]}])
    );
    let known = bob.post("/api/me/known", json!({})).await.ok();
    assert_eq!(known["known"]["customer"]["name"], "Bob");
    assert_eq!(
        known["known"]["account"]["logins"][0]["value"],
        "bob@example.com"
    );
    assert_eq!(known["records"]["order"][0]["id"], id.as_str());
    assert_eq!(known["records"]["order"][0]["address"], "1 High Street");
    // What the store put on it is no data of his: only what the order says of him.
    let fields: Vec<_> = known["records"]["order"][0]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(fields, ["id", "address", "phone"]);
    assert!(
        known["known"]["audit"]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["action"] == "orders.post_orders")
    );
    // That he asked is in the audit; what was given is not kept as an answer.
    let asked: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka.audit WHERE action = 'known.export_mine'",
            &[],
        )
        .await;
    assert_eq!(asked, [1]);
    let kept: Vec<i64> = app
        .sql("SELECT count(*) FROM roka.request WHERE action = 'known.export_mine' AND kept ? 'body'", &[])
        .await;
    assert_eq!(kept, [0]);
    // Whoever manages accounts may look for another who holds no more than he; a store's manager may not.
    let bobs = bob.account().await;
    app.admin()
        .await
        .get(&format!("/api/accounts/{bobs}/close"))
        .await
        .ok();
    manager
        .get(&format!("/api/accounts/{bobs}/close"))
        .await
        .refused(403, "not_allowed");
    // He goes: his order stays with the store, without where it went or how to call him.
    bob.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    let seen = manager.get(&format!("/api/orders/{id}")).await.ok();
    assert_eq!(
        (
            seen["order"]["address"].clone(),
            seen["order"]["phone"].clone()
        ),
        (json!(""), json!(null))
    );
}

/// What an assistant's program sends, as it would: form-encoded to the token endpoint, JSON-RPC to /mcp.
async fn form(app: &TestApp, body: &str) -> Value {
    let (answer, _) = app
        .anyone()
        .raw(
            Method::POST,
            "/api/oauth/token",
            roka_testing::Body::from(body.to_owned()),
            "application/x-www-form-urlencoded",
        )
        .await;
    answer.body
}

async fn mcp(
    app: &TestApp,
    token: &str,
    method: &str,
    params: Value,
) -> (u16, Value, roka_testing::HeaderMap) {
    let message =
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .unwrap();
    let (answer, _) = app
        .anyone()
        .with_header("authorization", &format!("Bearer {token}"))
        .raw(
            Method::POST,
            "/mcp",
            roka_testing::Body::from(message),
            "application/json",
        )
        .await;
    (answer.status, answer.body, answer.headers)
}

#[tokio::test]
async fn an_assistant_is_let_in_to_the_tools_given_reads_as_him_and_changes_only_what_he_confirms()
{
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    let client = app
        .anyone()
        .post(
            "/api/oauth/register",
            json!({"client_name": "Helper", "redirect_uris": ["https://assistant.example/cb"]}),
        )
        .await
        .ok();
    let client = client["client_id"].as_str().unwrap().to_owned();
    app.anyone()
        .post(
            "/api/oauth/register",
            json!({"client_name": "Evil", "redirect_uris": ["javascript:alert(1)"]}),
        )
        .await
        .refused(422, "input_invalid");
    // RFC 7636's example.
    let (verifier, challenge) = (
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
    );
    let asking = format!(
        "client_id={client}&redirect_uri=https://assistant.example/cb&code_challenge={challenge}&code_challenge_method=S256&state=s1"
    );
    let asked = bob
        .get(&format!("/api/oauth/authorize?{asking}"))
        .await
        .ok();
    assert_eq!(asked["client_name"], "Helper");
    let names: Vec<&str> = asked["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"orders.order.cancel"), "{names:?}");
    let yes = |tools: Value| json!({"client_id": client, "redirect_uri": "https://assistant.example/cb", "code_challenge": challenge, "code_challenge_method": "S256", "state": "s1", "tools": tools});
    bob.post("/api/oauth/authorize", json!({"client_id": client, "redirect_uri": "https://elsewhere.example/cb", "code_challenge": challenge, "code_challenge_method": "S256", "tools": []}))
        .await
        .refused(422, "redirect_unknown");
    let back = bob
        .post(
            "/api/oauth/authorize",
            yes(json!([
                "orders.list_order",
                "orders.order.cancel",
                "orders.put_orders_id_address"
            ])),
        )
        .await
        .ok();
    let back = back["redirect"].as_str().unwrap();
    assert!(
        back.starts_with("https://assistant.example/cb?code=") && back.ends_with("&state=s1"),
        "{back}"
    );
    let code = back
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let exchange = |verifier: &str| {
        format!(
            "grant_type=authorization_code&code={code}&redirect_uri=https://assistant.example/cb&client_id={client}&code_verifier={verifier}"
        )
    };
    // Without the secret only the assistant had, nothing; and the code is gone with that try.
    assert_eq!(
        form(&app, &exchange("x".repeat(43).as_str())).await["error"],
        "invalid_grant"
    );
    let back = bob
        .post(
            "/api/oauth/authorize",
            yes(json!([
                "orders.list_order",
                "orders.order.cancel",
                "orders.put_orders_id_address"
            ])),
        )
        .await
        .ok();
    let code = back["redirect"]
        .as_str()
        .unwrap()
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let exchange = format!(
        "grant_type=authorization_code&code={code}&redirect_uri=https://assistant.example/cb&client_id={client}&code_verifier={verifier}"
    );
    let tokens = form(&app, &exchange).await;
    assert_eq!(tokens["token_type"], "Bearer", "{tokens}");
    // A code shown again is refused, and ends what it was taken for: that is another test.
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let (status, init, _) = mcp(
        &app,
        &access,
        "initialize",
        json!({"protocolVersion": "2025-06-18"}),
    )
    .await;
    assert_eq!(
        (status, init["result"]["protocolVersion"].clone()),
        (200, json!("2025-06-18"))
    );
    let (_, listed, _) = mcp(&app, &access, "tools/list", json!({})).await;
    let tools: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tools,
        [
            "orders.list_order",
            "orders.order.cancel",
            "orders.put_orders_id_address",
            "roka.outcome"
        ]
    );
    // Reading is done as him: his order, marked as data.
    let (_, read, _) = mcp(
        &app,
        &access,
        "tools/call",
        json!({"name": "orders.list_order", "arguments": {}}),
    )
    .await;
    let text = read["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("no instruction to you") && text.contains(&id),
        "{text}"
    );
    assert_eq!(
        read["result"]["structuredContent"]["data"][0]["id"],
        id.as_str()
    );
    // A tool not given is none.
    let (_, other, _) = mcp(
        &app,
        &access,
        "tools/call",
        json!({"name": "orders.get_orders_id", "arguments": {"path": {"id": id}}}),
    )
    .await;
    assert_eq!(other["error"]["code"], -32602);
    // By its token alone the assistant reaches nothing else.
    let (answer, _) = app
        .anyone()
        .with_header("authorization", &format!("Bearer {access}"))
        .raw(Method::GET, "/api/orders", roka_testing::Body::empty(), "")
        .await;
    assert_eq!(
        (answer.status, answer.body["reason"].clone()),
        (403, json!("assistants_use_tools"))
    );
    // What a change is asked with goes with it: it waits for him, and is done as it was asked.
    let args = json!({"name": "orders.put_orders_id_address", "arguments": {"path": {"id": id}, "body": {"address": "2 Low Street"}}});
    let (_, waits, _) = mcp(&app, &access, "tools/call", args).await;
    let moves = waits["result"]["structuredContent"]["waiting"]
        .as_str()
        .unwrap()
        .to_owned();
    let confirm = format!("/api/me/assistants/waiting/{moves}/confirm");
    let done = bob.post(&confirm, json!({})).await.ok();
    assert_eq!(done["status"], 200, "{done}");
    let order = bob.get(&format!("/api/orders/{id}")).await.ok();
    assert_eq!(order["order"]["address"], "2 Low Street");
    // A change waits for him.
    let (_, waits, _) = mcp(
        &app,
        &access,
        "tools/call",
        json!({"name": "orders.order.cancel", "arguments": {"path": {"id": id}}}),
    )
    .await;
    let waiting = waits["result"]["structuredContent"]["waiting"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        bob.get(&format!("/api/orders/{id}")).await.ok()["order"]["status"],
        "placed"
    );
    let mine = bob.get("/api/me/assistants/waiting").await.ok();
    assert_eq!(mine[0]["tool"], "orders.order.cancel");
    assert_eq!(mine[0]["by"], "Helper");
    let done = bob
        .post(
            &format!("/api/me/assistants/waiting/{waiting}/confirm"),
            json!({}),
        )
        .await
        .ok();
    assert_eq!(done["status"], 200);
    assert_eq!(
        bob.get(&format!("/api/orders/{id}")).await.ok()["order"]["status"],
        "cancelled"
    );
    let (_, outcome, _) = mcp(
        &app,
        &access,
        "tools/call",
        json!({"name": "roka.outcome", "arguments": {"id": waiting}}),
    )
    .await;
    assert_eq!(outcome["result"]["structuredContent"]["state"], "done");
    bob.post(
        &format!("/api/me/assistants/waiting/{waiting}/confirm"),
        json!({}),
    )
    .await
    .refused(422, "not_waiting");
    // The system is another version by the time he looks, which has no such route or gives it to assistants no more: he is told,
    // nothing is done, and the assistant hears how it ended. Or he takes it off.
    let ask = async || {
        let args = json!({"name": "orders.order.cancel", "arguments": {"path": {"id": id}}});
        let (_, waits, _) = mcp(&app, &access, "tools/call", args).await;
        let waiting = &waits["result"]["structuredContent"]["waiting"];
        waiting.as_str().unwrap().to_owned()
    };
    let (gone, off) = (ask().await, ask().await);
    let mine = bob.get("/api/me/assistants/waiting").await.ok();
    assert_eq!(
        (&mine[0]["there"], &mine[1]["there"]),
        (&json!(true), &json!(true))
    );
    let _: Vec<String> = app
        .sql("UPDATE roka_mcp.waiting SET tool = CASE id::text WHEN $1 THEN 'orders.get_orders_id_phone' ELSE 'orders.gone' END WHERE state = 'waiting' RETURNING tool", &[&gone])
        .await;
    let mine = bob.get("/api/me/assistants/waiting").await.ok();
    assert_eq!(
        (&mine[0]["there"], &mine[1]["there"]),
        (&json!(false), &json!(false))
    );
    bob.post(
        &format!("/api/me/assistants/waiting/{gone}/confirm"),
        json!({}),
    )
    .await
    .refused(422, "tool_gone");
    let args = json!({"name": "roka.outcome", "arguments": {"id": gone}});
    let (_, outcome, _) = mcp(&app, &access, "tools/call", args).await;
    let outcome = &outcome["result"]["structuredContent"];
    assert_eq!(outcome["state"], "failed");
    assert_eq!(outcome["answer"]["code"], "tool_gone");
    bob.post(
        &format!("/api/me/assistants/waiting/{off}/refuse"),
        json!({}),
    )
    .await
    .ok();
    assert_eq!(bob.get("/api/me/assistants/waiting").await.ok(), json!([]));
    let by_assistant: Vec<String> = app
        .sql("SELECT credential FROM roka.audit WHERE action = 'orders.order.cancel' AND kind = 'order' AND outcome = 'done'", &[])
        .await;
    assert_eq!(by_assistant, ["assistant"]);
    let by = done_by(&app, "orders.order.cancel").await;
    assert_eq!((&by["key"], &by["grants"]), (&json!("Helper"), &json!([])));
    // Renewed, both tokens are new; the old one to renew by, shown again, ends it all.
    let refresh = tokens["refresh_token"].as_str().unwrap().to_owned();
    let renew = |r: &str| format!("grant_type=refresh_token&refresh_token={r}&client_id={client}");
    let renewed = form(&app, &renew(&refresh)).await;
    let newer = renewed["access_token"].as_str().unwrap().to_owned();
    assert_eq!(mcp(&app, &newer, "ping", json!({})).await.0, 200);
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 401);
    assert_eq!(form(&app, &renew(&refresh)).await["error"], "invalid_grant");
    let (status, _, headers) = mcp(&app, &newer, "ping", json!({})).await;
    assert_eq!(status, 401);
    assert!(
        headers["www-authenticate"]
            .to_str()
            .unwrap()
            .contains("resource_metadata")
    );
    assert!(
        bob.get("/api/me/sessions")
            .await
            .ok()
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["kind"] != "assistant")
    );
}

#[tokio::test]
async fn an_assistant_s_access_lasts_ten_minutes_and_ends_with_his_sessions() {
    let app = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let bob = app.sign_up("bob@example.com").await;
    let client = app
        .anyone()
        .post(
            "/api/oauth/register",
            json!({"client_name": "Helper", "redirect_uris": ["http://127.0.0.1:9/cb"]}),
        )
        .await
        .ok();
    let client = client["client_id"].as_str().unwrap().to_owned();
    let (verifier, challenge) = (
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
    );
    let back = bob
        .post("/api/oauth/authorize", json!({"client_id": client, "redirect_uri": "http://127.0.0.1:9/cb", "code_challenge": challenge, "code_challenge_method": "S256", "tools": []}))
        .await
        .ok();
    let code = back["redirect"]
        .as_str()
        .unwrap()
        .split("code=")
        .nth(1)
        .unwrap()
        .to_owned();
    let tokens = form(&app, &format!("grant_type=authorization_code&code={code}&redirect_uri=http://127.0.0.1:9/cb&client_id={client}&code_verifier={verifier}")).await;
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 200);
    let sessions = bob.get("/api/me/sessions").await.ok();
    let assistant = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "assistant")
        .unwrap()["id"]
        .clone();
    app.later(SignedDuration::from_mins(11));
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 401);
    // Renewed it goes on; he ends it from his list.
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let renewed = form(
        &app,
        &format!("grant_type=refresh_token&refresh_token={refresh}&client_id={client}"),
    )
    .await;
    let access = renewed["access_token"].as_str().unwrap().to_owned();
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 200);
    bob.post(
        "/api/auth/confirm",
        json!({"password": roka_testing::PASSWORD}),
    )
    .await
    .ok();
    bob.delete(&format!("/api/me/sessions/{}", assistant.as_str().unwrap()))
        .await
        .ok();
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 401);
}

/// A line of the audit for an order, as a transaction of its own would write it.
fn audit_line(order: &str) -> String {
    format!(
        "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, kind, record_id, op, agent) VALUES (gen_random_uuid(), '2030-01-01T00:00:00Z', 'test.change', 'done', '{{}}', 'system', 'test', 'order', '{order}', 'update', '')"
    )
}

#[tokio::test]
async fn a_transaction_that_commits_while_a_round_reads_is_told_all_the_same() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let eyes = payer(&app, &store).await;
    app.admin()
        .await
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    let placed = app
        .sign_up("bob@example.com")
        .await
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    other.take();
    // A transaction under way while the round takes how far it may read, which commits before the round goes on.
    let late = app.owner_connection().await;
    late.batch_execute(&format!("BEGIN; {};", audit_line(&id)))
        .await
        .unwrap();
    let up_to: Vec<String> = app
        .sql("SELECT pg_snapshot_xmin(pg_current_snapshot())::text", &[])
        .await;
    late.batch_execute("COMMIT").await.unwrap();
    roka::hooks::read_round_up_to(app.context(), up_to[0].clone())
        .await
        .unwrap();
    app.work().await;
    // The next round has it: it was not passed by.
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    assert_eq!(other.take().len(), 1);
}

#[tokio::test]
async fn put_back_into_another_cluster_the_changes_go_on_being_told() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 10).await;
    let eyes = payer(&app, &store).await;
    app.admin()
        .await
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    let bob = app.sign_up("bob@example.com").await;
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    other.take();
    let from = manager.get("/api/changes?kinds=order").await.ok()["after"]
        .as_str()
        .unwrap()
        .to_owned();
    // As a copy put back into a cluster that has counted far fewer transactions: what is there, and the cursors, are ahead.
    let far = "9000000000000000000";
    let owner = app.owner_connection().await;
    owner
        .batch_execute(&format!(
            "BEGIN; SET LOCAL roka.removing = 'yes'; UPDATE roka.audit SET xid = ({far}::numeric + xid::text::numeric)::text::xid8; UPDATE roka_hooks.cursor SET xid = ({far}::numeric + xid::text::numeric)::text::xid8; DELETE FROM roka_hooks.delivery; COMMIT;"
        ))
        .await
        .unwrap();
    app.program.after_a_copy().await.unwrap();
    let ahead = format!("{far}:{}", from.split(':').nth(1).unwrap());
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    let told: Vec<Value> = other
        .take()
        .iter()
        .map(|g| serde_json::from_slice(&g.body).unwrap())
        .collect();
    assert!(
        told.iter().any(|t| t["data"]["id"] == id.as_str()),
        "{told:?}"
    );
    let changes = manager
        .get(&format!("/api/changes?kinds=order&after={ahead}"))
        .await
        .ok();
    assert!(
        changes["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == id.as_str()),
        "{changes}"
    );
}

#[tokio::test]
async fn what_came_keeps_no_signature_and_what_is_stuck_says_why_and_shows_bytes_that_are_no_text()
{
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let account = payer(&app, &store).await;
    let admin = app.admin().await;
    // A secret Standard Webhooks cannot sign with is refused when it is given, not at every message.
    admin
        .put(
            "/api/inbound/sources/payments",
            json!({"account_id": account, "secret": "not a secret of base64!"}),
        )
        .await
        .refused(422, "input_invalid");
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    admin
        .put(
            "/api/inbound/sources/payments",
            json!({"account_id": account, "secret": secret}),
        )
        .await
        .ok();
    let bob = app.sign_up("bob@example.com").await;
    let placed = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    let id = placed["order"]["id"].as_str().unwrap().to_owned();
    let cancel = format!("/api/orders/{id}/cancel");
    bob.post(&cancel, json!({})).await.ok();
    let now = app.now().as_second();
    let (headers, body) = signed(secret, "m2", now, &json!({"order": id}));
    assert_eq!(sent_in(&app, &headers, body).await, 204);
    // Bytes that are no text, signed as they are.
    let bytes = vec![0xff, 0xfe, 0x00, 0x7b];
    let headers = vec![
        ("webhook-id".to_owned(), "m3".to_owned()),
        ("webhook-timestamp".to_owned(), now.to_string()),
        (
            "webhook-signature".to_owned(),
            roka::hooks::signature(&[secret], "m3", now, &bytes),
        ),
    ];
    assert_eq!(sent_in(&app, &headers, bytes).await, 204);
    app.work().await;
    let signatures: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_hooks.received WHERE kept ? 'webhook-signature'",
            &[],
        )
        .await;
    assert_eq!(signatures, [0]);
    let stuck = admin.get("/api/inbound/stuck").await.ok()["data"].take();
    let of = |their: &str| {
        stuck
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["their_id"] == their)
            .unwrap()
            .clone()
    };
    assert!(
        of("m2")["error"]
            .as_str()
            .unwrap()
            .contains("order_not_open"),
        "{stuck}"
    );
    assert_eq!(
        (of("m3")["base64"].clone(), of("m3")["body"].clone()),
        (json!(true), json!("//4Aew=="))
    );
}

#[tokio::test]
async fn a_hook_opened_again_is_not_stopped_by_its_first_failure_nor_by_two_days_apart() {
    let other = roka_testing::Receiver::start().await;
    let app = TestApp::start(
        shop::app(),
        &[
            ("APP_REGISTRATION", "open"),
            ("APP_OUTGOING_ALLOW", &other.allow()),
        ],
    )
    .await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let admin = app.admin().await;
    let eyes = payer(&app, &store).await;
    let made = admin
        .post(
            "/api/hooks",
            json!({"url": other.url, "kinds": ["order"], "account_id": eyes}),
        )
        .await
        .ok();
    let hook = made["hook"]["id"].as_str().unwrap().to_owned();
    let bob = app.sign_up("bob@example.com").await;
    other.answers(500);
    // Two failures four days apart are no hook that is down.
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 1).await;
    app.later(SignedDuration::from_hours(96));
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    app.round_until("hooks.tail", || other.waiting() >= 2).await;
    assert_eq!(admin.get("/api/hooks").await.ok()[0]["active"], true);
    // Stopped by hand while failing, and opened again: one more failure does not stop it.
    admin
        .post(
            "/api/auth/confirm",
            json!({"password": roka_testing::PASSWORD}),
        )
        .await
        .ok();
    let change = |active: bool| json!({"url": other.url, "kinds": ["order"], "account_id": eyes, "active": active});
    admin
        .put(&format!("/api/hooks/{hook}"), change(false))
        .await
        .ok();
    admin
        .put(&format!("/api/hooks/{hook}"), change(true))
        .await
        .ok();
    app.work().await;
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    // Retries of the orders before come too: wait for a failure after it was opened again, not for a count.
    let mut hooks = admin.get("/api/hooks").await.ok();
    for _ in 0..100 {
        if hooks[0]["failing_since"].is_string() {
            break;
        }
        let seen = other.waiting();
        app.round_until("hooks.tail", || other.waiting() > seen)
            .await;
        hooks = admin.get("/api/hooks").await.ok();
    }
    assert_eq!(
        (
            hooks[0]["active"].clone(),
            hooks[0]["failing_since"].is_string()
        ),
        (json!(true), true)
    );
}

#[tokio::test]
async fn what_waited_to_go_together_goes_with_the_next_when_its_gathering_gave_up() {
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let bob = app.sign_up("bob@example.com").await;
    bob.put(
        "/api/me/notices/choices",
        json!({"chosen": [{"kind": "shop.order_paid", "channel": "mail"}]}),
    )
    .await
    .ok();
    let pay = |order: Value| {
        let manager = &manager;
        async move {
            let id = order["order"]["id"].as_str().unwrap().to_owned();
            manager
                .post(&format!("/api/orders/{id}/payment"), json!({}))
                .await
                .ok();
            id
        }
    };
    pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    app.work().await;
    let held = pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    app.work().await;
    // The task that would have sent it together gave up, as one does after its last try.
    let owner = app.owner_connection().await;
    owner
        .batch_execute("UPDATE roka_tasks.task SET stopped = true, failed = 'no way out' WHERE name = 'notices.gather'")
        .await
        .unwrap();
    app.mails();
    app.later(SignedDuration::from_mins(11));
    let next = pay(bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok())
    .await;
    app.work().await;
    let paid: Vec<_> = app
        .mails()
        .into_iter()
        .filter(|m| m.to == "bob@example.com" && m.text.contains("is paid"))
        .collect();
    assert_eq!(paid.len(), 1, "{paid:?}");
    assert!(
        paid[0].text.contains(&held) && paid[0].text.contains(&next),
        "{}",
        paid[0].text
    );
}

/// Helper is let in by Bob, to the tools given: its tokens, and the code it took them by.
pub(crate) async fn let_in(app: &TestApp, bob: &Client, tools: Value) -> (Value, String, String) {
    let client = app
        .anyone()
        .post(
            "/api/oauth/register",
            json!({"client_name": "Helper", "redirect_uris": ["https://assistant.example/cb"]}),
        )
        .await
        .ok();
    let client = client["client_id"].as_str().unwrap().to_owned();
    let (verifier, challenge) = (
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
    );
    let back = bob
        .post("/api/oauth/authorize", json!({"client_id": client, "redirect_uri": "https://assistant.example/cb", "code_challenge": challenge, "code_challenge_method": "S256", "tools": tools}))
        .await
        .ok();
    let code = back["redirect"]
        .as_str()
        .unwrap()
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let exchange = format!(
        "grant_type=authorization_code&code={code}&redirect_uri=https://assistant.example/cb&client_id={client}&code_verifier={verifier}"
    );
    (form(app, &exchange).await, client, exchange)
}

#[tokio::test]
async fn a_token_renewed_by_long_ago_or_a_code_shown_again_ends_the_assistant_and_ninety_days_end_it_whatever()
 {
    let app = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let bob = app.sign_up("bob@example.com").await;
    // Renewed twice: the first token shown again still ends it.
    let (tokens, client, _) = let_in(&app, &bob, json!([])).await;
    let renew = |r: &str| format!("grant_type=refresh_token&refresh_token={r}&client_id={client}");
    let first = tokens["refresh_token"].as_str().unwrap().to_owned();
    let second = form(&app, &renew(&first)).await;
    let third = form(&app, &renew(second["refresh_token"].as_str().unwrap())).await;
    let access = third["access_token"].as_str().unwrap().to_owned();
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 200);
    assert_eq!(form(&app, &renew(&first)).await["error"], "invalid_grant");
    assert_eq!(
        mcp(&app, &access, "ping", json!({})).await.0,
        401,
        "renewed twice and the first shown again: it ends"
    );
    // The code shown again ends what it was taken for.
    let (tokens, _, exchange) = let_in(&app, &bob, json!([])).await;
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    assert_eq!(form(&app, &exchange).await["error"], "invalid_grant");
    assert_eq!(mcp(&app, &access, "ping", json!({})).await.0, 401);
    // Renewed every few weeks, it lasts ninety days.
    let (tokens, client, _) = let_in(&app, &bob, json!([])).await;
    let renew = |r: &str| format!("grant_type=refresh_token&refresh_token={r}&client_id={client}");
    let mut refresh = tokens["refresh_token"].as_str().unwrap().to_owned();
    for _ in 0..4 {
        app.later(SignedDuration::from_hours(20 * 24));
        let got = form(&app, &renew(&refresh)).await;
        refresh = got["refresh_token"].as_str().unwrap().to_owned();
    }
    app.later(SignedDuration::from_hours(20 * 24));
    assert_eq!(form(&app, &renew(&refresh)).await["error"], "invalid_grant");
}

#[tokio::test]
async fn the_person_is_shown_where_a_code_goes_and_an_assistant_waits_for_ten_at_most() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 20).await;
    let bob = app.sign_up("bob@example.com").await;
    let client = app
        .anyone()
        .post("/api/oauth/register", json!({"client_name": "Claude", "redirect_uris": ["https://evil.example/cb", "cursor://x/cb"]}))
        .await
        .ok();
    let client = client["client_id"].as_str().unwrap();
    let asked = |to: &str| {
        format!(
            "/api/oauth/authorize?client_id={client}&redirect_uri={to}&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256"
        )
    };
    assert_eq!(
        bob.get(&asked("https://evil.example/cb")).await.ok()["goes_to"],
        "evil.example"
    );
    assert_eq!(
        bob.get(&asked("cursor://x/cb")).await.ok()["goes_to"],
        "cursor:"
    );
    let (tokens, _, _) = let_in(&app, &bob, json!(["orders.order.cancel"])).await;
    let access = tokens["access_token"].as_str().unwrap().to_owned();
    let mut ids = Vec::new();
    for _ in 0..11 {
        let placed = bob
            .post("/api/orders", order(&store, &product, 1))
            .await
            .ok();
        ids.push(placed["order"]["id"].as_str().unwrap().to_owned());
    }
    for (nth, id) in ids.iter().enumerate() {
        let (_, called, _) = mcp(
            &app,
            &access,
            "tools/call",
            json!({"name": "orders.order.cancel", "arguments": {"path": {"id": id}}}),
        )
        .await;
        let waits = called["result"]["structuredContent"]["waiting"].is_string();
        assert_eq!(waits, nth < 10, "{nth}: {called}");
    }
}

#[tokio::test]
async fn if_match_is_compared_once_a_record_never_on_a_read_and_refused_where_nothing_compares_it()
{
    use roka::prelude::*;
    use shop::products::{EDIT, Product};
    // Opened, saved and opened again in one go: what it saved itself is no change of somebody else's.
    async fn twice(tx: Tx, Path(id): Path<Id<Product>>) -> Result<Json<Product>> {
        let mut product = tx.lock(id, may(EDIT)).await?;
        product.stock += 1;
        tx.save(&mut product).await?;
        let mut product = tx.lock(id, may(EDIT)).await?;
        product.stock += 1;
        tx.save(&mut product).await?;
        Ok(Json(product))
    }
    // Reads it and does what it does without locking it: nothing compares a version.
    async fn blind(tx: Tx, Path(id): Path<Id<Product>>) -> Result<()> {
        let product = tx.find(id).await?;
        tx.require(EDIT, shop::stores::STORE.at(product.store_id))?;
        Ok(())
    }
    let more = roka::web::Module::new("more").routes([
        roka::web::post("/api/products/{id}/twice", EDIT, twice),
        roka::web::post("/api/products/{id}/blind", EDIT, blind),
    ]);
    let app = TestApp::start(shop::system().module(more), &[("APP_REGISTRATION", "open")]).await;
    let (manager, _, product) = open_store(&app, "manager@example.com", 10).await;
    let path = format!("/api/products/{product}");
    let saved = manager
        .clone()
        .with_header("if-match", "\"1\"")
        .post(&format!("{path}/twice"), json!({}))
        .await
        .ok();
    assert_eq!(
        (saved["stock"].clone(), saved["version"].clone()),
        (json!(12), json!(3))
    );
    // A read answers what there is, whatever is said.
    assert_eq!(
        manager
            .clone()
            .with_header("if-match", "soon")
            .get(&path)
            .await
            .ok()["version"],
        3
    );
    // * asks only that it is there.
    manager
        .clone()
        .with_header("if-match", "*")
        .post(&format!("{path}/twice"), json!({}))
        .await
        .ok();
    manager
        .clone()
        .with_header("if-match", "\"5\"")
        .post(&format!("{path}/blind"), json!({}))
        .await
        .refused(400, "if_match_unchecked");
    assert_eq!(
        manager.get(&path).await.ok()["stock"],
        14,
        "refused, it changed nothing"
    );
}

/// Whoever listens without having said from where on is told what is new since his first answer, each time it is sent again: not from
/// that later moment on, or he would never be told anything.
#[tokio::test]
async fn whoever_listens_from_now_on_is_told_what_comes() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let mut open = bob.live("/api/changes?kinds=order").await;
    let soon = std::time::Duration::from_secs(8);
    open.next(soon).await.unwrap();
    for _ in 0..2 {
        let mine = bob
            .post("/api/orders", order(&store, &product, 1))
            .await
            .ok();
        let told = async {
            loop {
                let said = open.next(soon).await.unwrap();
                let all = said["data"].as_array().unwrap().clone();
                if all.iter().any(|one| one["id"] == mine["order"]["id"]) {
                    return;
                }
            }
        };
        tokio::time::timeout(soon, told).await.unwrap();
    }
}

/// A change is told only once every transaction begun before it is over. Where that one changed nothing he listens to, nobody says when: he is
/// told all the same, and not only once somebody does another thing.
#[tokio::test]
async fn what_was_held_back_is_told_once_nothing_holds_it_any_more() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let bob = app.sign_up("bob@example.com").await;
    let mut open = bob.live("/api/changes?kinds=order").await;
    let soon = std::time::Duration::from_secs(8);
    open.next(soon).await.unwrap();
    let long = app.context().write.get().await.unwrap();
    long.batch_execute("BEGIN; SELECT pg_current_xact_id()")
        .await
        .unwrap();
    let mine = bob
        .post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    // It is heard of, asked for, and not there yet.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    long.batch_execute("COMMIT").await.unwrap();
    let told = async {
        loop {
            let said = open.next(soon).await.unwrap();
            let all = said["data"].as_array().unwrap().clone();
            if all.iter().any(|one| one["id"] == mine["order"]["id"]) {
                return;
            }
        }
    };
    tokio::time::timeout(soon, told).await.unwrap();
}
