//! What people send: taken as it comes, looked at before it is anybody's, tied to a record and taken off it, given by the
//! record's rule.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::{Duration, Instant};

use futures_util::{StreamExt, future::join_all, stream};
use roka::prelude::*;
use roka_testing::{Body, Method, TestApp, json};

use crate::shop::{PIXEL, open_store, shop};

/// A PDF: what tells it is one, and then enough to be worth reading in parts.
fn paper(size: usize) -> Vec<u8> {
    let mut all = b"%PDF-1.7\n".to_vec();
    all.extend((0..size.saturating_sub(all.len())).map(|n| (n % 251) as u8));
    all
}

/// A file comes as it is sent, and not more of it than one may send; who reads it may ask for a part.
#[tokio::test]
async fn a_file_is_taken_as_it_comes_and_given_in_parts() {
    let app = shop().await;
    let manager = app.sign_up("manager@example.com").await;
    let sent = paper(300_000);
    let file = manager.upload("terms.pdf", sent.clone()).await.ok();
    assert_eq!(
        (file["type"].as_str(), file["size"].as_i64()),
        (Some("application/pdf"), Some(300_000))
    );
    let at = format!("/api/files/{}", file["id"].as_str().unwrap());
    let (answer, bytes) = manager
        .clone()
        .with_header("range", "bytes=100-199")
        .raw(Method::GET, &at, roka_testing::Body::empty(), "")
        .await;
    assert_eq!(answer.status, 206);
    assert_eq!(answer.headers["content-range"], "bytes 100-199/300000");
    assert_eq!(bytes, sent[100..200]);
    let (answer, bytes) = manager
        .clone()
        .with_header("range", "bytes=-10")
        .raw(Method::GET, &at, roka_testing::Body::empty(), "")
        .await;
    assert_eq!(
        (answer.status, bytes.as_slice()),
        (206, &sent[sent.len() - 10..])
    );
    let (answer, _) = manager
        .clone()
        .with_header("range", "bytes=300000-")
        .raw(Method::GET, &at, roka_testing::Body::empty(), "")
        .await;
    assert_eq!(
        (
            answer.status,
            answer.headers["content-range"].to_str().unwrap()
        ),
        (416, "bytes */300000")
    );
    let (status, whole) = manager.bytes(&at).await;
    assert_eq!((status, whole == sent), (200, true));
    // More than fifteen megabytes is not taken.
    manager
        .upload("huge.pdf", paper((15 << 20) + 1))
        .await
        .refused(413, "file_too_large");
    // A folder has no address to put a file to oneself.
    manager
        .post("/api/files/direct", json!({"name": "big.pdf"}))
        .await
        .refused(503, "direct_upload_unavailable");
}

/// Where the tests keep files as a store does; APP_TEST_S3_URL says another.
fn bucket() -> String {
    std::env::var("APP_TEST_S3_URL")
        .unwrap_or_else(|_| "http://test:only-for-tests@127.0.0.1:57070/files".to_owned())
}

/// The same bucket, in the host: every machine knows what ends in `localhost` for itself.
fn bucket_in_host() -> String {
    let at = bucket().replace("@127.0.0.1", "@files.localhost");
    let host = at.strip_suffix("/files").unwrap();
    format!("{host}?bucket=files")
}

/// All that is asked of a place, of a folder, and of a bucket however its address is written; nothing of it stays.
#[tokio::test]
async fn a_place_proves_itself_whichever_way_it_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().to_str().unwrap().to_owned();
    for (at, steps) in [(folder, 8), (bucket(), 10), (bucket_in_host(), 10)] {
        let place = roka::files::Place::open(&at).unwrap();
        let mut said = Vec::new();
        let went = place.prove(None, |line| said.push(line.to_owned())).await;
        went.unwrap_or_else(|e| panic!("{e:#}\n{said:#?}"));
        assert_eq!(said.len(), steps, "{said:#?}");
        assert!(
            said.iter().all(|line| line.starts_with("ok   ")),
            "{said:#?}"
        );
        assert!(place.list("try-").await.unwrap().is_empty());
    }
}

