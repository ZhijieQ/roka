#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::{Client, TestApp, Value, json};

pub(crate) async fn shop() -> TestApp {
    TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await
}

pub(crate) async fn begun_store(stock: i32) -> (TestApp, Client, String, String) {
    let open = &[("APP_REGISTRATION", "open")];
    let name = format!("a store with {stock}");
    let (app, is) = TestApp::begun(&name, shop::app, open, async |app| {
        let (manager, store, product) = open_store(&app, "manager@example.com", stock).await;
        let is = json!([manager.session(), store, product]);
        (app, is)
    })
    .await;
    let is = |nth: usize| is[nth].as_str().unwrap().to_owned();
    let manager = app.anyone().in_session(&is(0));
    (app, manager, is(1), is(2))
}

pub(crate) async fn open_store(
    app: &TestApp,
    manager: &str,
    stock: i32,
) -> (Client, String, String) {
    let manager = app.sign_up(manager).await;
    let store = manager
        .post("/api/stores", json!({"name": "Corner"}))
        .await
        .ok();
    let store = store["id"].as_str().unwrap().to_owned();
    let product = json!({"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}, "stock": stock, "published": true});
    let product = manager
        .post(&format!("/api/stores/{store}/products"), product)
        .await
        .ok();
    (manager, store, product["id"].as_str().unwrap().to_owned())
}

pub(crate) fn order(store: &str, product: &str, quantity: i32) -> Value {
    json!({"store_id": store, "lines": [{"product_id": product, "quantity": quantity}], "address": "1 High Street", "phone": "+44 20 7946 0000"})
}
