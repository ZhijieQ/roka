//! What of the audit was chosen to be proved: whatever is altered past the program is seen, and named.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use futures_util::future::BoxFuture;
use roka::core::{
    Context, Result,
    proof::{self, ProofOutside, ProofPlace, Restored, Wrong},
};
use roka_testing::{SignedDuration, Value, json};

use crate::warm::{DAY, Shop};

const MINUTE: SignedDuration = SignedDuration::from_mins(1);

#[derive(Clone, Default)]
struct Place(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

impl ProofPlace for Place {
    fn is_set(&self, _: &Context) -> bool {
        true
    }
    fn has_any<'a>(&'a self, _: &'a Context) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async { Ok(!self.0.lock().unwrap().is_empty()) })
    }
    fn read<'a>(&'a self, _: &'a Context, name: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>>> {
        Box::pin(async { Ok(self.0.lock().unwrap().get(name).cloned()) })
    }
    fn write<'a>(
        &'a self,
        _: &'a Context,
        name: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.0.lock().unwrap().insert(name.to_owned(), bytes);
            Ok(())
        })
    }
}

async fn proves(shop: &Shop, what: &[&str]) {
    let chosen = json!({"what": what});
    let admin = shop.app.admin().await;
    admin.put("/api/audit/proof", chosen).await.ok();
    shop.app.later(MINUTE * 2);
}

async fn wrong(shop: &Shop) -> Vec<(Wrong, Option<String>)> {
    let agrees = proof::check_all(shop.app.context(), None).await.unwrap();
    let stands = shop.app.admin().await.get("/api/audit/proof").await.ok();
    let all = stands["faults"].as_array().unwrap();
    assert_eq!(agrees.wrong, i64::try_from(all.len()).unwrap(), "{all:?}");
    let all = all.iter().map(|one| {
        let fault = serde_json::from_value(one["fault"].clone()).unwrap();
        (fault, one["action"].as_str().map(str::to_owned))
    });
    all.collect()
}

async fn past(shop: &Shop, sql: &str) {
    let sql = format!(
        "BEGIN; SELECT set_config('roka.removing', 'yes', true), set_config('roka.old', 'moves', true); {sql}; COMMIT"
    );
    let db = shop.app.owner_connection().await;
    db.batch_execute(&sql).await.unwrap();
}

#[tokio::test]
async fn what_is_altered_gone_or_put_in_is_seen_and_named() {
    let shop = Shop::open().await;
    let app = &shop.app;
    let who = app.sign_up("bob@example.com").await;
    let before = shop.ordered(&who, true).await;
    assert_eq!(shop.n("SELECT count(*) FROM roka.audit_waits").await, 0);
    proves(&shop, &["order", "sign_in"]).await;
    let mut all = Vec::new();
    for _ in 0..4 {
        all.push(shop.ordered(&who, true).await);
        app.program.run_round("audit.chain").await.unwrap();
    }
    app.later(MINUTE);
    assert_eq!(wrong(&shop).await, []);
    let sections = shop.n("SELECT count(*) FROM roka.audit_section").await;
    assert!(sections >= 4, "{sections}");

    past(
        &shop,
        &format!("UPDATE roka.audit SET detail = '{{}}' WHERE record_id = '{before}'"),
    )
    .await;
    assert_eq!(wrong(&shop).await, []);

    let line = "action = 'orders.order.cancel' AND record_id";
    past(
        &shop,
        &format!(
            "UPDATE roka.audit SET outcome = 'refused', codes = '{{x}}' WHERE {line} = '{}'",
            all[0]
        ),
    )
    .await;
    past(
        &shop,
        &format!("DELETE FROM roka.audit WHERE {line} = '{}'", all[1]),
    )
    .await;
    past(&shop, &format!("INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, agent, kind, record_id) SELECT (left(id::text, 35) || translate(right(id::text, 1), '0123456789abcdef', '123456789abcdef0'))::uuid, at, 'orders.made_up', 'done', '{{}}', 'person', '', '', kind, record_id FROM roka.audit WHERE {line} = '{}'", all[2])).await;
    app.later(MINUTE);
    shop.ordered(&who, true).await;
    let mut found = wrong(&shop).await;
    found.sort_by_key(|(fault, _)| *fault);
    let cancel = Some("orders.order.cancel".to_owned());
    assert_eq!(
        found,
        [
            (Wrong::Gone, cancel.clone()),
            (Wrong::Altered, cancel),
            (Wrong::Added, Some("orders.made_up".to_owned())),
        ]
    );
    let stands = app.admin().await.get("/api/audit/proof").await.ok();
    assert!(
        stands["faults"]
            .as_array()
            .unwrap()
            .iter()
            .all(|one| { one["at"].is_string() && one["record_id"].is_string() })
    );
    let id = stands["faults"][0]["id"].as_str().unwrap();
    let seen = format!("/api/audit/proof/{id}/seen");
    let why = json!({"why": "asked"});
    app.admin().await.post(&seen, why).await.ok();

    let middle = "(SELECT max(n) - 2 FROM roka.audit_section)";
    past(
        &shop,
        &format!("DELETE FROM roka.audit_section WHERE n = {middle}"),
    )
    .await;
    let found = wrong(&shop).await;
    assert!(
        found.iter().any(|(f, _)| *f == Wrong::SectionGone),
        "{found:?}"
    );
}