/// A store lists no more than a thousand at once.
#[tokio::test]
async fn more_than_a_store_lists_at_once_are_all_listed() {
    const MANY: usize = 1100;
    let place = roka::files::Place::open(&bucket()).unwrap();
    let begins = format!("many-{}-", uuid::Uuid::new_v4());
    let names: Vec<String> = (0..MANY).map(|n| format!("{begins}{n:04}")).collect();
    let put = stream::iter(&names).map(|name| {
        let one = stream::iter([Ok(name.clone().into_bytes().into())]);
        place.put(name, Box::pin(one))
    });
    let put: Vec<_> = put.buffer_unordered(16).collect().await;
    let mut listed = place.list(&begins).await.unwrap();
    let gone = stream::iter(&names).map(|name| place.remove(name));
    let gone: Vec<_> = gone.buffer_unordered(16).collect().await;
    for each in put.into_iter().chain(gone) {
        each.unwrap();
    }
    listed.sort();
    let all: Vec<_> = names.iter().map(|n| (n.clone(), n.len() as u64)).collect();
    assert_eq!(listed, all);
    assert!(place.list(&begins).await.unwrap().is_empty());
}

/// What a store refuses is told with what to change, and never with the secret.
#[tokio::test]
async fn what_a_store_refuses_is_told_with_what_to_change() {
    let host = bucket_in_host();
    let at = |from: &str, to: &str| {
        assert!(host.contains(from), "{host}");
        host.replace(from, to)
    };
    for (at, right) in [
        (
            at("only-for-tests", "hunter2"),
            "the SECRET is not that of the KEY",
        ),
        (at("//test:", "//nobody:"), "no such KEY"),
        (at("files", "nothing"), "there is no bucket nothing here"),
        (format!("{host}&region=eu-west-1"), "?region=us-east-1"),
        (
            at("files.localhost", "files.nowhere.invalid"),
            "no such host is known",
        ),
        (
            "http://a:b@files.localhost:9?bucket=files".to_owned(),
            "nothing answers there",
        ),
    ] {
        let told = match roka::files::Place::open(&at) {
            Ok(place) => place.look().await,
            Err(error) => Err(error),
        };
        let told = format!("{:#}", told.expect_err(&at));
        assert!(told.contains(right) && !told.contains("hunter2"), "{told}");
    }
}

/// A large file goes straight into the bucket, and is looked at afterwards as one sent through the system is.
#[tokio::test]
async fn a_file_put_into_the_bucket_by_the_sender_is_looked_at_before_it_is_kept() {
    let bucket = bucket_in_host();
    let app = TestApp::start(
        // Straight into the bucket goes what is too large to be sent through the system.
        shop::app().files(|files| files.largest = 100_000),
        &[("APP_REGISTRATION", "open"), ("APP_FILES", &bucket)],
    )
    .await;
    let manager = app.sign_up("manager@example.com").await;
    let put = |bytes: Vec<u8>, name: &'static str| {
        let manager = &manager;
        async move {
            let there = manager
                .post("/api/files/direct", json!({"name": name}))
                .await
                .ok();
            let put = reqwest::Client::new()
                .put(there["url"].as_str().unwrap())
                .body(bytes)
                .send()
                .await
                .unwrap();
            assert!(put.status().is_success(), "{put:?}");
            let id = there["id"].as_str().unwrap().to_owned();
            (
                id.clone(),
                manager
                    .post(&format!("/api/files/{id}/sent"), json!({}))
                    .await,
            )
        }
    };
    // Not there yet, it can be said again once it is.
    let early = manager
        .post("/api/files/direct", json!({"name": "early.pdf"}))
        .await
        .ok();
    let early = format!("/api/files/{}/sent", early["id"].as_str().unwrap());
    for _ in 0..2 {
        let no = manager.post(&early, json!({})).await;
        no.refused(422, "file_not_sent");
    }
    let sent = paper(200_000);
    let (id, done) = put(sent.clone(), "big.pdf").await;
    let done = done.ok();
    assert_eq!(
        (done["type"].as_str(), done["size"].as_i64()),
        (Some("application/pdf"), Some(200_000))
    );
    let (status, bytes) = manager.bytes(&format!("/api/files/{id}")).await;
    assert_eq!((status, bytes == sent), (200, true));
    // Said again, it is what it was found to be.
    let again = format!("/api/files/{id}/sent");
    assert_eq!(manager.post(&again, json!({})).await.ok(), done);
    // What is put to the same address afterwards is not what is kept.
    let again = manager
        .post("/api/files/direct", json!({"name": "again.pdf"}))
        .await
        .ok();
    let url = again["url"].as_str().unwrap().to_owned();
    let again_id = again["id"].as_str().unwrap().to_owned();
    let small = paper(1000);
    reqwest::Client::new()
        .put(&url)
        .body(small.clone())
        .send()
        .await
        .unwrap();
    manager
        .post(&format!("/api/files/{again_id}/sent"), json!({}))
        .await
        .ok();
    reqwest::Client::new()
        .put(&url)
        .body(PIXEL.to_vec())
        .send()
        .await
        .unwrap();
    let (_, kept) = manager.bytes(&format!("/api/files/{again_id}")).await;
    assert!(kept == small, "what was looked at is what is kept");
    // A picture is made anew, with a small one; what may not be kept is not, and to say it again finds nothing.
    let (id, done) = put(PIXEL.to_vec(), "tea.png").await;
    assert_eq!(done.ok()["width"], 1);
    let small = manager.bytes(&format!("/api/files/{id}?small")).await;
    assert_eq!(small.0, 200);
    let (id, done) = put(b"just words".to_vec(), "words.pdf").await;
    done.refused(422, "file_type_not_allowed");
    let again = format!("/api/files/{id}/sent");
    manager
        .post(&again, json!({}))
        .await
        .refused(404, "not_found");
    // Somebody else cannot say it is sent.
    let there = manager
        .post("/api/files/direct", json!({"name": "late.pdf"}))
        .await
        .ok();
    let other = app.sign_up("other@example.com").await;
    other
        .post(
            &format!("/api/files/{}/sent", there["id"].as_str().unwrap()),
            json!({}),
        )
        .await
        .refused(404, "not_found");
}

