//! What people send: taken as it comes, looked at before it is anybody's, tied to a record and taken off it, given by the
//! record's rule.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::{StreamExt, future::join_all, stream};
use roka::prelude::*;
use roka_testing::{Answer, Body, Method, TestApp, json};
use tokio::sync::Semaphore;

use crate::{
    picture::PIXEL,
    shop::{open_store, shop},
    until,
};

/// A PDF: what tells it is one, and then enough to be worth reading in parts.
fn paper(size: usize) -> Vec<u8> {
    let mut all = b"%PDF-1.7\n".to_vec();
    all.extend((0..size.saturating_sub(all.len())).map(|n| (n % 251) as u8));
    all
}

/// Where the place does not answer the file is only away; where it answers and has none, it is lost.
#[tokio::test]
async fn a_file_that_cannot_be_read_is_away_or_lost() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let file = ann.upload("terms.pdf", paper(100)).await.ok();
    let id = file["id"].as_str().unwrap().to_owned();
    let at = format!("/api/files/{id}");
    let away = async |of: &roka_testing::Client| {
        let no = of.get(&at).await;
        assert_eq!((no.status, no.code()), (503, "file_away"), "{no:?}");
        assert_eq!(no.headers["retry-after"], "5");
    };
    let (there, aside) = (app.files(), app.files().with_extension("aside"));
    std::fs::rename(&there, &aside).unwrap();
    away(&ann).await;
    std::fs::rename(&aside, &there).unwrap();
    assert_eq!(ann.bytes(&at).await.0, 200);
    std::fs::remove_file(there.join(&id)).unwrap();
    assert_eq!(ann.get(&at).await.status, 500);
    let none = "http://key:only-for-tests@127.0.0.1:9/files";
    let down = app.again(::shop::app(), &[("APP_FILES", none)]).await;
    away(
        &down
            .anyone()
            .signed_in("ann@example.com", roka_testing::PASSWORD)
            .await,
    )
    .await;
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
    for (at, steps) in [(folder, 9), (bucket(), 10), (bucket_in_host(), 10)] {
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

const PART: usize = 8 << 20;

/// One sent in parts, as a page does it.
struct InParts<'a> {
    by: &'a roka_testing::Client,
    id: String,
    all: &'a [u8],
}

impl<'a> InParts<'a> {
    async fn begin(by: &'a roka_testing::Client, mark: &str, all: &'a [u8]) -> Self {
        let begun = begun(by, mark, all.len()).await.ok();
        let id = begun["id"].as_str().unwrap().to_owned();
        Self { by, id, all }
    }
    fn part(&self, number: usize) -> Vec<u8> {
        let from = (number - 1) * PART;
        self.all[from..self.all.len().min(from + PART)].to_vec()
    }
    async fn put(&self, number: usize) -> Answer {
        self.put_as(number, self.part(number)).await
    }
    async fn put_as(&self, number: usize, bytes: Vec<u8>) -> Answer {
        let at = format!("/api/files/{}/parts/{number}", self.id);
        let sent = self.by.raw(Method::PUT, &at, Body::from(bytes), "");
        sent.await.0
    }
    async fn sent(&self) -> Answer {
        let at = format!("/api/files/{}/sent", self.id);
        self.by.post(&at, json!({})).await
    }
    async fn is_kept(&self) {
        let at = format!("/api/files/{}", self.id);
        let (status, bytes) = self.by.bytes(&at).await;
        assert_eq!((status, bytes == self.all), (200, true));
    }
}

async fn begun(by: &roka_testing::Client, mark: &str, size: usize) -> Answer {
    let asked = json!({"name": "big.pdf", "size": size, "mark": mark});
    by.post("/api/files/unfinished", asked).await
}

/// A system that keeps files in a folder, and one that keeps them in a bucket.
async fn each_place() -> [TestApp; 2] {
    let settings = [("APP_REGISTRATION", "open"), ("APP_FILES", &*bucket())];
    [shop().await, TestApp::start(shop::app(), &settings).await]
}

/// What is beside the files in the folder and not whole.
fn still_coming(app: &TestApp) -> Vec<std::path::PathBuf> {
    let there = std::fs::read_dir(app.files().join(".coming"));
    there.map_or(Vec::new(), |all| {
        all.map(|one| one.unwrap().path()).collect()
    })
}

