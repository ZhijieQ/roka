//! What goes, by hand or because it was kept long enough, and what goes with it; and what is taken of files.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_testing::{Client, SignedDuration, TestApp, json};

async fn shop(app: roka::App) -> (TestApp, Client, String) {
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let manager = app.sign_up("manager@example.com").await;
    let store = json!({"name": "Corner"});
    let store = manager.post("/api/stores", store).await.ok();
    (app, manager, store["id"].as_str().unwrap().to_owned())
}

/// Something of a type that is taken and `size` bytes large.
fn paper(size: usize) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    bytes.resize(size, b'x');
    bytes
}

#[tokio::test]
async fn the_picture_of_a_product_goes_with_it() {
    let (app, manager, store) = shop(shop::app()).await;
    let picture = manager.upload("tea.png", crate::shop::PIXEL.to_vec()).await;
    let picture = picture.ok()["id"].as_str().unwrap().to_owned();
    let there = || app.files().join(&picture).exists();
    let tea = json!({"name": "Tea", "price": {"amount": 100, "currency": "EUR"}, "stock": 1, "published": true, "photo_id": picture});
    let tea = manager
        .post(&format!("/api/stores/{store}/products"), tea)
        .await
        .ok();
    app.later(SignedDuration::from_hours(48));
    app.rounds().await;
    assert!(there(), "it belongs to a product");
    let tea = format!("/api/products/{}", tea["id"].as_str().unwrap());
    let manager = app
        .anyone()
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    manager.delete(&tea).await.ok();
    app.later(SignedDuration::from_hours(1));
    app.rounds().await;
    assert!(!there());
}

/// However many there are, and though the oldest are still needed.
#[tokio::test]
async fn all_that_was_kept_long_enough_goes_but_what_something_points_to() {
    let (app, manager, store) = shop(shop::app()).await;
    let (now, who) = (app.now(), manager.account().await);
    app.sql::<i32>(
        "INSERT INTO shop.orders (id, customer_id, store_id, status, total, total_currency, placed_at, address)
         SELECT gen_random_uuid(), $1::text::uuid, $2::text::uuid, 'cancelled', 1, 'EUR', $3::timestamptz - n * interval '1 minute', 'x'
         FROM generate_series(1, 700) n RETURNING 1",
        &[&who, &store, &now],
    )
    .await;
    // Something that needs the 250 oldest of them.
    app.sql::<i32>(
        "CREATE TABLE shop.claims (order_id uuid REFERENCES shop.orders)",
        &[],
    )
    .await;
    app.sql::<i32>(
        "INSERT INTO shop.claims SELECT id FROM shop.orders ORDER BY placed_at LIMIT 250 RETURNING 1",
        &[],
    )
    .await;
    let days = json!({"value": 30});
    let admin = app.admin().await;
    admin
        .put("/api/settings/orders.keep_cancelled_days", days)
        .await
        .ok();
    let after = manager.get("/api/changes?kinds=order").await.ok()["after"]
        .as_str()
        .unwrap()
        .to_owned();
    app.later(SignedDuration::from_hours(24 * 31));
    app.rounds().await;
    let left = "SELECT count(*) FROM shop.orders o WHERE EXISTS (SELECT FROM shop.claims c WHERE c.order_id = o.id) = $1";
    assert_eq!(app.sql::<i64>(left, &[&true]).await, [250]);
    assert_eq!(app.sql::<i64>(left, &[&false]).await, [0]);
    let said = "SELECT count(*) FROM roka.audit WHERE action = 'order.expire' AND op = 'delete' AND detail->>'why' = 'kept long enough'";
    assert_eq!(app.sql::<i64>(said, &[]).await, [450]);
    // Whoever keeps a copy hears of it, as of one taken away by hand.
    let manager = app
        .anyone()
        .signed_in("manager@example.com", roka_testing::PASSWORD)
        .await;
    let told = manager
        .get(&format!("/api/changes?kinds=order&after={after}"))
        .await
        .ok();
    let told = told["data"].as_array().unwrap();
    assert!(
        !told.is_empty() && told.iter().all(|one| one["op"] == "delete"),
        "{told:?}"
    );
}

/// The audit of years goes, the rest stays.
#[tokio::test]
async fn the_audit_goes_when_it_was_kept_long_enough() {
    let (app, _, _) = shop(shop::app()).await;
    let made = |days: i64, n: i32| {
        let at = app.now() - SignedDuration::from_hours(24 * days);
        let ids: Vec<uuid::Uuid> = (0..n).map(|_| roka_values::made(at)).collect();
        (at, ids)
    };
    for (at, ids) in [made(400, 1500), made(190, 20)] {
        app.sql::<i32>(
            "INSERT INTO roka.audit (id, at, action, outcome, codes, way, cause, agent) SELECT id, $2, 'test.old', 'done', '{}', 'system', 'test', '' FROM unnest($1::uuid[]) id RETURNING 1",
            &[&ids, &at],
        )
        .await;
    }
    let days = json!({"value": 200});
    let admin = app.admin().await;
    admin.put("/api/settings/audit.keep_days", days).await.ok();
    app.program.run_round("roka.expire_audit").await.unwrap();
    app.work().await;
    let left = "SELECT count(*) FROM roka.audit WHERE action = 'test.old'";
    assert_eq!(app.sql::<i64>(left, &[]).await, [20]);
}

