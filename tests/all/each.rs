//! A setting of money with a value for each currency (`Setting<Each>`, `setting_in`): weighed in the currency of the money, set
//! at run time, and refused where the currency has no value.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

static LEAST: Setting<Each> = Setting::new("orders.least", "Least an order may be worth", || {
    Each(vec![Money::new(1000, "EUR")])
});

#[derive(Deserialize, Schema)]
struct Weighed {
    total: Money,
}

#[derive(Serialize, Schema)]
struct Least {
    least: Money,
    enough: bool,
}

async fn weigh(db: Tx, Json(input): Json<Weighed>) -> Result<Json<Least>> {
    let least = db.setting_in(&LEAST, None, &input.total).await?;
    let enough = input.total.amount >= least.amount;
    Ok(Json(Least { least, enough }))
}

fn app() -> App {
    App::new("each", "0.1.0").module(
        Module::new("orders")
            .setting(&LEAST)
            .routes([post("/api/weigh", SIGNED_IN, weigh)
                .refuses(&["currency_not_configured"])
                .repeatable("it only reads")]),
    )
}

/// The system says what a setting is where nobody set it (`App::usual`): that counts, and shows, until who runs it sets another.
#[tokio::test]
async fn what_the_system_says_a_setting_is_counts_until_somebody_sets_it() {
    let ours = app().usual(&LEAST, Each(vec![Money::new(700, "EUR")]));
    let app = TestApp::start(ours, &[]).await;
    let ann = app.person("ann").await;
    let weigh = |amount: i64| {
        let ann = &ann;
        async move {
            ann.post(
                "/api/weigh",
                json!({"total": {"amount": amount, "currency": "EUR"}}),
            )
            .await
            .ok()
        }
    };
    assert_eq!(weigh(800).await["least"]["amount"], 700);
    let admin = app.admin().await;
    let seen = admin.get("/api/settings").await.ok();
    let least = seen
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "orders.least")
        .unwrap()
        .clone();
    assert_eq!(least["usual"], json!([{"amount": 700, "currency": "EUR"}]));
    admin
        .put(
            "/api/settings/orders.least",
            json!({"value": [{"amount": 900, "currency": "EUR"}]}),
        )
        .await
        .ok();
    assert_eq!(weigh(800).await["enough"], false);
}

static FEW: Setting<i32> = Setting::new("orders.few", "Few", || 3).least(1);

#[tokio::test]
#[should_panic(
    expected = "the system says orders.few is 0 where nobody set it, which it may not be"
)]
async fn what_the_system_says_a_setting_is_has_to_fit_it() {
    let ours = App::new("each", "0.1.0")
        .module(Module::new("orders").setting(&FEW))
        .usual(&FEW, 0);
    TestApp::start(ours, &[]).await;
}

#[tokio::test]
#[should_panic(
    expected = "the system says what orders.few is where nobody set it, and no module has such a setting"
)]
async fn what_the_system_says_of_a_setting_nobody_has_does_not_start() {
    TestApp::start(app().usual(&FEW, 2), &[]).await;
}

#[tokio::test]
async fn money_is_weighed_with_the_value_of_its_own_currency() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.person("ann").await;
    let eur = ann
        .post(
            "/api/weigh",
            json!({"total": {"amount": 999, "currency": "EUR"}}),
        )
        .await
        .ok();
    assert_eq!(
        (eur["least"]["amount"].clone(), eur["enough"].clone()),
        (json!(1000), json!(false))
    );
    ann.post(
        "/api/weigh",
        json!({"total": {"amount": 999, "currency": "CNY"}}),
    )
    .await
    .refused(422, "currency_not_configured");
    // Set while it runs, a value for each currency.
    app.admin()
        .await
        .put("/api/settings/orders.least", json!({"value": [{"amount": 500, "currency": "EUR"}, {"amount": 8000, "currency": "CNY"}]}))
        .await
        .ok();
    let eur = ann
        .post(
            "/api/weigh",
            json!({"total": {"amount": 999, "currency": "EUR"}}),
        )
        .await
        .ok();
    assert_eq!(eur["enough"], true);
    let cny = ann
        .post(
            "/api/weigh",
            json!({"total": {"amount": 999, "currency": "CNY"}}),
        )
        .await
        .ok();
    assert_eq!(
        (cny["least"]["amount"].clone(), cny["enough"].clone()),
        (json!(8000), json!(false))
    );
}