/// The program ends in the middle, and another goes on with the same file: only what is not there yet is sent again.
#[tokio::test]
async fn a_large_file_goes_on_where_it_broke_off() {
    let all = paper(2 * PART + 1000);
    for app in each_place().await {
        let ann = app.sign_up("ann@example.com").await;
        let first = begun(&ann, "big 1", all.len()).await.ok();
        assert_eq!(
            (&first["part_size"], &first["parts"], &first["there"]),
            (&json!(PART), &json!(3), &json!([]))
        );
        assert_eq!(first["straight"], json!(false));
        let one = InParts::begin(&ann, "big 1", &all).await;
        assert_eq!(first["id"], json!(one.id));
        one.put(3).await.ok();
        one.put(1).await.ok();
        for wrong in [paper(1000), paper(PART + 1)] {
            let no = one.put_as(2, wrong).await;
            no.refused(422, "upload_broken");
        }
        for wrong in [0, 4] {
            let no = one.put_as(wrong, paper(10)).await;
            no.refused(422, "part_unknown");
        }
        let no = one.sent().await;
        no.refused(422, "parts_missing");
        assert_eq!(no.body["about"], json!([2]));

        let anew = app.again(shop::app(), &[]).await;
        let ann = anew.anyone();
        let ann = ann
            .signed_in("ann@example.com", roka_testing::PASSWORD)
            .await;
        let there = ann.get("/api/files/unfinished").await.ok();
        assert_eq!(there[0]["there"], json!([1, 3]));
        assert_eq!(there[0]["mark"], "big 1");
        let same = InParts::begin(&ann, "big 1", &all).await;
        assert_eq!(same.id, one.id);
        // The last that came of a part is the one that counts.
        same.put_as(2, vec![7; PART]).await.ok();
        same.put(2).await.ok();
        let bob = anew.sign_up("bob@example.com").await;
        let his = InParts {
            by: &bob,
            id: one.id.clone(),
            all: &all,
        };
        his.put(1).await.refused(404, "not_found");
        his.sent().await.refused(404, "not_found");
        assert_eq!(bob.get("/api/files/unfinished").await.ok(), json!([]));
        assert_ne!(InParts::begin(&bob, "big 1", &all).await.id, one.id);

        let done = same.sent().await.ok();
        assert_eq!(
            (&done["type"], &done["size"], &done["name"]),
            (
                &json!("application/pdf"),
                &json!(all.len()),
                &json!("big.pdf")
            )
        );
        same.is_kept().await;
        assert_eq!(same.sent().await.ok(), done);
        same.put(1).await.refused(404, "not_found");
        assert_eq!(ann.get("/api/files/unfinished").await.ok(), json!([]));
        assert_ne!(InParts::begin(&ann, "big 1", &all).await.id, one.id);
        let left = still_coming(&anew);
        assert!(left.is_empty(), "{left:?}");
    }
}

/// Two windows send the same file, and say at once that all is there: it is put together once.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_sent_by_two_at_once_is_one_and_whole() {
    let all = paper(PART + 1000);
    for app in each_place().await {
        let ann = app.sign_up("ann@example.com").await;
        for turn in 0..3 {
            let mark = format!("big {turn}");
            let both = join_all((0..2).map(|_| InParts::begin(&ann, &mark, &all))).await;
            assert_eq!(both[0].id, both[1].id);
            let one = &both[0];
            let parts = join_all([1, 2, 2, 1].map(|number| one.put(number))).await;
            parts.into_iter().for_each(|part| drop(part.ok()));
            let said = join_all((0..4).map(|_| one.sent())).await;
            assert!(said.iter().any(|a| a.status == 200), "{said:?}");
            for other in said.iter().filter(|a| a.status != 200) {
                other.refused(409, "file_being_looked_at");
            }
            assert_eq!(one.sent().await.status, 200);
            one.is_kept().await;
        }
    }
}

async fn changed(app: &TestApp, sql: &str) {
    let db = app.program.cx.write.get().await.unwrap();
    assert!(db.execute(sql, &[]).await.unwrap() > 0, "{sql}");
}

