//! What people send is looked at for viruses where a ClamAV is set (APP_FILES_CLAMAV), and nobody has it before: with one that stands
//! in for it here and says what the test wants, and by hand with a real one.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    pin::pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use roka::prelude::*;
use roka_testing::{Answer, Client, Method, SignedDuration, TestApp, Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::{kept::parcels, picture::PIXEL, shop::open_store};

/// How the one that stands in for ClamAV is at the moment, and what came to it.
struct Scanner {
    /// It lets in nobody.
    away: bool,
    /// It answers `OK` for what it did not look at.
    silent: bool,
    /// It takes so long for a file.
    takes: Duration,
    /// It breaks off at every file but those it is tried with.
    breaks: bool,
    /// What it says of every file but those: none, by what is in it.
    says: Option<&'static str>,
    signatures: &'static str,
    /// The largest piece that came, and what came of each file.
    piece: usize,
    came: Vec<usize>,
}

#[derive(Clone)]
struct StandIn {
    at: String,
    is: Arc<Mutex<Scanner>>,
}

impl StandIn {
    async fn start() -> Self {
        let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("tcp://{}", door.local_addr().unwrap());
        let is = Arc::new(Mutex::new(Scanner {
            away: false,
            silent: false,
            takes: Duration::ZERO,
            breaks: false,
            says: None,
            signatures: "Sun Jan  3 10:00:00 2027",
            piece: 0,
            came: Vec::new(),
        }));
        let all = is.clone();
        tokio::spawn(async move {
            while let Ok((there, _)) = door.accept().await {
                if !all.lock().unwrap().away {
                    tokio::spawn(answers(there, all.clone()));
                }
            }
        });
        Self { at, is }
    }
    fn is(&self, change: impl FnOnce(&mut Scanner)) {
        change(&mut self.is.lock().unwrap());
    }
    fn came(&self) -> usize {
        self.is.lock().unwrap().came.len()
    }
}

async fn answers(mut there: TcpStream, is: Arc<Mutex<Scanner>>) -> std::io::Result<()> {
    let mut asked = Vec::new();
    loop {
        let byte = there.read_u8().await?;
        if byte == 0 {
            break;
        }
        asked.push(byte);
    }
    if asked == b"zVERSION" {
        let said = format!("ClamAV 1.4.7/27500/{}\0", is.lock().unwrap().signatures);
        return there.write_all(said.as_bytes()).await;
    }
    let mut all = Vec::new();
    loop {
        let long = there.read_u32().await? as usize;
        if long == 0 {
            break;
        }
        let mut piece = vec![0; long];
        there.read_exact(&mut piece).await?;
        {
            let mut is = is.lock().unwrap();
            is.piece = is.piece.max(long);
        }
        all.extend(piece);
    }
    let has = |word: &[u8]| all.windows(word.len()).any(|some| some == word);
    let (tried_with, nested) = (all.starts_with(b"X5O!P%"), all.starts_with(b"\x1f\x8b"));
    let said = if tried_with {
        "Win.Test.EICAR_HDB-1 FOUND"
    } else if nested {
        if is.lock().unwrap().silent {
            "OK"
        } else {
            "Heuristics.Limits.Exceeded.MaxRecursion FOUND"
        }
    } else {
        let (breaks, says, takes) = {
            let mut is = is.lock().unwrap();
            is.came.push(all.len());
            (is.breaks, is.says, is.takes)
        };
        tokio::time::sleep(takes).await;
        match says {
            _ if breaks => return Ok(()),
            Some(says) => says,
            None if has(b"a virus") => "Own.Virus FOUND",
            None if has(b"locked") => "Heuristics.Encrypted.PDF FOUND",
            None => "OK",
        }
    };
    there
        .write_all(format!("stream: {said}\0").as_bytes())
        .await
}

fn paper(says: &str) -> Vec<u8> {
    format!("%PDF-1.7\n{says}\n%%EOF\n").into_bytes()
}

async fn shop_with(scanner: &StandIn) -> TestApp {
    let set = [
        ("APP_REGISTRATION", "open"),
        ("APP_FILES_CLAMAV", scanner.at.as_str()),
    ];
    TestApp::start(shop::app(), &set).await
}

/// Asks while the tasks are done, as in a running system.
async fn meanwhile(app: &TestApp, asks: impl Future<Output = Answer>) -> Answer {
    let mut asks = pin!(asks);
    loop {
        tokio::select! {
            answer = &mut asks => return answer,
            () = tokio::time::sleep(Duration::from_millis(30)) => {
                app.work().await;
            }
        }
    }
}

async fn sends(app: &TestApp, who: &Client, bytes: Vec<u8>) -> Answer {
    meanwhile(app, who.upload("terms.pdf", bytes)).await
}

/// Sent, and nobody has looked at it.
async fn waiting(scanner: &StandIn, who: &Client, bytes: Vec<u8>) -> String {
    scanner.is(|it| it.away = true);
    let file = who.upload("terms.pdf", bytes).await.ok();
    scanner.is(|it| it.away = false);
    assert_eq!(file["held"], json!({"is": "checking"}), "{file}");
    id_of(&file)
}

fn id_of(file: &Value) -> String {
    file["id"].as_str().unwrap().to_owned()
}
fn at(id: &str) -> String {
    format!("/api/files/{id}")
}

async fn minutes(app: &TestApp, n: i64) {
    app.later(SignedDuration::from_mins(n));
    app.rounds().await;
    app.work().await;
}
async fn days(app: &TestApp, n: i64) {
    minutes(app, 24 * 60 * n).await;
}

async fn held(app: &TestApp, is: &str) -> Vec<Value> {
    let path = format!("/api/files/held?state={is}");
    let all = app.admin().await.get(&path).await.ok();
    all["data"].as_array().unwrap().clone()
}

async fn told(who: &Client) -> Vec<String> {
    let inbox = who.get("/api/me/notices").await.ok();
    let all = inbox["data"].as_array().unwrap().iter();
    let ours = all.filter(|one| one["kind"].as_str().unwrap().starts_with("roka.files."));
    ours.map(ToString::to_string).collect()
}

/// Where nothing is set nothing is asked for it: to send one and to have one costs what it did before there was any of this.
#[tokio::test]
async fn nothing_is_asked_where_no_scanner_is_set() {
    let app = crate::shop::shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let mut costs = Vec::new();
    for _ in 0..2 {
        app.hears(&app).await;
        let before = app.trips();
        let file = ann.upload("terms.pdf", paper("a virus")).await.ok();
        let sent = app.trips() - before;
        assert_eq!(file.get("held"), None);
        app.hears(&app).await;
        let before = app.trips();
        assert_eq!(ann.bytes(&at(&id_of(&file))).await.0, 200);
        costs.push((sent, app.trips() - before));
    }
    // To send: who sends it, what he has that no record has, its row with the audit and the commit, that it is whole. To have: who asks, and the row.
    assert_eq!(costs[1], (4, 2), "{costs:?}");
    app.later(SignedDuration::from_mins(2));
    app.rounds().await;
    app.work().await;
    let none = "SELECT (SELECT count(*) FROM roka_files.look) + (SELECT count(*) FROM roka_tasks.task WHERE name = 'files.check') + (SELECT count(*) FROM roka_files.scanner WHERE looked_at IS NOT NULL)";
    assert_eq!(app.sql::<i64>(none, &[]).await, [0]);
    let rounds = app.admin().await.get("/api/rounds").await.ok();
    assert!(!rounds.to_string().contains("files.checks"), "{rounds}");
}

#[tokio::test]
async fn one_that_passes_is_had_at_once_and_one_with_a_virus_is_refused() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    app.admin().await;
    let ann = app.sign_up("ann@example.com").await;
    let good = sends(&app, &ann, paper("all is well")).await.ok();
    assert_eq!(good.get("held"), None, "{good}");
    assert_eq!(ann.bytes(&at(&id_of(&good))).await.0, 200);
    let kept = || std::fs::read_dir(app.files()).unwrap().count();
    let before = kept();
    let no = sends(&app, &ann, paper("a virus")).await;
    no.refused(422, "file_has_virus");
    assert_eq!(no.body["reason"], "Own.Virus", "{no:?}");
    assert_eq!(kept(), before);
    let line = "SELECT detail->>'name' || ' ' || (detail->>'virus') FROM roka.audit WHERE action = 'files.send' AND outcome = 'refused'";
    assert_eq!(
        app.sql::<String>(line, &[]).await,
        ["termspdf.png Own.Virus"]
    );
    // He saw it himself; those who look after files hear of it.
    assert!(told(&ann).await.is_empty());
    let to_admin = told(app.admin().await).await;
    assert_eq!(to_admin.len(), 1, "{to_admin:?}");
    assert!(to_admin[0].contains("Own.Virus"), "{to_admin:?}");
    // Within an hour of the first no other is told of what he sends.
    sends(&app, &ann, paper("a virus"))
        .await
        .refused(422, "file_has_virus");
    assert_eq!(told(app.admin().await).await.len(), 1);
}