/// More than any number in an hour, and past one that cannot go.
#[tokio::test]
async fn all_files_nothing_has_go() {
    let (app, manager, _) = shop(shop::app()).await;
    let who = manager.account().await;
    app.sql::<i32>(
        "INSERT INTO roka_files.file (id, name, type, size, sent_by, sent_at) SELECT gen_random_uuid(), 'x', 'application/pdf', 1, $1::text::uuid, $2 FROM generate_series(1, 230) RETURNING 1",
        &[&who, &app.now()],
    )
    .await;
    // The first of them cannot be taken away: where it is kept there is a folder of its name.
    let first: Vec<String> = app
        .sql("SELECT id::text FROM roka_files.file LIMIT 1", &[])
        .await;
    std::fs::create_dir(app.files().join(&first[0])).unwrap();
    app.later(SignedDuration::from_hours(25));
    app.rounds().await;
    let left: Vec<String> = app.sql("SELECT id::text FROM roka_files.file", &[]).await;
    assert_eq!(left, first);
}

#[tokio::test]
async fn the_system_says_what_is_taken_of_files() {
    let app = shop::app().files(|files| {
        files.largest = 1000;
        files.types = vec!["application/pdf", "video/mp4"];
    });
    let (_app, manager, _) = shop(app).await;
    let film = b"\0\0\0\x20ftypisom\0\0\x02\0".to_vec();
    assert_eq!(
        manager.upload("a.mp4", film).await.ok()["type"],
        "video/mp4"
    );
    manager.upload("b.pdf", paper(1000)).await.ok();
    manager
        .upload("b.pdf", paper(1001))
        .await
        .refused(413, "file_too_large");
    manager
        .upload("tea.png", crate::shop::PIXEL.to_vec())
        .await
        .refused(422, "file_type_not_allowed");
}

/// An archive with these in it, empty all of them.
fn archive(files: &[&str]) -> Vec<u8> {
    let (mut all, mut directory) = (Vec::new(), Vec::new());
    for name in files {
        let at = u32::try_from(all.len()).unwrap().to_le_bytes();
        let long = u16::try_from(name.len()).unwrap().to_le_bytes();
        let name = name.as_bytes();
        all.extend([b"PK\x03\x04", [0; 22].as_slice(), &long, &[0; 2], name].concat());
        directory.extend(
            [
                b"PK\x01\x02",
                [0; 24].as_slice(),
                &long,
                &[0; 12],
                &at,
                name,
            ]
            .concat(),
        );
    }
    let at = u32::try_from(all.len()).unwrap().to_le_bytes();
    let long = u32::try_from(directory.len()).unwrap().to_le_bytes();
    all.extend(directory);
    all.extend([b"PK\x05\x06", [0; 8].as_slice(), &long, &at, &[0; 2]].concat());
    all
}

#[tokio::test]
async fn a_module_says_what_it_has_a_use_for_and_those_of_an_office_are_told_by_what_is_in_them() {
    use roka::files::{FileType, Told, XLSX};
    const TABLE: FileType = FileType {
        name: "text/csv",
        told: Told::By(|head| std::str::from_utf8(head).is_ok_and(|text| text.contains(';'))),
    };
    let app = shop::app().module(roka::prelude::Module::new("tables").files(&[XLSX, TABLE]));
    let (app, manager, _) = shop(app).await;
    let content = "[Content_Types].xml";
    let sent = manager
        .upload("a.zip", archive(&[content, "xl/workbook.xml"]))
        .await
        .ok();
    assert_eq!(sent["type"], XLSX.name);
    let kept: Vec<String> = app.sql("SELECT type FROM roka_files.file", &[]).await;
    assert_eq!(kept, [XLSX.name]);
    let table = manager.upload("t.csv", b"a;b\n1;2".to_vec()).await.ok();
    assert_eq!(table["type"], "text/csv");
    // Not taken: slides, macros, an archive of anything, a page; and nothing of them is left.
    for (name, bytes) in [
        ("a.xlsx", archive(&[content, "ppt/presentation.xml"])),
        (
            "b.xlsx",
            archive(&[content, "xl/workbook.xml", "xl/vbaProject.bin"]),
        ),
        ("c.xlsx", archive(&["xl/workbook"])),
        ("d.csv", b"<svg/>".to_vec()),
    ] {
        manager
            .upload(name, bytes)
            .await
            .refused(422, "file_type_not_allowed");
    }
    let kept: Vec<String> = app
        .sql("SELECT type FROM roka_files.file ORDER BY id", &[])
        .await;
    assert_eq!(kept, [XLSX.name, "text/csv"]);
    let there = std::fs::read_dir(app.files()).unwrap();
    let there = there.filter(|e| {
        !e.as_ref()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.')
    });
    assert_eq!(there.count(), 2);
}

#[tokio::test]
#[should_panic(expected = "a page would run them")]
async fn a_type_a_page_would_run_does_not_start() {
    use roka::files::{FileType, Told};
    const DRAWING: FileType = FileType {
        name: "image/svg+xml",
        told: Told::Begins(&[(0, b"<svg")]),
    };
    shop(shop::app().module(roka::prelude::Module::new("drawings").files(&[DRAWING]))).await;
}