/// Whoever sends one hears that it is not kept, and that he may send it again.
#[tokio::test]
async fn a_file_the_store_does_not_take_is_said_not_to_be_kept() {
    let down = axum::Router::new().fallback(async || axum::http::StatusCode::SERVICE_UNAVAILABLE);
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://k:s@{}/files", door.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(door, down).await });
    let settings = [("APP_REGISTRATION", "open"), ("APP_FILES", at.as_str())];
    let app = TestApp::start(shop::app(), &settings).await;
    let ann = app.sign_up("ann@example.com").await;
    let sent = ann.upload("terms.pdf", paper(300_000)).await;
    sent.refused(503, "file_not_kept");
    assert!(sent.headers.contains_key("retry-after"), "{sent:?}");
}

/// Said twice at once, as by a double click, one looks at it and the other takes nothing away.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_said_twice_at_once_to_be_there_stays_whole() {
    let settings = [("APP_REGISTRATION", "open"), ("APP_FILES", &*bucket())];
    let app = TestApp::start(shop::app(), &settings).await;
    let manager = app.sign_up("manager@example.com").await;
    let http = reqwest::Client::new();
    for _ in 0..5 {
        let there = manager
            .post("/api/files/direct", json!({"name": "big.pdf"}))
            .await
            .ok();
        let (url, id) = (
            there["url"].as_str().unwrap(),
            there["id"].as_str().unwrap(),
        );
        let sent = paper(3 << 20);
        http.put(url).body(sent.clone()).send().await.unwrap();
        let said = format!("/api/files/{id}/sent");
        let all = join_all((0..4).map(|_| manager.post(&said, json!({})))).await;
        assert!(all.iter().any(|a| a.status == 200), "{all:?}");
        for other in all.iter().filter(|a| a.status != 200) {
            other.refused(409, "file_being_looked_at");
        }
        assert_eq!(manager.post(&said, json!({})).await.status, 200);
        let (status, kept) = manager.bytes(&format!("/api/files/{id}")).await;
        assert_eq!((status, kept == sent), (200, true));
    }
}