/// Who does not wait for it any more hears of it all the same, and so does the history of what it was put on.
#[tokio::test]
async fn one_found_afterwards_is_taken_from_the_record_it_is_on() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let (ann, store, _) = open_store(&app, "ann@example.com", 1).await;
    scanner.is(|it| it.takes = Duration::from_secs(4));
    let slow = async {
        let sent = ann.upload("a.png", PIXEL.to_vec()).await.ok();
        assert_eq!(sent["held"], json!({"is": "checking"}), "{sent}");
        let photo = id_of(&sent);
        ann.get(&at(&photo))
            .await
            .refused(409, "file_not_checked_yet");
        let product = json!({"name": "Tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true, "photo_id": photo});
        let to = format!("/api/stores/{store}/products");
        let product = ann.post(&to, product).await.ok();
        (photo, id_of(&product))
    };
    scanner.is(|it| it.says = Some("Own.Late FOUND"));
    let looks = async {
        while scanner.came() == 0 {
            tokio::time::sleep(Duration::from_millis(30)).await;
            app.work().await;
        }
    };
    let ((photo, product), ()) = tokio::join!(slow, looks);
    ann.get(&at(&photo)).await.refused(409, "file_has_virus");
    ann.get(&format!("{}?small", at(&photo)))
        .await
        .refused(409, "file_has_virus");
    let known = ann.get(&format!("{}/known", at(&photo))).await.ok();
    assert_eq!(known["held"], json!({"is": "virus", "what": "Own.Late"}));
    let history = "SELECT kind || ' ' || record_id FROM roka.audit WHERE action = 'files.virus_found' AND op = 'update'";
    let history = app.sql::<String>(history, &[]).await;
    assert_eq!(history, [format!("product {product}")]);
    let to_ann = told(&ann).await;
    assert!(
        to_ann.len() == 1 && to_ann[0].contains("Own.Late"),
        "{to_ann:?}"
    );
    // Another cannot be made with it.
    let again = json!({"name": "Tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true, "photo_id": photo});
    let no = ann
        .post(&format!("/api/stores/{store}/products"), again)
        .await;
    no.refused(422, "file_unknown");
    let seen = &held(&app, "virus").await[0];
    assert_eq!(
        (&seen["kind"], &seen["record_id"], &seen["what"]),
        (&json!("product"), &json!(product), &json!("Own.Late"))
    );
    // What is in it goes after some days; that it was there stays.
    days(&app, 31).await;
    assert!(!app.files().join(&photo).exists());
    ann.get(&at(&photo)).await.refused(409, "file_has_virus");
    assert!(held(&app, "virus").await.is_empty());
}

#[tokio::test]
async fn one_known_to_have_a_virus_is_put_on_nothing() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let (ann, store, _) = open_store(&app, "ann@example.com", 1).await;
    let file = waiting(&scanner, &ann, paper("a virus")).await;
    minutes(&app, 2).await;
    let product = json!({"name": "Tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true, "photo_id": file});
    let no = ann
        .post(&format!("/api/stores/{store}/products"), product)
        .await;
    no.refused(422, "file_has_virus");
}

#[tokio::test]
async fn one_sent_in_parts_is_looked_at_as_any_other() {
    const PART: usize = 8 << 20;
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let ann = app.sign_up("ann@example.com").await;
    for (last, passes) in [("all is well", true), ("a virus", false)] {
        let mut all = paper("begins");
        all.resize(PART * 2, b'x');
        all.extend(last.bytes());
        let asked = json!({"name": "big.pdf", "size": all.len(), "mark": last});
        let begun = ann.post("/api/files/unfinished", asked).await.ok();
        let id = id_of(&begun);
        for (n, part) in all.chunks(PART).enumerate() {
            let to = format!("{}/parts/{}", at(&id), n + 1);
            let body = roka_testing::Body::from(part.to_vec());
            let put = ann.raw(Method::PUT, &to, body, "").await.0;
            assert_eq!(put.status, 204, "{put:?}");
        }
        let sent = format!("{}/sent", at(&id));
        let sent = meanwhile(&app, ann.post(&sent, json!({}))).await;
        if passes {
            assert_eq!(sent.ok().get("held"), None);
            assert_eq!(ann.bytes(&at(&id)).await.0, 200);
        } else {
            sent.refused(422, "file_has_virus");
            assert!(!app.files().join(&id).exists());
        }
    }
    let (piece, came) = {
        let is = scanner.is.lock().unwrap();
        (is.piece, is.came.clone())
    };
    assert_eq!(came.len(), 2);
    assert!(piece <= 1 << 20, "{piece} bytes were in memory at once");
}

/// However many wait: three small ones at once, and one large one.
#[tokio::test]
async fn only_so_many_are_looked_at_at_once() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let ann = app.sign_up("ann@example.com").await;
    // Known to be away: nobody waits for it, and all of them do.
    scanner.is(|it| it.away = true);
    minutes(&app, 1).await;
    let mut large = paper("large");
    large.resize(15 << 20, b'x');
    let small = (0..12).map(|_| paper("small"));
    for bytes in small.chain([large.clone(), large]) {
        ann.upload("terms.pdf", bytes).await.ok();
    }
    scanner.is(|it| it.away = false);
    app.later(SignedDuration::from_mins(1));
    app.rounds().await;
    let under_way = "SELECT count(*) FILTER (WHERE key LIKE 'small %') * 10 + count(*) FILTER (WHERE key LIKE 'large %') FROM roka_tasks.task WHERE name = 'files.check'";
    let many = app.sql::<i64>(under_way, &[]).await[0];
    assert_eq!(many, 31);
    app.work().await;
    assert_eq!(scanner.came(), 14);
    assert!(held(&app, "checking").await.is_empty());
}

/// Nobody waits where it is known to be away, people are told once, and it goes on by itself.
#[tokio::test]
async fn where_the_scanner_is_away_what_is_sent_waits_for_it() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    app.admin().await;
    let ann = app.sign_up("ann@example.com").await;
    scanner.is(|it| it.away = true);
    minutes(&app, 1).await;
    let began = std::time::Instant::now();
    let sent = ann.upload("terms.pdf", paper("all is well")).await.ok();
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(sent["held"], json!({"is": "checking"}));
    let no = ann.get(&at(&id_of(&sent))).await;
    no.refused(409, "file_not_checked_yet");
    assert_eq!(no.headers["retry-after"], "5");
    for _ in 0..12 {
        minutes(&app, 1).await;
    }
    let to_admin = told(app.admin().await).await;
    assert!(
        to_admin.len() == 1 && to_admin[0].contains("does not answer"),
        "{to_admin:?}"
    );
    let stands = app.admin().await.get("/api/files/checking").await.ok();
    assert_eq!(
        (&stands["is_set"], &stands["wrong"], &stands["checking"]),
        (&json!(true), &json!("away"), &json!(1))
    );
    scanner.is(|it| it.away = false);
    minutes(&app, 1).await;
    assert_eq!(ann.bytes(&at(&id_of(&sent))).await.0, 200);
    let stands = app.admin().await.get("/api/files/checking").await.ok();
    assert_eq!(
        (&stands["wrong"], &stands["checking"], &stands["version"]),
        (&Value::Null, &json!(0), &json!("ClamAV 1.4.7"))
    );
}

/// One that says of what it did not look at that all is well does not count, and neither do old signatures go unsaid.
#[tokio::test]
async fn a_scanner_that_is_not_set_up_right_does_not_count() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    app.admin().await;
    let ann = app.sign_up("ann@example.com").await;
    scanner.is(|it| it.silent = true);
    minutes(&app, 1).await;
    let sent = ann.upload("terms.pdf", paper("all is well")).await.ok();
    for _ in 0..12 {
        minutes(&app, 1).await;
    }
    ann.get(&at(&id_of(&sent)))
        .await
        .refused(409, "file_not_checked_yet");
    let to_admin = told(app.admin().await).await;
    assert!(
        to_admin.len() == 1 && to_admin[0].contains("AlertExceedsMax yes"),
        "{to_admin:?}"
    );
    let mut said = Vec::new();
    let tried = roka::files::prove_clamav(&scanner.at, 1 << 20, |line| said.push(line.to_owned()));
    assert!(tried.await.is_err());
    let wrong: Vec<_> = said.iter().filter(|line| line.starts_with("--")).collect();
    assert!(
        wrong.len() == 1 && wrong[0].contains("AlertExceedsMax yes"),
        "{said:?}"
    );
    scanner.is(|it| {
        it.silent = false;
        it.signatures = "Fri Dec 25 08:00:00 2026";
    });
    for _ in 0..3 {
        minutes(&app, 1).await;
    }
    assert_eq!(ann.bytes(&at(&id_of(&sent))).await.0, 200);
    let to_admin = told(app.admin().await).await;
    assert!(
        to_admin.len() == 2 && to_admin.iter().any(|one| one.contains("for 10 days")),
        "{to_admin:?}"
    );
    let tried = roka::files::prove_clamav(&scanner.at, 1 << 20, |_| {});
    tried.await.unwrap();
}

/// What cannot be looked at waits for a person, who says why he lets it through, has it looked at again or takes it away.
#[tokio::test]
async fn what_cannot_be_looked_at_is_for_a_person_to_say() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let ann = app.sign_up("ann@example.com").await;
    let admin = app.admin().await;
    let locked = sends(&app, &ann, paper("locked")).await.ok();
    let encrypted = json!({"is": "not_checked", "what": "encrypted"});
    assert_eq!(locked["held"], encrypted, "{locked}");
    let locked = id_of(&locked);
    ann.get(&at(&locked)).await.refused(409, "file_not_checked");
    scanner.is(|it| it.breaks = true);
    let broke = id_of(&ann.upload("terms.pdf", paper("breaks")).await.ok());
    app.work().await;
    for _ in 0..3 {
        minutes(&app, 6).await;
    }
    scanner.is(|it| it.breaks = false);
    assert_eq!(scanner.came(), 4);
    let all = held(&app, "not_checked").await;
    let what: Vec<_> = all
        .iter()
        .map(|one| one["what"].as_str().unwrap())
        .collect();
    assert_eq!(what, ["scanner_broke", "encrypted"], "{all:?}");
    let every = admin.get("/api/files/held").await.ok();
    assert_eq!(every["data"], json!(all));
    let first = admin.get("/api/files/held?limit=1").await.ok();
    let next = first["next_cursor"].as_str().unwrap();
    let rest = format!("/api/files/held?limit=1&cursor={next}");
    let rest = admin.get(&rest).await.ok();
    assert_eq!([&first["data"][0], &rest["data"][0]], [&all[0], &all[1]]);
    assert!(rest["next_cursor"].is_null(), "{rest}");
    // Nobody else says anything of it.
    let chosen = |ids: &[&str]| json!({"files": ids, "why": "He called, it is his contract"});
    let give = "/api/files/held/give";
    ann.post(give, chosen(&[&locked]))
        .await
        .refused(403, "not_allowed");
    ann.get("/api/files/held?state=virus")
        .await
        .refused(403, "not_allowed");
    admin.post(give, chosen(&[&locked])).await.ok();
    assert_eq!(ann.bytes(&at(&locked)).await.0, 200);
    admin
        .post(give, chosen(&[&locked]))
        .await
        .refused(422, "file_not_held");
    let line =
        "SELECT detail->>'why' FROM roka.audit WHERE action = 'files.give' AND outcome = 'done'";
    let why = app.sql::<String>(line, &[]).await;
    assert_eq!(why, ["He called, it is his contract"]);
    // All of them once more: the scanner is well again.
    let again = "/api/files/held/check-again";
    admin
        .post(again, json!({"why": "It is well again"}))
        .await
        .ok();
    app.work().await;
    assert_eq!(ann.bytes(&at(&broke)).await.0, 200);
    // One that was let through too.
    admin.post(again, chosen(&[&locked])).await.ok();
    app.work().await;
    ann.get(&at(&locked)).await.refused(409, "file_not_checked");
    let take = "/api/files/held/take-away";
    admin.post(take, chosen(&[&locked])).await.ok();
    assert!(!app.files().join(&locked).exists());
    let known = ann.get(&format!("{}/known", at(&locked))).await.ok();
    assert!(known["held"]["gone_at"].is_string(), "{known}");
    admin
        .post(give, chosen(&[&locked]))
        .await
        .refused(422, "file_not_held");
}

