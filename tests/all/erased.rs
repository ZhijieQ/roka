#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use futures_util::future::BoxFuture;
use roka::{
    core::{Action, Caller, Id, InHistory, Result, proof::Wrong},
    prelude::Tx,
};
use roka_testing::{Client, SignedDuration, Value, json};
use shop::{
    orders::{Line, Order},
    products::Product,
};

use crate::{
    proof::{past, proves, wrong},
    warm::{DAY, Shop},
};

const MINUTE: SignedDuration = SignedDuration::from_mins(1);
const SAYS: &str = "SELECT count(*) FROM roka.audit a WHERE a::text LIKE '%' || $1 || '%'";

type Work = fn(Tx, Id<Product>) -> BoxFuture<'static, Result<()>>;

async fn does(shop: &Shop, id: &str, work: Work) -> Result<()> {
    let id: Id<Product> = id.parse().unwrap();
    let (caller, action) = (Caller::system("erases"), Action::new("products.erase"));
    let cx = shop.app.context();
    cx.transaction(&caller, &action, move |tx| work(tx, id))
        .await
}

fn empties(tx: Tx, id: Id<Product>) -> BoxFuture<'static, Result<()>> {
    Box::pin(async move {
        let mut one: Product = tx.unchecked("a test").lock(id).await?;
        tx.erase_history(&[id], &[Product::name.into()]).await?;
        one.name = "-".to_owned();
        tx.save(&mut one).await
    })
}

fn deletes(tx: Tx, id: Id<Product>) -> BoxFuture<'static, Result<()>> {
    Box::pin(async move {
        let one: Product = tx.unchecked("a test").lock(id).await?;
        tx.delete(&one).await?;
        tx.erase_history(&[id], &[Product::name.into()]).await
    })
}

async fn staff(shop: &Shop) -> Client {
    let who = shop.app.anyone();
    who.signed_in("manager@example.com", roka_testing::PASSWORD)
        .await
}