/// Who sends slowly, or nothing at all behind the head, keeps nobody else out: signed in or not.
#[tokio::test]
async fn who_sends_slowly_holds_no_place() {
    let settings = [("APP_REGISTRATION", "open"), ("APP_MAX_REQUESTS", "2")];
    let app = TestApp::start(shop::app(), &settings).await;
    let ann = app.sign_up("ann@example.com").await;
    let bob = app.sign_up("bob@example.com").await;
    let never = || Body::from_stream(stream::pending::<Result<Vec<u8>, std::io::Error>>());
    let slow = |path: &'static str| {
        let (bob, anyone) = (bob.clone(), app.anyone());
        tokio::spawn(async move {
            let who = if path.contains("login") { anyone } else { bob };
            who.raw(Method::POST, path, never(), "application/json")
                .await
        })
    };
    let slow: Vec<_> = (0..40)
        .map(|n| slow(["/api/auth/login", "/api/files?name=a.pdf"][n % 2]))
        .collect();
    // Each has its place until it is seen that nothing comes behind the head: once that is so of all, none is in her way.
    let from = Instant::now();
    let mut in_a_row = 0;
    while in_a_row < 20 {
        assert!(
            from.elapsed() < Duration::from_secs(10),
            "they keep her out"
        );
        let done = ann.get("/api/me").await;
        in_a_row = if done.status == 503 { 0 } else { in_a_row + 1 };
        if in_a_row > 0 {
            done.ok();
        }
    }
    // What comes in pieces comes whole.
    let pieces = paper(100_000)
        .chunks(10_000)
        .map(<[u8]>::to_vec)
        .collect::<Vec<_>>();
    let pieces = stream::iter(pieces).then(|piece| async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        Ok::<_, std::io::Error>(piece)
    });
    let sent = ann.raw(
        Method::POST,
        "/api/files?name=a.pdf",
        Body::from_stream(pieces),
        "",
    );
    assert_eq!(sent.await.0.ok()["size"], 100_000);
    slow.iter().for_each(tokio::task::JoinHandle::abort);
}

/// How large a file is, read through the rule of its record.
async fn how_large(db: Reader, Path(id): Path<Id<File>>) -> Result<Json<usize>> {
    let file = db.file(id).await?;
    let cx = db.context().clone();
    drop(db);
    let (_, mut coming) = roka::files::read(&cx, id).await?;
    let mut size = 0;
    while let Some(some) = coming.next().await {
        size += some.map_err(anyhow::Error::from)?.len();
    }
    check(file.size == i64::try_from(size).ok(), "size_differs")?;
    Ok(Json(size))
}

/// The names of the files a product has.
async fn names(
    db: Reader,
    Path(id): Path<Id<shop::products::Product>>,
) -> Result<Json<Vec<String>>> {
    let mut all = db.attached::<shop::products::Product>(&[id]).await?;
    let all = all.remove(&id).unwrap_or_default();
    Ok(Json(all.into_iter().map(|f| f.name).collect()))
}

#[tokio::test]
async fn a_file_is_read_by_the_rule_of_its_record_and_taken_off_it_is_loose_again() {
    let looks = Module::new("looks").routes([
        get("/api/looks/{id}", PUBLIC, how_large),
        get("/api/looks/{id}/names", PUBLIC, names),
    ]);
    let settings = [("APP_REGISTRATION", "open")];
    let app = TestApp::start(shop::app().module(looks), &settings).await;
    let (manager, store, _) = open_store(&app, "manager@example.com", 1).await;
    let anyone = app.anyone();
    let mut photos = Vec::new();
    for name in ["one.png", "two.png"] {
        let sent = manager.upload(name, PIXEL.to_vec()).await.ok();
        photos.push(sent["id"].as_str().unwrap().to_owned());
    }
    let product = |published: bool, photo: Option<&String>| json!({"name": "Green tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": published, "photo_id": photo});
    let made = manager
        .post(
            &format!("/api/stores/{store}/products"),
            product(false, Some(&photos[0])),
        )
        .await
        .ok();
    let at = format!("/api/products/{}", made["id"].as_str().unwrap());
    let names = format!("/api/looks/{}/names", made["id"].as_str().unwrap());
    let look = |n: usize| format!("/api/looks/{}", photos[n]);
    // Not published: the one who edits it reads its picture, anyone else does not.
    assert!(manager.get(&look(0)).await.ok().as_u64().unwrap() > 0);
    anyone.get(&look(0)).await.refused(404, "not_found");
    assert_eq!(manager.get(&names).await.ok(), json!(["onepng.png"]));
    assert_eq!(anyone.get(&names).await.ok(), json!([]));
    // Another in its place: the first is nobody's but his who sent it, and he may give it back.
    manager.put(&at, product(true, Some(&photos[1]))).await.ok();
    assert_eq!(anyone.get(&names).await.ok(), json!(["twopng.png"]));
    assert_eq!(anyone.get(&look(1)).await.status, 200);
    anyone.get(&look(0)).await.refused(404, "not_found");
    assert_eq!(manager.get(&look(0)).await.status, 200);
    manager.put(&at, product(true, Some(&photos[0]))).await.ok();
    assert_eq!(anyone.get(&names).await.ok(), json!(["onepng.png"]));
    // Whoever has it already is told so, and only as long as he may have it.
    let file = format!("/api/files/{}", photos[0]);
    let (answer, bytes) = anyone.raw(Method::GET, &file, Body::empty(), "").await;
    let print = answer.headers["etag"].to_str().unwrap().to_owned();
    assert!(!bytes.is_empty());
    let asks = anyone.clone().with_header("if-none-match", &print);
    let (answer, bytes) = asks.raw(Method::GET, &file, Body::empty(), "").await;
    assert_eq!((answer.status, bytes.len()), (304, 0));
    manager
        .put(&at, product(false, Some(&photos[0])))
        .await
        .ok();
    let (answer, _) = asks.raw(Method::GET, &file, Body::empty(), "").await;
    assert_eq!(answer.status, 404);
    // Taken off, it goes a day later.
    manager.put(&at, product(false, None)).await.ok();
    app.later(roka_testing::SignedDuration::from_hours(25));
    app.rounds().await;
    let left: Vec<uuid::Uuid> = app.sql("SELECT id FROM roka_files.file", &[]).await;
    assert!(left.is_empty(), "{left:?}");
}