#[tokio::test]
async fn it_agrees_once_somebody_is_gone_and_after_it_was_off_and_wherever_it_lies() {
    let shop = Shop::open().await;
    let app = &shop.app;
    proves(&shop, &["order", "sign_in", "rights", "settings", "other"]).await;
    let who = app.sign_up("bob@example.com").await;
    let order = shop.ordered(&who, false).await;
    let path = format!("/api/orders/{order}");
    let to = json!({"address": "2 Low Street"});
    who.put(&format!("{path}/address"), to).await.ok();
    who.post(&format!("{path}/cancel"), json!({})).await.ok();
    who.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    let whence = "SELECT count(*) FROM roka.audit WHERE mark IS NOT NULL AND salt_whence IS NULL";
    assert!(shop.n(whence).await > 0);
    let own = "SELECT count(*) FROM roka.audit WHERE length(prints) = 64 AND salt_changes IS NULL";
    assert!(shop.n(own).await > 0);
    app.later(MINUTE);
    assert_eq!(wrong(&shop).await, []);

    proves(&shop, &[]).await;
    app.later(DAY);
    let other = app.sign_up("eve@example.com").await;
    shop.ordered(&other, true).await;
    proves(&shop, &["order"]).await;
    shop.ordered(&other, true).await;
    app.later(MINUTE);
    assert_eq!(wrong(&shop).await, []);
    let said = "SELECT count(*) FROM roka.audit WHERE action = 'audit.prove' AND mark IS NOT NULL";
    assert_eq!(shop.n(said).await, 3);

    app.later(DAY * 90);
    shop.on().await;
    shop.sets("audit.warm_after_days", json!(30)).await;
    app.program.run_round("roka.warm").await.unwrap();
    let hot = shop.n("SELECT count(*) FROM ONLY roka.audit WHERE action LIKE 'orders.%'");
    assert_eq!(hot.await, 0);
    assert_eq!(wrong(&shop).await, []);
    shop.sets("audit.cold_after_days", json!(60)).await;
    shop.sets("cold.on", json!(true)).await;
    app.program.run_round("roka.cold").await.unwrap();
    let left = shop.n("SELECT count(*) FROM roka.audit WHERE action LIKE 'orders.%'");
    assert_eq!(left.await, 0);
    assert_eq!(wrong(&shop).await, []);
    app.later(DAY);
    app.program.run_round("audit.check").await.unwrap();
    let stands = app.admin().await.get("/api/audit/proof").await.ok();
    assert!(stands["checked_at"].is_string() && stands["agrees_until"].is_string());
}

