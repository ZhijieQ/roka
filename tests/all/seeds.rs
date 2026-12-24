//! A new database filled to be looked at, by people who do what they would have done.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Mutex;

use jiff::civil::time;
use roka::{Environment, Seeding, prelude::*};
use roka_testing::TestApp;

use crate::shop::shop;

#[tokio::test]
async fn it_is_done_once_by_the_interface_and_each_signs_in_afterwards() {
    let app = shop().await;
    let now = app.now();
    let password = app.program.seed("demo").await.unwrap().unwrap();
    assert!(app.program.seed("demo").await.unwrap().is_none());

    // What was done has its past, and says who did it.
    let bob = app.anyone().signed_in("bob@example.com", &password).await;
    let orders = bob.get("/api/orders?count=1").await.ok();
    assert_eq!(orders["total"], 24, "{orders}");
    let states = "SELECT count(*) FROM shop.orders WHERE status = 'cancelled'";
    assert_eq!(app.sql::<i64>(states, &[]).await, [4]);
    // Each time he asked for something is one trace, whatever it did beside; the login is that above, by the clock as the seed left it.
    let his = bob.account().await;
    let sql = "SELECT action || ' ' || count(DISTINCT trace) FROM roka.audit WHERE account_id = $1 AND way = 'person' AND at < $2 GROUP BY action ORDER BY action";
    let his: uuid::Uuid = his.parse().unwrap();
    assert_eq!(
        app.sql::<String>(sql, &[&his, &now]).await,
        [
            "accounts.login 1",
            "orders.post_orders 24",
            "orders.post_orders_id_cancel 4"
        ]
    );
    // Nobody is signed in by it any more but he.
    let left = app.sql::<i64>("SELECT count(*) FROM roka_accounts.session", &[]);
    assert_eq!(left.await, [1]);
}

#[tokio::test]
async fn never_in_production_nor_beside_what_people_have_written() {
    let mut app = shop().await;
    app.admin().await; // who installs it may be there
    let no = app.program.seed("other").await.unwrap_err();
    assert_eq!(no.to_string(), "there is no seed other; there is: demo");
    app.sign_up("eve@example.com").await;
    let no = app.program.seed("demo").await.unwrap_err();
    assert!(no.to_string().contains("no seed made"), "{no}");

    app.program.settings.environment = Environment::Production;
    let no = app.program.seed("demo").await.unwrap_err();
    assert!(no.to_string().contains("never in production"), "{no}");
}

#[tokio::test]
async fn one_that_is_refused_says_where_and_begins_on_a_new_database() {
    async fn no(_: Reader) -> Result<Json<()>> {
        Err(refuse("not_today"))
    }
    let half = |seed: Seeding| async move {
        seed.later(SignedDuration::from_hours(1));
        let ann = seed.person("ann").await?;
        ann.get("/api/no").await?;
        Ok(())
    };
    let route = get("/api/no", PUBLIC, no).refuses(&["not_today"]);
    let app = App::new("half", "0.1.0")
        .module(Module::new("half").routes([route]))
        .seed("half", half);
    let app = TestApp::start(app, &[]).await;
    let no = app.program.seed("half").await.unwrap_err().to_string();
    assert!(no.starts_with("GET /api/no as ann: 422"), "{no}");
    assert!(no.contains("not_today"), "{no}");
    let no = app.program.seed("half").await.unwrap_err().to_string();
    assert!(no.contains("begins on a new database"), "{no}");
}

/// What is done every night is done in the nights a seed goes through, whether the system was put together only now (the command) or
/// stood there for a while (a test).
#[tokio::test]
async fn the_nights_it_goes_through_have_their_rounds() {
    #[derive(Default)]
    struct Nights(Mutex<Vec<String>>);
    async fn night(due: Due) -> Result<()> {
        let nights = due.shared::<Nights>()?;
        nights.0.lock().unwrap().push(due.day().to_string());
        Ok(())
    }
    let five = |seed: Seeding| async move {
        let day = SignedDuration::from_hours(24);
        seed.at(seed.now() - day * 10);
        for _ in 0..5 {
            seed.later(day);
            seed.work().await?;
        }
        Ok(())
    };
    let three = When::Daily(time(3, 0, 0, 0));
    let app = App::new("nights", "0.1.0")
        .module(Module::new("nights").round(Round::at(three, "nights.night", night)))
        .share(Nights::default())
        .seed("five", five);
    let app = TestApp::start(app, &[]).await;
    app.program.seed("five").await.unwrap().unwrap();
    let nights: std::sync::Arc<Nights> = app.context().shared().unwrap();
    let done = nights.0.lock().unwrap().join(" ");
    let past = "2026-12-26 2026-12-27 2026-12-28 2026-12-29 2026-12-30";
    assert_eq!(done, past);
}
