#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use futures_util::{SinkExt as _, StreamExt as _};
use roka::prelude::*;
use roka_testing::{Client, TestApp, Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore, watch},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Error as Wrong, Message, client::IntoClientRequest},
};

use crate::stand_in::{NORTH, app};

async fn files(app: &TestApp, owner: &str) -> String {
    let new = json!({"owner_id": owner, "office_id": NORTH});
    let made = app.admin().await.post("/api/claims", new).await.ok();
    made["id"].as_str().unwrap().to_owned()
}

const SOON: Duration = Duration::from_secs(8);
const SHORT: Duration = Duration::from_millis(500);

struct Served {
    at: std::net::SocketAddr,
    _stop: watch::Sender<bool>,
}

async fn served(app: &TestApp) -> Served {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let (stop, stops) = watch::channel(false);
    let last = Duration::from_secs(5);
    tokio::spawn(roka::web::serve(
        listener,
        app.router(),
        stops,
        last,
        roka::web::Comes::default(),
    ));
    Served { at, _stop: stop }
}

struct Line {
    open: WebSocketStream<TcpStream>,
    kept: BTreeMap<u64, Vec<Value>>,
}

impl Line {
    async fn open(served: &Served, headers: &[(&'static str, &str)]) -> Result<Self, Value> {
        let address = format!("ws://{}/api/live", served.at);
        let mut request = address.into_client_request().unwrap();
        for (name, value) in headers {
            request.headers_mut().insert(*name, value.parse().unwrap());
        }
        let stream = TcpStream::connect(served.at).await.unwrap();
        match tokio_tungstenite::client_async(request, stream).await {
            Ok((open, _)) => Ok(Self {
                open,
                kept: BTreeMap::new(),
            }),
            Err(Wrong::Http(no)) => {
                Err(serde_json::from_slice(no.body().as_deref().unwrap_or(b"null")).unwrap())
            }
            Err(other) => panic!("{other}"),
        }
    }
    async fn of(served: &Served, who: &Client) -> Self {
        let cookie = who.cookie().unwrap();
        Self::open(served, &[("cookie", &cookie)]).await.unwrap()
    }
    async fn say(&mut self, said: Value) {
        let said = Message::Text(said.to_string().into());
        self.open.send(said).await.unwrap();
    }
    async fn hear(&mut self, one: u64, at: &str) {
        self.say(json!({"hear": one, "at": at})).await;
    }
    async fn any(&mut self, within: Duration) -> Option<Value> {
        let next = async {
            loop {
                let said = self.open.next().await?.ok()?;
                if said.is_close() {
                    return None;
                }
                if let Message::Text(said) = said
                    && !said.is_empty()
                {
                    return serde_json::from_str(&said).ok();
                }
            }
        };
        tokio::time::timeout(within, next).await.ok()?
    }
    async fn next(&mut self, one: u64, within: Duration) -> Option<Value> {
        if let Some(kept) = self.kept.get_mut(&one).filter(|kept| !kept.is_empty()) {
            return Some(kept.remove(0));
        }
        let until = tokio::time::Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            let said = self.any(left).await?;
            if said["of"] == one {
                return Some(said);
            }
            let of = said["of"].as_u64().unwrap();
            self.kept.entry(of).or_default().push(said);
        }
    }
    async fn is(&mut self, one: u64) -> Value {
        let said = self.next(one, SOON).await;
        let said = said.unwrap_or_else(|| panic!("nothing of {one}"));
        assert!(said.get("is").is_some(), "{said}");
        said["is"].clone()
    }
    async fn ends(&mut self, one: u64) -> Value {
        loop {
            let said = self.next(one, SOON).await;
            let said = said.unwrap_or_else(|| panic!("{one} does not end: {:?}", self.kept));
            if let Some(end) = said.get("end") {
                return end.clone();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_answer_on_a_line_goes_by_itself() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.person("ann").await;
    let account = ann.account().await;
    let one = files(&app, &account).await;
    let there = app.again(self::app(), &[]).await;
    let served = served(&app).await;
    let mut line = Line::of(&served, &ann).await;
    line.hear(1, "/api/me/permissions").await;
    line.hear(2, "/api/claims").await;
    line.hear(3, "/api/nowhere").await;
    line.hear(4, "/api/me").await;
    line.hear(5, "/api/files/held").await;
    assert_eq!(line.ends(3).await["code"], "not_found");
    assert_eq!(line.ends(4).await["code"], "not_live");
    assert_eq!(line.ends(5).await["code"], "not_allowed");
    let all = |said: &Value| said["data"].as_array().unwrap().len();
    assert_eq!(all(&line.is(2).await), 1);
    line.is(1).await;
    files(&there, &account).await;
    assert_eq!(all(&line.is(2).await), 2);
    line.say(json!({"leave": 2})).await;
    line.hear(6, &format!("/api/present?at=claim:{one}")).await;
    assert_eq!(line.is(6).await["data"], json!([]));
    files(&app, &account).await;
    assert!(line.next(2, SHORT).await.is_none(), "it was left");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_he_has_is_not_sent_again_and_what_came_since_is() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.person("ann").await;
    let account = ann.account().await;
    let served = served(&app).await;
    let had = ann.get("/api/me/permissions").await;
    let print = had.headers["etag"]
        .to_str()
        .unwrap()
        .trim_matches('"')
        .to_owned();
    let mut line = Line::of(&served, &ann).await;
    let hear = |one| json!({"hear": one, "at": "/api/me/permissions", "has": print});
    line.say(hear(1)).await;
    assert!(line.next(1, SHORT).await.is_none(), "he has it");
    app.grant(&account, "auditor", Some(("office", NORTH)))
        .await;
    let told = line.next(1, SOON).await.unwrap();
    assert_ne!(told["print"], *print);
    line.say(hear(2)).await;
    assert_eq!(line.is(2).await, told["is"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_answer_keeps_no_other_waiting() {
    static LET_GO: Notify = Notify::const_new();
    async fn slow(db: Reader) -> Result<Json<bool>> {
        LET_GO.notified().await;
        Ok(Json(db.caller().account.is_some()))
    }
    async fn quick(db: Reader) -> Result<Json<bool>> {
        Ok(Json(db.caller().account.is_some()))
    }
    let module = Module::new("times").routes([
        get("/slow", SIGNED_IN, slow).live(),
        get("/quick", SIGNED_IN, quick).live(),
    ]);
    let app = TestApp::start(App::new("times", "0.1.0").module(module), &[]).await;
    let ann = app.person("ann").await;
    let served = served(&app).await;
    let mut line = Line::of(&served, &ann).await;
    line.hear(1, "/slow").await;
    line.hear(2, "/quick").await;
    assert_eq!(line.any(SOON).await.unwrap()["of"], 2);
    LET_GO.notify_one();
    assert_eq!(line.is(1).await, json!(true));
    for one in 3..=42 {
        line.hear(one, "/quick").await;
    }
    assert_eq!(line.ends(1).await["code"], "too_many_live");
    assert_eq!(line.is(42).await, json!(true));
    let short = Duration::from_millis(300);
    assert!(line.next(4, SOON).await.unwrap().get("is").is_some());
    assert!(line.next(4, short).await.is_none(), "it goes on");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_refused_for_want_of_room_is_asked_again_by_the_line() {
    static HELD: Notify = Notify::const_new();
    static LET_GO: Notify = Notify::const_new();
    async fn holds(_: Reader) -> Result<Json<bool>> {
        HELD.notify_one();
        LET_GO.notified().await;
        Ok(Json(true))
    }
    async fn quick(_: Reader) -> Result<Json<bool>> {
        Ok(Json(true))
    }
    let module = Module::new("times").routes([
        get("/holds", PUBLIC, holds),
        get("/quick", PUBLIC, quick).live(),
    ]);
    let one_place = [("APP_MAX_REQUESTS", "1")];
    let app = TestApp::start(App::new("times", "0.1.0").module(module), &one_place).await;
    let served = served(&app).await;
    let mut line = Line::open(&served, &[]).await.unwrap();
    let holds = || {
        let other = app.anyone();
        tokio::spawn(async move { other.get("/holds").await.ok() })
    };
    let held = holds();
    HELD.notified().await;
    line.hear(1, "/quick").await;
    let short = Duration::from_millis(500);
    assert!(line.next(1, short).await.is_none(), "it is asked again");
    LET_GO.notify_one();
    assert_eq!(held.await.unwrap(), json!(true));
    assert_eq!(line.is(1).await, json!(true));
    let held = holds();
    HELD.notified().await;
    line.hear(2, "/quick").await;
    assert_eq!(line.ends(2).await["code"], "busy");
    LET_GO.notify_one();
    held.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_worked_out_anew_for_pages_and_who_asks_take_no_place_from_each_other() {
    static TIMES: AtomicUsize = AtomicUsize::new(0);
    static BEGUN: Semaphore = Semaphore::const_new(0);
    static MAY_END: Semaphore = Semaphore::const_new(1);
    static HELD: Notify = Notify::const_new();
    static LET_GO: Notify = Notify::const_new();
    async fn rung(db: Reader) -> Result<Json<usize>> {
        db.watch("bell");
        let nth = TIMES.fetch_add(1, Ordering::SeqCst) + 1;
        BEGUN.add_permits(1);
        MAY_END.acquire().await.unwrap().forget();
        Ok(Json(nth))
    }
    async fn holds(_: Reader) -> Result<Json<bool>> {
        HELD.notify_one();
        LET_GO.notified().await;
        Ok(Json(true))
    }
    async fn quick(_: Reader) -> Result<Json<bool>> {
        Ok(Json(true))
    }
    let module = Module::new("times").topics(&["bell"]).routes([
        get("/rung", PUBLIC, rung).live(),
        get("/holds", PUBLIC, holds),
        get("/quick", PUBLIC, quick),
    ]);
    let one_place = [("APP_MAX_REQUESTS", "1")];
    let app = TestApp::start(App::new("times", "0.1.0").module(module), &one_place).await;
    let rings = || app.context().events.tell([Topic::new("bell")]);
    let mut page = app.anyone().live("/rung").await;
    assert_eq!(page.next(SOON).await.unwrap(), 1);
    rings();
    BEGUN.acquire_many(2).await.unwrap().forget();
    assert_eq!(app.anyone().get("/quick").await.ok(), json!(true));
    MAY_END.add_permits(2);
    assert_eq!(page.next(SOON).await.unwrap(), 2);
    let other = app.anyone();
    let held = tokio::spawn(async move { other.get("/holds").await.ok() });
    HELD.notified().await;
    rings();
    assert_eq!(page.next(SOON).await.unwrap(), 3);
    LET_GO.notify_one();
    held.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_is_full_takes_no_more_until_one_is_left() {
    async fn slow(_: Reader) -> Result<Json<bool>> {
        std::future::pending().await
    }
    let module = Module::new("times").routes([get("/slow", PUBLIC, slow).live()]);
    let app = TestApp::start(App::new("times", "0.1.0").module(module), &[]).await;
    let served = served(&app).await;
    let mut line = Line::open(&served, &[]).await.unwrap();
    for one in 1..=201 {
        line.hear(one, "/slow").await;
    }
    let no = line.ends(201).await;
    assert_eq!(
        (&no["status"], &no["code"]),
        (&json!(429), &json!("line_full"))
    );
    line.say(json!({"leave": 1})).await;
    line.hear(202, "/nowhere").await;
    assert_eq!(line.ends(202).await["code"], "not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_gives_nobody_what_he_may_not_see() {
    let app = TestApp::start(app(), &[("APP_CORS_ORIGINS", "https://shop.example.com")]).await;
    let served = served(&app).await;
    let ann = app.person("ann").await;
    let account = ann.account().await;
    let cookie = ann.cookie().unwrap();
    let mut nobody = Line::open(&served, &[]).await.unwrap();
    nobody.hear(1, "/api/me/permissions").await;
    assert_eq!(nobody.ends(1).await["code"], "not_signed_in");
    for from in [
        ("origin", "https://evil.example.com"),
        ("sec-fetch-site", "cross-site"),
    ] {
        let no = Line::open(&served, &[("cookie", &cookie), from]).await;
        assert_eq!(no.err().unwrap()["code"], "cross_site");
    }
    let listed = [("cookie", &*cookie), ("origin", "https://shop.example.com")];
    let mut listed = Line::open(&served, &listed).await.unwrap();
    listed.hear(1, "/api/me/permissions").await;
    assert_eq!(listed.ends(1).await["code"], "not_signed_in");
    let body = json!({"login": "ann", "password": roka_testing::PASSWORD, "device": "hers"});
    let token = app.anyone().post("/api/auth/login", body).await.ok();
    let shows = json!({"authorization": format!("Bearer {}", token["token"].as_str().unwrap()), "cookie": cookie});
    listed
        .say(json!({"hear": 2, "at": "/api/me/permissions", "headers": shows}))
        .await;
    listed.is(2).await;
    app.grant(&account, "auditor", Some(("office", NORTH)))
        .await;
    let mut line = Line::of(&served, &ann).await;
    line.hear(1, "/api/me/permissions").await;
    line.hear(2, "/api/claims").await;
    let before = line.is(1).await;
    line.is(2).await;
    app.revoke(&account, "auditor").await;
    assert_ne!(line.is(1).await, before);
    ann.post("/api/auth/logout", json!({})).await.ok();
    for one in [1, 2] {
        assert_eq!(line.ends(one).await["code"], "not_signed_in");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_ends_as_the_program_stops() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.person("ann").await;
    let served = served(&app).await;
    let mut line = Line::of(&served, &ann).await;
    line.hear(1, "/api/me/permissions").await;
    line.is(1).await;
    app.program.server.drain();
    let begun = tokio::time::Instant::now();
    assert!(line.any(SOON).await.is_none());
    assert!(begun.elapsed() < Duration::from_secs(2));
    let no = Line::open(&served, &[]).await;
    assert_eq!(no.err().unwrap()["code"], "not_ready");
}
