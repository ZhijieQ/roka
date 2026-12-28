//! The tables compared with the records of the code, and the draft of a table for a record.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::TestApp;

#[tokio::test]
async fn all_that_does_not_fit_between_the_tables_and_the_code_is_said_at_once() {
    let app = TestApp::start(shop::app(), &[]).await;
    assert_eq!(app.program.check_tables().await.unwrap(), [""; 0]);
    let db = app.owner_connection().await;
    db.batch_execute(
        "ALTER TABLE shop.orders ALTER paid_at SET NOT NULL, ALTER address DROP NOT NULL, DROP CONSTRAINT orders_status_check,
           ADD CHECK (status IN ('placed', 'cancelled', 'paid', 'it''s lost'));
         ALTER TABLE shop.products ALTER stock TYPE bigint;
         ALTER TABLE shop.stores ADD COLUMN code text NOT NULL, ADD COLUMN note text, ADD COLUMN made date NOT NULL DEFAULT now();
         ALTER TABLE shop.products DROP COLUMN published, DROP CONSTRAINT products_pkey CASCADE;
         ALTER TABLE shop.order_lines DROP CONSTRAINT order_lines_pkey",
    )
    .await
    .unwrap();
    let told = app.program.check_tables().await.unwrap_err().to_string();
    let wrong: Vec<&str> = told.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        wrong,
        [
            "shop.orders.paid_at may not be empty, the field may",
            "shop.products lets two rows have the same (id): it has to be the PRIMARY KEY or UNIQUE",
            "shop.products.published is not there (boolean)",
            "shop.products.stock is int8, the field needs integer",
            "shop.stores.code has to be filled, and no field does",
            "the CHECK of shop.orders.status does not know 'refunded'",
            "rows are looked up or put in order by what no index begins with: shop.order_lines.order_id (what belongs to order)",
            "rows are looked up or put in order by what no index begins with: shop.products.id (GET /api/products)",
        ]
    );

    // A later program has been here and changes the tables while this one still runs: it goes on, and tells of it.
    db.execute(
        "INSERT INTO roka_migrations.ran (part, name, hash) VALUES ('shop', '9999_later.sql', '')",
        &[],
    )
    .await
    .unwrap();
    let loose = app.program.check_tables().await.unwrap();
    for one in [
        "shop.orders.address may be empty, the field may not",
        "the CHECK of shop.orders.status lets in 'it's lost', which the code does not know",
        "shop.products.stock is int8, the field needs integer",
    ] {
        assert!(loose.iter().any(|told| told == one), "{one}: {loose:?}");
    }
}

#[tokio::test]
async fn a_program_says_how_it_does_with_the_tables_of_a_later_one() {
    let app = TestApp::start(shop::app(), &[]).await;
    let fits = app.program.fits().await.unwrap();
    assert_eq!(
        [&fits.wrong, &fits.loose, &fits.unread, &fits.waits],
        [&Vec::<String>::new(); 4]
    );
    let db = app.owner_connection().await;
    db.batch_execute(
        "INSERT INTO roka_migrations.ran (part, name, hash) VALUES ('shop', '9999_later.sql', '');
         ALTER TABLE shop.orders ALTER address DROP NOT NULL, DROP CONSTRAINT orders_status_check,
           ADD CHECK (status IN ('placed', 'cancelled', 'paid', 'refunded', 'it''s lost'));
         ALTER TABLE shop.stores ALTER name DROP NOT NULL;
         INSERT INTO shop.stores (id, name, opened_at) VALUES ('01900000-0000-7000-8000-000000000000', NULL, now());
         INSERT INTO roka_tasks.task (name, input, cause, at) VALUES ('shop.weigh', '{}', 'test', now())",
    )
    .await
    .unwrap();
    let nameless = "shop.stores.name may be empty, the field may not";
    let fits = app.program.fits().await.unwrap();
    assert_eq!(fits.wrong, [""; 0]);
    assert_eq!(
        fits.loose,
        [
            "shop.orders.address may be empty, the field may not",
            nameless,
            "the CHECK of shop.orders.status lets in 'it's lost', which the code does not know",
        ]
    );
    assert_eq!(fits.unread, [nameless]);
    assert_eq!(fits.waits, ["1 tasks shop.weigh"]);
    db.batch_execute(
        "ALTER TABLE shop.stores ADD COLUMN code text NOT NULL DEFAULT ''; ALTER TABLE shop.stores ALTER code DROP DEFAULT",
    )
    .await
    .unwrap();
    let fits = app.program.fits().await.unwrap();
    assert_eq!(
        fits.wrong,
        ["shop.stores.code has to be filled, and no field does"]
    );
}

#[tokio::test]
async fn tables_made_by_the_drafts_are_as_the_code_has_them() {
    let app = TestApp::start(shop::app(), &[]).await;
    let db = app.owner_connection().await;
    db.batch_execute(
        "DROP TABLE shop.stores, shop.products, shop.orders, shop.order_lines CASCADE",
    )
    .await
    .unwrap();
    assert!(app.program.check_tables().await.is_err());
    let mut kinds: Vec<_> = app.context().kinds.all().map(|kind| kind.name).collect();
    kinds.sort_unstable();
    for kind in kinds {
        let draft = app.program.draft_of_tables(kind).unwrap();
        db.batch_execute(&draft)
            .await
            .unwrap_or_else(|e| panic!("{e:?}\n{draft}"));
    }
    assert_eq!(app.program.check_tables().await.unwrap(), [""; 0]);
    let order = app.program.draft_of_tables("order").unwrap();
    for part in [
        "CREATE TABLE shop.orders (\n  id uuid PRIMARY KEY,\n",
        "  status text NOT NULL CHECK (status IN ('placed', 'cancelled', 'paid', 'refunded')),\n",
        "  paid_at timestamptz,\n",
        "CREATE TABLE shop.order_lines (\n",
        "CREATE INDEX order_lines_order_id ON shop.order_lines (order_id);\n",
    ] {
        assert!(order.contains(part), "{part}\n{order}");
    }
    assert_eq!(app.program.draft_of_tables("nothing"), None);
}
