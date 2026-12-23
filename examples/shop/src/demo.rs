//! What the shop has come to in a month, to look at: `cargo run -p shop -- seed demo`.

use roka::{Seeding, prelude::*};

pub async fn demo(seed: Seeding) -> Result<()> {
    let day = SignedDuration::from_hours(24);
    seed.at(seed.now() - day * 30);
    let ann = seed.person("ann@example.com").await?;
    let bob = seed.person("bob@example.com").await?;

    let store = ann.post("/api/stores", json!({"name": "Corner"})).await?;
    let store = store["id"].as_str().unwrap_or_default();
    let products = format!("/api/stores/{store}/products");
    let mut teas = Vec::new();
    for (name, price) in [("Green tea", 1250), ("Black tea", 980), ("Rooibos", 1100)] {
        let price = json!({"amount": price, "currency": "EUR"});
        let tea = json!({"name": name, "price": price, "stock": 200, "published": true});
        teas.push(ann.post(&products, tea).await?["id"].clone());
    }
    for (n, tea) in (1..=24).zip(teas.iter().cycle()) {
        seed.later(day);
        let lines = json!([{"product_id": tea, "quantity": n % 4 + 1}]);
        let order = json!({"store_id": store, "lines": lines, "address": "1 High Street", "phone": "+44 20 7946 0000"});
        let order = bob.post("/api/orders", order).await?;
        if n % 6 == 0 {
            let order = order["order"]["id"].as_str().unwrap_or_default();
            bob.post(&format!("/api/orders/{order}/cancel"), json!({}))
                .await?;
        }
    }
    Ok(())
}