/// Whoever was putting it together is gone: nobody comes in between for a while, and then it is done anew.
#[tokio::test]
async fn what_nobody_is_at_any_more_is_put_together_by_another() {
    let all = paper(PART + 1000);
    for app in each_place().await {
        let ann = app.sign_up("ann@example.com").await;
        let one = InParts::begin(&ann, "big", &all).await;
        one.put(1).await.ok();
        one.put(2).await.ok();
        let now = app.now();
        changed(
            &app,
            &format!("UPDATE roka_files.file SET looked_at = '{now}'"),
        )
        .await;
        for no in [one.sent().await, one.put(2).await] {
            no.refused(409, "file_being_looked_at");
            assert!(no.headers.contains_key("retry-after"));
        }
        assert_eq!(
            begun(&ann, "big", all.len()).await.ok()["there"],
            json!([1, 2])
        );
        app.later(roka_testing::SignedDuration::from_mins(3));
        one.sent().await.ok();
        one.is_kept().await;
        // It was whole where it is kept, and the program ended before its row said so.
        let size = all.len();
        changed(&app, &format!("UPDATE roka_files.file SET said = {size}, mark = 'big', size = NULL, type = '', upload = 'gone'")).await;
        app.later(roka_testing::SignedDuration::from_mins(3));
        assert_eq!(begun(&ann, "big", size).await.ok()["there"], json!([1, 2]));
        assert_eq!(one.sent().await.ok()["type"], "application/pdf");
        one.is_kept().await;
    }
}

/// The bucket let go of the parts, or it is another by now: the file is the same, and all of it is sent again.
#[tokio::test]
async fn parts_the_bucket_let_go_of_are_sent_again() {
    let all = paper(PART + 1000);
    let [_, app] = each_place().await;
    let ann = app.sign_up("ann@example.com").await;
    let one = InParts::begin(&ann, "big", &all).await;
    one.put(1).await.ok();
    changed(
        &app,
        "UPDATE roka_files.file SET upload = gen_random_uuid()::text",
    )
    .await;
    let no = one.put(2).await;
    no.refused(503, "file_not_kept");
    assert!(no.headers.contains_key("retry-after"));
    one.put(2).await.ok();
    let again = begun(&ann, "big", all.len()).await.ok();
    assert_eq!(
        (&again["id"], &again["there"]),
        (&json!(one.id), &json!([2]))
    );
    one.put(1).await.ok();
    one.sent().await.ok();
    one.is_kept().await;
}

/// What may not be sent is said before all of it came, where that can be known.
#[tokio::test]
async fn what_may_not_be_sent_in_parts_is_said_early() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_FILES_LARGEST", "20MB"),
        ("APP_FILES_LOOSE", "30MB"),
    ];
    let app = TestApp::start(shop::app(), &settings).await;
    let ann = app.sign_up("ann@example.com").await;
    let no = begun(&ann, "a", (20 << 20) + 1).await;
    no.refused(413, "file_too_large");
    begun(&ann, "a", 0).await.refused(422, "input_invalid");
    // What is still to come counts, as large as it is said to be.
    let first = begun(&ann, "a", 14 << 20).await.ok();
    begun(&ann, "b", 14 << 20).await.ok();
    let no = begun(&ann, "c", 14 << 20).await;
    no.refused(429, "too_many_loose");
    let at = format!("/api/files/{}", first["id"].as_str().unwrap());
    ann.delete(&at).await.ok();
    begun(&ann, "c", 14 << 20).await.ok();

    let bob = app.sign_up("bob@example.com").await;
    let words = InParts::begin(&bob, "words", &[b' '; 1000]).await;
    let no = words.put(1).await;
    no.refused(422, "file_type_not_allowed");
    words.put(1).await.refused(404, "not_found");
    let tea = InParts::begin(&bob, "tea", PIXEL).await;
    tea.put(1).await.ok();
    assert_eq!(tea.sent().await.ok()["width"], 1);
    let small = bob.bytes(&format!("/api/files/{}?small", tea.id)).await;
    assert_eq!(small.0, 200);
    for n in 0..20 {
        begun(&bob, &format!("n{n}"), 10).await.ok();
    }
    let no = begun(&bob, "one more", 10).await;
    no.refused(429, "too_many_unsent");
    begun(&bob, "n0", 10).await.ok();
}

/// It is kept over a weekend, and leaves nothing behind when it goes.
#[tokio::test]
async fn what_is_never_finished_goes_after_some_days() {
    let app = shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let all = paper(PART + 1000);
    let one = InParts::begin(&ann, "big", &all).await;
    one.put(1).await.ok();
    let count = async || {
        let all: Vec<i64> = app.sql("SELECT count(*) FROM roka_files.file", &[]).await;
        (all[0], still_coming(&app).len())
    };
    app.later(roka_testing::SignedDuration::from_hours(3 * 24));
    app.rounds().await;
    assert_eq!(count().await, (1, 1));
    app.later(roka_testing::SignedDuration::from_hours(25));
    app.rounds().await;
    assert_eq!(count().await, (0, 0));
    // The same where he lets go of it himself.
    let ann = app.anyone();
    let ann = ann
        .signed_in("ann@example.com", roka_testing::PASSWORD)
        .await;
    let one = InParts::begin(&ann, "big", &all).await;
    one.put(2).await.ok();
    assert_eq!(count().await, (1, 1));
    ann.delete(&format!("/api/files/{}", one.id)).await.ok();
    assert_eq!(count().await, (0, 0));
}