#[tokio::test]
async fn sections_that_are_gone_are_known_by_the_copy_outside_and_a_choice_altered_is_put_right() {
    let place = Place::default();
    let app = shop::app().share(ProofOutside(Box::new(place.clone())));
    let shop = Shop::open_as(app, &[]).await;
    let app = &shop.app;
    proves(&shop, &["order"]).await;
    let who = app.sign_up("bob@example.com").await;
    for _ in 0..3 {
        shop.ordered(&who, true).await;
        app.program.run_round("audit.chain").await.unwrap();
        app.later(MINUTE);
    }
    assert_eq!(place.0.lock().unwrap().len(), 3);
    assert_eq!(wrong(&shop).await, []);

    past(&shop, "DELETE FROM roka.audit_proved").await;
    app.program.run_round("audit.chain").await.unwrap();
    assert_eq!(wrong(&shop).await, [(Wrong::Choice, None)]);
    let kept = shop.n("SELECT count(*) FROM roka.audit_proved WHERE until IS NULL");
    assert_eq!(kept.await, 1);

    past(&shop, "DELETE FROM roka.audit_section WHERE n >= 3").await;
    shop.ordered(&who, true).await;
    app.program.run_round("audit.chain").await.unwrap();
    assert_eq!(wrong(&shop).await, [(Wrong::SectionGone, None)]);

    past(
        &shop,
        "DELETE FROM roka.audit_section WHERE n >= 3; DELETE FROM roka.audit_fault",
    )
    .await;
    let said = proof::restored(app.context()).await.unwrap();
    assert_eq!(said, Restored::Said);
    assert_eq!(wrong(&shop).await, []);

    let all = ["key", "section", "proved", "checked", "fault", "waits"];
    let all = all.map(|name| format!("DELETE FROM roka.audit_{name}"));
    past(&shop, &all.join("; ")).await;
    app.program.run_round("audit.check").await.unwrap();
    assert_eq!(wrong(&shop).await, [(Wrong::SectionGone, None)]);
    let watched: Value = app.admin().await.get("/api/watch").await.ok();
    assert!(
        watched["things"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one["name"] == "roka.watch.proof")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, run by hand"]
async fn a_line_that_is_proved() {
    const ORDERS: usize = 200;
    const TURNS: usize = 12;
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_RATE", "100000"),
        ("APP_BURST", "100000"),
    ];
    let shop = Shop::open_as(shop::app(), &settings).await;
    let plenty = "UPDATE shop.products SET stock = 1000000 RETURNING stock::bigint";
    shop.app.sql::<i64>(plenty, &[]).await;
    let who = shop.app.sign_up("bob@example.com").await;
    let median = |all: &mut [f64]| {
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    let (mut by_proof, mut by_chance) = (Vec::new(), Vec::new());
    for turn in 0..TURNS {
        let mut p50 = [[0.0; 2]; 2];
        for proved in [turn % 2, 1 - turn % 2] {
            let what = if proved == 1 { vec!["order"] } else { vec![] };
            let admin = shop.app.admin().await;
            let chosen = json!({"what": what});
            admin.put("/api/audit/proof", chosen).await.ok();
            for half in &mut p50[proved] {
                let mut took = Vec::with_capacity(ORDERS);
                for _ in 0..ORDERS {
                    let at = Instant::now();
                    shop.ordered(&who, false).await;
                    took.push(at.elapsed().as_secs_f64() * 1000.0);
                }
                *half = median(&mut took);
            }
        }
        let [plain, proved] = p50;
        println!("turn {turn}: ms p50 plain {plain:.3?} proved {proved:.3?}");
        by_proof.push((proved[0] + proved[1]) / (plain[0] + plain[1]));
        by_chance.extend([plain[1] / plain[0], proved[1] / proved[0]]);
    }
    for (name, all) in [
        ("proved to plain", &mut by_proof),
        ("the same twice", &mut by_chance),
    ] {
        let middle = median(all);
        let (low, high) = (all[all.len() / 4], all[all.len() * 3 / 4]);
        println!("{name}: {middle:.3}, half of the turns from {low:.3} to {high:.3}");
    }
    let sections = Instant::now();
    shop.app.program.run_round("audit.chain").await.unwrap();
    println!("the round that joins them: {:?}", sections.elapsed());
}