#[tokio::test]
async fn what_cannot_be_looked_at_is_given_where_a_setting_says_so() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    let ann = app.sign_up("ann@example.com").await;
    let locked = id_of(&sends(&app, &ann, paper("locked")).await.ok());
    ann.get(&at(&locked)).await.refused(409, "file_not_checked");
    let set = "/api/settings/files.give_unchecked";
    let admin = app.admin().await;
    admin.put(set, json!({"value": true})).await.ok();
    app.hears(&app).await;
    assert_eq!(ann.bytes(&at(&locked)).await.0, 200);
}

/// A virus that nobody knew yet as it came is found some days later, by newer signatures.
#[tokio::test]
async fn one_that_passed_is_looked_at_once_more_with_newer_signatures() {
    let scanner = StandIn::start().await;
    let app = shop_with(&scanner).await;
    app.admin().await;
    let (ann, store, _) = open_store(&app, "ann@example.com", 1).await;
    app.rounds().await;
    let file = id_of(&sends(&app, &ann, PIXEL.to_vec()).await.ok());
    let product = json!({"name": "Tea", "price": {"amount": 900, "currency": "EUR"}, "stock": 3, "published": true, "photo_id": file});
    ann.post(&format!("/api/stores/{store}/products"), product)
        .await
        .ok();
    assert_eq!(scanner.came(), 1);
    // The same signatures a day later: there is nothing to look for.
    days(&app, 1).await;
    assert_eq!(scanner.came(), 1);
    scanner.is(|it| {
        it.signatures = "Tue Jan  5 10:00:00 2027";
        it.says = Some("Own.New FOUND");
    });
    days(&app, 1).await;
    assert_eq!(scanner.came(), 2);
    ann.get(&at(&file)).await.refused(409, "file_has_virus");
    let to_ann = told(&ann).await;
    assert!(
        to_ann.len() == 1 && to_ann[0].contains("could be opened from"),
        "{to_ann:?}"
    );
}