/// Where browsers reach the bucket the parts go there past the program; what was looked at is what stays.
#[tokio::test]
async fn parts_put_into_the_bucket_by_the_sender_are_looked_at_before_the_file_is_kept() {
    let (at, all) = (bucket(), paper(PART + 1000));
    let browsers = format!("http://{}", at.split_once('@').unwrap().1);
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_FILES", &*at),
        ("APP_FILES_BROWSER", &*browsers),
    ];
    let app = TestApp::start(shop::app(), &settings).await;
    let ann = app.sign_up("ann@example.com").await;
    let http = reqwest::Client::new();
    let put = async |at: &str, bytes: Vec<u8>| {
        let put = http.put(at).body(bytes).send().await;
        put.is_ok_and(|answer| answer.status().is_success())
    };
    let addresses = async |one: &InParts<'_>, parts: &[usize]| {
        let at = format!("/api/files/{}/addresses", one.id);
        let all = ann.post(&at, json!({"parts": parts})).await.ok();
        let all = all.as_array().unwrap().iter();
        all.map(|one| one["url"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        begun(&ann, "big", all.len()).await.ok()["straight"],
        json!(true)
    );
    let one = InParts::begin(&ann, "big", &all).await;
    let to = addresses(&one, &[1, 2]).await;
    assert!(put(&to[0], one.part(1)).await);
    // How much he puts there nobody can say before it is there.
    assert!(put(&to[1], paper(10)).await);
    let no = one.sent().await;
    no.refused(422, "parts_missing");
    assert_eq!(no.body["about"], json!([2]));
    assert!(put(&to[1], one.part(2)).await);
    one.sent().await.ok();
    one.is_kept().await;
    assert!(!put(&to[1], one.part(2)).await);
    one.is_kept().await;

    let words = InParts::begin(&ann, "words", &[b' '; 1000]).await;
    let to = addresses(&words, &[1]).await;
    assert!(put(&to[0], words.part(1)).await);
    words.sent().await.refused(422, "file_type_not_allowed");
    words.sent().await.refused(404, "not_found");
    let gone = InParts::begin(&ann, "gone", &all).await;
    let to = addresses(&gone, &[1]).await;
    ann.delete(&format!("/api/files/{}", gone.id)).await.ok();
    assert!(!put(&to[0], gone.part(1)).await);

    let inner = app.again(shop::app(), &[("APP_FILES_BROWSER", "")]).await;
    let ann = inner.anyone();
    let ann = ann
        .signed_in("ann@example.com", roka_testing::PASSWORD)
        .await;
    let one = InParts::begin(&ann, "inner", &all).await;
    let at = format!("/api/files/{}/addresses", one.id);
    let no = ann.post(&at, json!({"parts": [1]})).await;
    no.refused(404, "not_found");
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
    let app = TestApp::start(shop::system().module(looks), &settings).await;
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
    let app = shop::app().files(|files| {
        files.largest = 100_000;
        files.loose = 100_000;
    });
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
    let read = Arc::new(Semaphore::new(0));
    let never = || {
        let read = read.clone();
        Body::from_stream(stream::once(async move {
            read.add_permits(1);
            std::future::pending::<Result<Vec<u8>, std::io::Error>>().await
        }))
    };
    let slow: Vec<_> = (0..4)
        .map(|_| {
            let (bob, body) = (bob.clone(), never());
            tokio::spawn(async move { bob.raw(Method::POST, "/api/files?name=a", body, "").await })
        })
        .collect();
    until::holds("four that are read", async || read.available_permits() == 4).await;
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
    let (asked, opens) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
    let slow = {
        let (asked, opens) = (asked.clone(), opens.clone());
        axum::Router::new().fallback(async move || {
            asked.add_permits(1);
            opens.acquire().await.unwrap().forget();
            "late"
        })
    };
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
    until::holds("ten that ask the store", async || {
        asked.available_permits() == 10
    })
    .await;
    for _ in 0..5 {
        ann.get("/api/me").await.ok();
    }
    assert!(waits.iter().all(|one| !one.is_finished()));
    opens.add_permits(10);
    for one in waits {
        assert_eq!(one.await.unwrap().0, 200);
    }
}