fn called(name: &str) -> Value {
    json!({"name": name, "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true})
}

async fn made(shop: &Shop, names: &[&str]) -> String {
    let who = staff(shop).await;
    let (first, rest) = names.split_first().unwrap();
    let at = format!("/api/stores/{}/products", shop.store);
    let one = who.post(&at, called(first)).await.ok();
    let id = one["id"].as_str().unwrap().to_owned();
    for name in rest {
        let at = format!("/api/products/{id}");
        let version = who.get(&at).await.ok()["version"].to_string();
        let to = who
            .copied()
            .with_header("If-Match", &format!("\"{version}\""));
        to.put(&at, called(name)).await.ok();
    }
    id
}

async fn says(shop: &Shop, what: &str) -> i64 {
    shop.app.sql::<i64>(SAYS, &[&what]).await[0]
}

#[tokio::test]
async fn a_name_that_was_erased_is_in_no_history_and_in_no_bin() {
    let shop = Shop::open().await;
    let kept = made(&shop, &["Ann", "Berta"]).await;
    let id = made(&shop, &["Carla", "Dora", "Emma"]).await;
    let gone = made(&shop, &["Fanny", "Greta"]).await;
    assert!(says(&shop, "Dora").await > 0 && says(&shop, "Fanny").await > 0);
    let lines = "SELECT count(*) FROM roka.audit WHERE kind = 'product'";
    let before = shop.n(lines).await;

    does(&shop, &id, empties).await.unwrap();
    does(&shop, &gone, deletes).await.unwrap();
    for name in ["Carla", "Dora", "Emma", "Fanny", "Greta"] {
        assert_eq!(says(&shop, name).await, 0, "{name}");
    }
    assert!(says(&shop, "Berta").await > 0, "{kept}");
    assert_eq!(shop.n(lines).await, before + 2);
    let said = "SELECT count(*) FROM roka.audit WHERE action = 'products.erase' AND detail -> 'roka.erased' = '[\"name\"]' AND NOT changes ? 'name'";
    assert_eq!(shop.n(said).await, 2);
    let noted = "SELECT count(*) FROM roka.removal WHERE what = 'record' AND kind = 'product' AND fields = '{name}' AND action = 'products.erase'";
    assert_eq!(shop.n(noted).await, 2);
    assert_eq!(shop.n("SELECT count(*) FROM roka.bin").await, 0);

    let who = staff(&shop).await;
    who.delete(&format!("/api/products/{kept}")).await.ok();
    assert_eq!(shop.n("SELECT count(*) FROM roka.bin").await, 1);
    let later: Work =
        |tx, id| Box::pin(async move { tx.erase_history(&[id], &[Product::name.into()]).await });
    does(&shop, &kept, later).await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka.bin").await, 0);
    assert_eq!(says(&shop, "Berta").await, 0);

    let judged: Work = |tx, id| {
        Box::pin(async move { tx.erase_history(&[id], &[Product::published.into()]).await })
    };
    let no = does(&shop, &id, judged).await.err().unwrap();
    assert!(
        format!("{no:?}").contains("is judged by published"),
        "{no:?}"
    );
}

#[tokio::test]
async fn what_is_proved_agrees_without_what_was_erased_and_only_where_it_was_erased_so() {
    let shop = Shop::open().await;
    let app = &shop.app;
    proves(&shop, &["product", "order"]).await;
    let id = made(&shop, &["Carla", "Dora", "Emma"]).await;
    let by_hand = made(&shop, &["Fanny", "Greta"]).await;
    let altered = made(&shop, &["Hanna", "Ida"]).await;
    app.later(MINUTE * 2);
    app.program.run_round("audit.chain").await.unwrap();
    assert_eq!(wrong(&shop).await, []);

    does(&shop, &id, empties).await.unwrap();
    app.later(MINUTE * 2);
    assert_eq!(wrong(&shop).await, []);
    let price: Work =
        |tx, id| Box::pin(async move { tx.erase_history(&[id], &[Product::stock.into()]).await });
    does(&shop, &id, price).await.unwrap();
    app.later(MINUTE * 2);
    assert_eq!(wrong(&shop).await, []);
    let bare = "SELECT count(*) FROM roka.audit WHERE mark IS NOT NULL AND salt_rest IS NULL";
    assert_eq!(
        shop.n(bare).await,
        shop.n("SELECT count(*) FROM roka.audit_erased").await
    );

    let runs = app.context().write.get().await.unwrap();
    let sql = format!(
        "SELECT roka.erase_in_audit('product', '{by_hand}', '{{name}}', now(), 'products.erase', '[]')"
    );
    runs.batch_execute(&sql).await.unwrap();
    for forbidden in [
        "DELETE FROM roka.audit_erased",
        "UPDATE roka.audit_erased SET fields = '{}'",
        "INSERT INTO roka.audit_erased SELECT * FROM roka.audit_erased",
    ] {
        let no = runs.batch_execute(forbidden).await.unwrap_err();
        assert_eq!(no.code().unwrap().code(), "42501", "{forbidden}: {no}");
    }
    drop(runs);
    assert_eq!(says(&shop, "Fanny").await, 0);
    let change = Some("products.put_products_id".to_owned());
    let found = wrong(&shop).await;
    assert_eq!(found, [(Wrong::Altered, change.clone())]);

    let sql = format!(
        "UPDATE roka.audit SET changes = jsonb_set(changes, '{{version}}', '[7, 8]') WHERE record_id = '{altered}' AND op = 'update'"
    );
    past(&shop, &sql).await;
    does(&shop, &altered, empties).await.unwrap();
    let found = wrong(&shop).await;
    assert_eq!(
        found,
        [(Wrong::Altered, change.clone()), (Wrong::Altered, change)]
    );
}

#[tokio::test]
async fn what_is_pressed_has_nothing_of_it_either() {
    let shop = Shop::open().await;
    let app = &shop.app;
    proves(&shop, &["product", "order"]).await;
    let who = app.sign_up("bob@example.com").await;
    let sent = async |to: &[&str]| {
        let id = shop.ordered(&who, false).await;
        for to in to {
            let at = format!("/api/orders/{id}/address");
            who.put(&at, json!({"address": to})).await.ok();
        }
        id
    };
    let id = sent(&["2 Low Street", "3 Side Street"]).await;
    let other = sent(&["4 Back Street"]).await;
    let at = format!("/api/orders/{id}/cancel");
    who.post(&at, json!({})).await.ok();
    let erases = async |id: &str| {
        let id: Id<Order> = id.parse().unwrap();
        let (caller, action) = (Caller::system("erases"), Action::new("orders.erase"));
        let work =
            move |tx: Tx| async move { tx.erase_history(&[id], &[Order::address.into()]).await };
        app.context().transaction(&caller, &action, work).await
    };
    app.later(MINUTE * 2);
    app.program.run_round("audit.chain").await.unwrap();
    app.later(DAY * 200);
    shop.sets("audit.warm_after_days", json!(30)).await;
    shop.sets("audit.cold_after_days", json!(60)).await;
    shop.on().await;
    shop.sets("cold.on", json!(true)).await;
    app.program.run_round("roka.warm").await.unwrap();
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(says(&shop, "Low Street").await, 0);
    let admin = app.admin().await;
    let history = async |id: &str| {
        let at = format!("/api/history?kind=order&record_id={id}");
        app.admin().await.get(&at).await.ok().to_string()
    };
    assert!(history(&id).await.contains("Low Street"));

    erases(&id).await.unwrap();
    app.later(MINUTE * 2);
    let seen = history(&id).await;
    assert!(
        !seen.contains("Street") && seen.contains("placed\",\"cancelled"),
        "{seen}"
    );
    assert_eq!(wrong(&shop).await, []);
    let leaving = admin.get("/api/old").await.ok()["leaving"].clone();
    assert_eq!(leaving["people"], json!(0), "{leaving}");
    assert!(leaving["blocks"].as_i64().unwrap() > 0, "{leaving}");

    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka_cold.forget").await, 0);
    assert_eq!(wrong(&shop).await, []);
    assert_eq!(history(&id).await, seen);
    assert!(history(&other).await.contains("Back Street"));
    let closed = "SELECT count(*) FROM roka.removal WHERE what = 'account'";
    assert_eq!(shop.n(closed).await, 0);
    shop.sets("cold.on", json!(false)).await;
    app.admin()
        .await
        .post("/api/old/unpack-all", json!({}))
        .await
        .ok();
    app.program.run_round("roka.cold").await.unwrap();
    assert_eq!(shop.n("SELECT count(*) FROM roka_cold.block").await, 0);
    for to in ["2 Low Street", "3 Side Street"] {
        assert_eq!(says(&shop, to).await, 0, "{to}");
    }
    assert!(says(&shop, "Back Street").await > 0);
    assert_eq!(wrong(&shop).await, []);
}

#[tokio::test]
async fn whoever_leaves_afterwards_goes_from_what_was_signed_since() {
    let shop = Shop::open().await;
    let app = &shop.app;
    proves(&shop, &["order", "sign_in"]).await;
    let who = app.sign_up("bob@example.com").await;
    let id = shop.ordered(&who, false).await;
    let to = json!({"address": "2 Low Street"});
    who.put(&format!("/api/orders/{id}/address"), to).await.ok();
    let id: Id<Order> = id.parse().unwrap();
    let (caller, action) = (Caller::system("erases"), Action::new("orders.erase"));
    let phones = move |tx: Tx| async move {
        let its = [Order::status.into(), InHistory::parts::<Line>()];
        tx.erase_history(&[id], &its).await
    };
    app.context()
        .transaction(&caller, &action, phones)
        .await
        .unwrap();
    app.later(MINUTE * 2);
    assert_eq!(wrong(&shop).await, []);
    assert!(says(&shop, "Low Street").await > 0);
    who.post("/api/me/close", json!({})).await.ok();
    assert_eq!(wrong(&shop).await, []);
    app.work().await;
    app.later(MINUTE * 2);
    assert_eq!(wrong(&shop).await, []);
    assert_eq!(says(&shop, "Low Street").await, 0);
    let left =
        "SELECT count(*) FROM roka.audit_erased WHERE own_of IS NOT NULL OR salt_own IS NOT NULL";
    assert_eq!(shop.n(left).await, 0);
}