/// What was there before a scanner was set can be had until it is looked at; what was found before stays so where none is set any more.
#[tokio::test]
async fn what_was_there_before_is_looked_at_too_and_what_was_found_stays() {
    let app = crate::shop::shop().await;
    let ann = app.sign_up("ann@example.com").await;
    let bad = id_of(&ann.upload("bad.pdf", paper("a virus")).await.ok());
    let good = id_of(&ann.upload("good.pdf", paper("all is well")).await.ok());
    let scanner = StandIn::start().await;
    let set = [("APP_FILES_CLAMAV", scanner.at.as_str())];
    let with = app.again(shop::app(), &set).await;
    let ann = |app: &TestApp| {
        app.anyone()
            .signed_in("ann@example.com", roka_testing::PASSWORD)
    };
    let hers = ann(&with).await;
    assert_eq!(hers.bytes(&at(&bad)).await.0, 200);
    for _ in 0..3 {
        minutes(&with, 1).await;
    }
    hers.get(&at(&bad)).await.refused(409, "file_has_virus");
    assert_eq!(hers.bytes(&at(&good)).await.0, 200);
    assert_eq!(scanner.came(), 2);
    let waits = waiting(&scanner, &hers, paper("nobody looked")).await;
    let without = app.again(shop::app(), &[]).await;
    let hers = ann(&without).await;
    hers.get(&at(&bad)).await.refused(409, "file_has_virus");
    assert_eq!(hers.bytes(&at(&waits)).await.0, 200);
    let again = json!({"files": [bad], "why": "Is it?"});
    let admin = without.admin().await;
    let no = admin.post("/api/files/held/check-again", again).await;
    no.refused(422, "scanner_not_set");
}

