//! A list as a file for a spreadsheet (`Accept: text/csv`).
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::{Method, TestApp, json};

use crate::shop::{open_store, order};

#[tokio::test]
async fn a_list_is_taken_as_a_file_of_all_he_sees_and_that_is_written_down() {
    let app = TestApp::start(shop::app(), &[("APP_REGISTRATION", "open")]).await;
    let (_, store, product) = open_store(&app, "manager@example.com", 10).await;
    let (ann, bob) = (
        app.sign_up("ann@example.com").await,
        app.sign_up("bob@example.com").await,
    );
    let mut asked = order(&store, &product, 2);
    asked["address"] = json!("=cmd|'/c calc'!A1, \"High\" Street");
    ann.post("/api/orders", asked).await.ok();
    bob.post("/api/orders", order(&store, &product, 1))
        .await
        .ok();
    // More than one part of it.
    app.owner_connection()
        .await
        .execute(
            "INSERT INTO shop.orders SELECT gen_random_uuid(), customer_id, store_id, 'cancelled', n, 'JPY', placed_at + n * interval '1 second', NULL, 'a', NULL
             FROM shop.orders, generate_series(1, 2500) AS n WHERE total = 2500",
            &[],
        )
        .await
        .unwrap();
    let file = ann.copied().with_header("accept", "text/csv");
    let (answer, bytes) = file
        .raw(
            Method::GET,
            "/api/orders?sort=placed_at&columns=status:State,total:Sum,total_currency,address:Where,placed_at,paid_at",
            Default::default(),
            "",
        )
        .await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers["content-type"], "text/csv; charset=utf-8");
    let named = answer.headers["content-disposition"].to_str().unwrap();
    assert!(
        named.starts_with("attachment; filename*=UTF-8''orders%20"),
        "{named}"
    );
    let text = String::from_utf8(bytes).unwrap();
    let lines: Vec<&str> = text.split("\r\n").collect();
    // The head, his and the 2500, and nothing behind the last.
    assert_eq!(lines.len(), 2503);
    assert_eq!(
        lines[0],
        "\u{feff}State,Sum,total_currency,Where,placed_at,paid_at"
    );
    assert!(
        lines[1].starts_with("placed,25.00,EUR,\"'=cmd|'/c calc'!A1, \"\"High\"\" Street\",20"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2500].starts_with("cancelled,2499,JPY,a,"),
        "{}",
        lines[2500]
    );
    let written: Vec<String> = app
        .sql("SELECT detail->>'of' || ' ' || (detail->>'rows') FROM roka.audit WHERE action = 'export'", &[])
        .await;
    assert_eq!(written, ["order 2501"]);

    // All columns where he names none; none of what is nobody's.
    let (_, all) = file
        .raw(
            Method::GET,
            "/api/orders?status=placed",
            Default::default(),
            "",
        )
        .await;
    let all = String::from_utf8(all).unwrap();
    assert!(
        all.contains("id,customer_id,store_id,status,total,total_currency,placed_at,paid_at,address,phone\r\n"),
        "{all}"
    );
    assert_eq!(all.lines().count(), 2);
    for wrong in ["columns=price", "page=2", "limit=10", "status=lost"] {
        file.get(&format!("/api/orders?{wrong}"))
            .await
            .refused(400, "query_invalid");
    }
    // The list of the stores says nothing of a file.
    file.get("/api/stores").await.refused(406, "not_exported");
    app.owner_connection()
        .await
        .execute(
            "INSERT INTO shop.orders SELECT gen_random_uuid(), customer_id, store_id, 'cancelled', n, 'JPY', placed_at, NULL, 'a', NULL
             FROM shop.orders, generate_series(1, 8000) AS n WHERE total = 2500 AND status = 'placed'",
            &[],
        )
        .await
        .unwrap();
    file.get("/api/orders")
        .await
        .refused(422, "export_too_large");
}
