//! The shop with somebody who opened a store in it, for whatever is tried there.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::{Client, TestApp, Value, json};

pub(crate) async fn shop() -> TestApp {
    TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await
}

/// Somebody who opens a store, and the store, with a product of `stock` at 12.50 EUR.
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