/// A letter waits for what it takes along, which is no try; with one nobody has it stops for a person.
#[tokio::test]
async fn a_letter_waits_until_what_it_takes_along_has_passed() {
    let scanner = StandIn::start().await;
    let set = [("APP_FILES_CLAMAV", scanner.at.as_str())];
    let app = TestApp::start(parcels(), &set).await;
    let ann = app.person("ann").await;
    let db = app.owner_connection().await;
    let mut letters = Vec::new();
    for says in ["all is well", "locked"] {
        let file: uuid::Uuid = waiting(&scanner, &ann, paper(says)).await.parse().unwrap();
        let record = uuid::Uuid::new_v4();
        let sql = "INSERT INTO through.consignment VALUES ($1, 'crates')";
        db.execute(sql, &[&record]).await.unwrap();
        let sql = "UPDATE roka_files.file SET kind = 'consignment', record_id = $2 WHERE id = $1";
        db.execute(sql, &[&file, &record]).await.unwrap();
        letters.push(format!("/api/consignments/{record}/letter"));
    }
    scanner.is(|it| it.away = true);
    app.mails();
    for letter in &letters {
        let to = json!({"to": "bob@example.com", "note": 1});
        ann.post(letter, to).await.ok();
    }
    app.work().await;
    let tried = "SELECT max(tries)::bigint FROM roka_tasks.task WHERE name = 'mail'";
    assert_eq!(app.sql::<i64>(tried, &[]).await, [0]);
    assert!(app.mails().is_empty());
    scanner.is(|it| it.away = false);
    for _ in 0..12 {
        minutes(&app, 1).await;
    }
    let his = app
        .mails()
        .into_iter()
        .filter(|m| m.to == "bob@example.com");
    assert_eq!(his.count(), 1);
    let why = "SELECT failed FROM roka_tasks.task WHERE name = 'mail' AND failed IS NOT NULL";
    let why = app.sql::<String>(why, &[]).await;
    assert!(
        why.len() == 1 && why[0].contains("mail_file_held"),
        "{why:?}"
    );
}