/// One person has only so much lying about that nothing uses, and so many on their way at once; what he does not want he lets go of.
#[tokio::test]
async fn one_person_does_not_fill_the_disk_nor_take_every_place() {
    let app = shop::app().files(|files| files.loose = 100_000);
    let app = TestApp::start(app, &[("APP_REGISTRATION", "open")]).await;
    let (ann, bob) = (
        app.sign_up("ann@example.com").await,
        app.sign_up("bob@example.com").await,
    );
    let mut sent = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let file = ann.upload(name, paper(60_000)).await.ok();
        sent.push(format!("/api/files/{}", file["id"].as_str().unwrap()));
    }
    let no = ann.upload("c.pdf", paper(60_000)).await;
    no.refused(429, "too_many_loose");
    bob.upload("c.pdf", paper(60_000)).await.ok();
    bob.delete(&sent[0]).await.refused(404, "not_found");
    ann.delete(&sent[0]).await.ok();
    ann.delete(&sent[0]).await.refused(404, "not_found");
    ann.get(&sent[0]).await.refused(404, "not_found");
    let left: Vec<i64> = app.sql("SELECT count(*) FROM roka_files.file", &[]).await;
    assert_eq!(left, [2]);
    ann.upload("c.pdf", paper(10_000)).await.ok();
    // On their way at once.
    let never = || Body::from_stream(stream::pending::<Result<Vec<u8>, std::io::Error>>());
    let slow: Vec<_> = (0..4)
        .map(|_| {
            let (bob, body) = (bob.clone(), never());
            tokio::spawn(async move { bob.raw(Method::POST, "/api/files?name=a", body, "").await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let no = bob.upload("d.pdf", paper(10)).await;
    assert!(no.headers.contains_key("retry-after"));
    no.refused(429, "too_many_at_once");
    ann.upload("d.pdf", paper(10_000)).await.ok();
    slow.iter().for_each(tokio::task::JoinHandle::abort);
}

/// The store takes its time: who waits for it holds no connection to the database, and all else goes on.
#[tokio::test]
async fn who_waits_for_the_store_holds_no_connection() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_DB_MAX_CONNS", "2"),
        ("APP_MAX_REQUESTS", "40"),
    ];
    let app = shop::app();
    let slow = axum::Router::new().fallback(async || {
        tokio::time::sleep(Duration::from_secs(3)).await;
        "late"
    });
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://k:s@{}/files", door.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(door, slow).await });
    let settings = [&settings[..], &[("APP_FILES", at.as_str())]].concat();
    let app = TestApp::start(app, &settings).await;
    let ann = app.sign_up("ann@example.com").await;
    let account: uuid::Uuid = ann.account().await.parse().unwrap();
    let file = uuid::Uuid::new_v4();
    let db = app.program.cx.write.get().await.unwrap();
    db.execute(
        "INSERT INTO roka_files.file (id, name, type, size, sent_by, sent_at) VALUES ($1, 'a.pdf', 'application/pdf', 4, $2, now())",
        &[&file, &account],
    )
    .await
    .unwrap();
    drop(db);
    let waits: Vec<_> = (0..10)
        .map(|_| {
            let ann = ann.clone();
            tokio::spawn(async move { ann.bytes(&format!("/api/files/{file}")).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let begun = Instant::now();
    for _ in 0..5 {
        ann.get("/api/me").await.ok();
    }
    assert!(
        begun.elapsed() < Duration::from_secs(1),
        "{:?}",
        begun.elapsed()
    );
    for one in waits {
        assert_eq!(one.await.unwrap().0, 200);
    }
}