/// What the system makes is nobody's to look at; what it fetched from elsewhere is.
#[tokio::test]
async fn what_the_system_fetched_is_looked_at_and_what_it_made_is_not() {
    let scanner = StandIn::start().await;
    let set = [("APP_FILES_CLAMAV", scanner.at.as_str())];
    let app = TestApp::start(parcels(), &set).await;
    let ann = app.person("ann").await;
    let by: Id<Account> = ann.account().await.parse().unwrap();
    let bytes = || roka::files::whole(paper("a virus"));
    let cx = app.context();
    let made = roka::files::keep(cx, by, "a.pdf", "application/pdf", bytes()).await;
    assert_eq!(made.unwrap().held, None);
    let came = roka::files::fetched(cx, by, "b.pdf", "application/pdf", bytes()).await;
    let came = came.unwrap();
    assert!(came.held.is_some());
    minutes(&app, 1).await;
    assert_eq!(scanner.came(), 1);
    let no = roka::files::read(cx, came.id).await.err().unwrap();
    assert!(format!("{no:?}").contains("file_held"), "{no:?}");
}

/// Against a real one, set up as the guide says, with the signature `44d88612fea8a8f36de82e1278abb02f:68:Own.Tried` in an .hdb and one of the test's own virus in an .ndb.
#[tokio::test]
#[ignore = "needs a ClamAV: APP_TEST_CLAMAV"]
async fn a_real_one_finds_what_it_is_tried_with() {
    let at_it = std::env::var("APP_TEST_CLAMAV").unwrap();
    let mut said = Vec::new();
    let tried = roka::files::prove_clamav(&at_it, 100 << 20, |line| said.push(line.to_owned()));
    let went = tried.await;
    // It has no signatures but the one, and none of a day.
    let wrong = said.iter().filter(|line| line.starts_with("--")).count();
    assert!(went.is_err() && wrong == 1 && said.len() == 5, "{said:#?}");
    let set = [
        ("APP_REGISTRATION", "open"),
        ("APP_FILES_CLAMAV", at_it.as_str()),
    ];
    let app = TestApp::start(shop::app(), &set).await;
    let ann = app.sign_up("ann@example.com").await;
    let good = sends(&app, &ann, paper("all is well")).await.ok();
    assert_eq!(good.get("held"), None, "{good}");
    let mut long = paper("a virus of our own");
    long.resize(12 << 20, b'x');
    let no = sends(&app, &ann, long).await;
    no.refused(422, "file_has_virus");
}
