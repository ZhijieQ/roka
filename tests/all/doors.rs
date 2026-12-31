#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use axum::{Router, routing::get as axum_get};
use roka::prelude::*;
use roka_testing::{Body, Client, Method, PASSWORD, TestApp, json};

use crate::none_begins;

const DO: Permission = Permission::new("doors.do", "Do it");

async fn looks(db: Reader) -> Result<Json<bool>> {
    Ok(Json(db.caller().account.is_some()))
}
async fn does(tx: Tx) -> Result<Json<bool>> {
    Ok(Json(tx.caller().account.is_some()))
}
async fn plain(visit: Visit) -> axum::Json<bool> {
    axum::Json(visit.caller().account.is_some())
}

fn doors() -> App {
    let router = |path: &str| Router::new().route(path, axum_get(plain).post(plain));
    let mut module = Module::new("doors")
        .axum(PUBLIC, router("/plain/public"))
        .axum(SIGNED_IN, router("/plain/signed"))
        .axum(DO, router("/plain/needs"));
    for (path, access) in [
        ("/route/public", PUBLIC),
        ("/route/signed", SIGNED_IN),
        ("/route/needs", DO.into()),
    ] {
        module = module.routes([
            get(path, access, looks).for_assistants("Looks."),
            post(path, access, does).repeatable("nothing is done"),
        ]);
    }
    App::new("doors", "0.1.0").module(module)
}

async fn told(who: &Client, method: Method, path: &str) -> String {
    let (answer, _) = who.raw(method, path, Body::empty(), "").await;
    match answer.status {
        200 if answer.body == json!(true) => "in".to_owned(),
        200 => "in, as nobody".to_owned(),
        status => format!("{status} {}", answer.code()),
    }
}

#[tokio::test]
async fn a_route_and_a_router_say_the_same_to_whoever_comes() {
    let settings = [
        ("APP_REGISTRATION", "open"),
        ("APP_SECOND_FACTOR", "required"),
    ];
    let app = TestApp::start(doors(), &settings).await;
    let half = app.sign_up("half@example.com").await;
    let over = app.sign_up("over@example.com").await;
    let shown = over.copied();
    let laptop = roka_testing::Device::new("https://example.test");
    let whole = app.anyone().signed_in("over@example.com", PASSWORD).await;
    crate::shop::passkey(&whole, &laptop, "laptop").await;
    let elsewhere = whole.copied().with_header("sec-fetch-site", "cross-site");
    let (tokens, _, _) = crate::shop::let_in(&app, &whole, json!([])).await;
    let bearer = |token: &str| {
        app.anyone()
            .with_header("authorization", &format!("Bearer {token}"))
    };
    let assistant = bearer(tokens["access_token"].as_str().unwrap());
    let made_up = bearer("nothing");
    let nobody = app.anyone();
    let (get, post) = (Method::GET, Method::POST);
    let missing = "403 second_factor_missing";
    let tools = "403 not_allowed";
    let away = "401 not_signed_in";
    let table = [
        ("nobody", &nobody, &get, ["in, as nobody", away, away]),
        ("nobody", &nobody, &post, ["in, as nobody", away, away]),
        (
            "a session that is over",
            &shown,
            &get,
            ["in, as nobody", away, away],
        ),
        ("a token of nobody's", &made_up, &get, [away, away, away]),
        (
            "no second factor",
            &half,
            &get,
            [missing, missing, "403 not_allowed"],
        ),
        ("signed in", &whole, &get, ["in", "in", "403 not_allowed"]),
        ("signed in", &whole, &post, ["in", "in", "403 not_allowed"]),
        (
            "another site's page",
            &elsewhere,
            &get,
            ["in", "in", "403 not_allowed"],
        ),
        (
            "another site's page",
            &elsewhere,
            &post,
            ["403 cross_site"; 3],
        ),
        ("an assistant", &assistant, &get, [tools; 3]),
    ];
    for (name, who, method, expected) in table {
        for (at, expected) in ["public", "signed", "needs"].into_iter().zip(expected) {
            for sort in ["route", "plain"] {
                let path = format!("/{sort}/{at}");
                let got = told(who, method.clone(), &path).await;
                assert_eq!(got, expected, "{name}: {method} {path}");
            }
        }
    }
}

const HERE: Place = Place::new("here");
const HELD: Permission = Permission::new("held.do", "Do it here").in_places(&[HERE]);
const HOLDER: Role = Role::new("holder", "Holder", &[HELD]);

#[derive(Deserialize, Schema)]
struct At {
    here: uuid::Uuid,
}

async fn asks(visit: Visit, Query(at): Query<At>) -> Result<Json<bool>> {
    visit.reader().await?.require(HELD, HERE.at(at.here))?;
    Ok(Json(true))
}
async fn asks_plain(
    visit: Visit,
    axum::extract::Query(at): axum::extract::Query<At>,
) -> std::result::Result<axum::Json<bool>, roka::web::Problem> {
    visit.reader().await?.require(HELD, HERE.at(at.here))?;
    Ok(axum::Json(true))
}
async fn forgets(visit: Visit) -> Result<Json<bool>> {
    let work = |tx: Tx| async move { tx.scalar("SELECT true", &[]).await };
    Ok(Json(visit.transaction(work).await?))
}
async fn says_nothing(_: Visit) -> Result<Json<bool>> {
    Ok(Json(true))
}
async fn reads_only(_: Reader) -> Result<Json<bool>> {
    Ok(Json(true))
}

fn held() -> App {
    let router = |path: &str| Router::new().route(path, axum_get(plain));
    App::new("held", "0.1.0").module(
        Module::new("held")
            .place(HERE)
            .role(HOLDER)
            .axum(HELD, router("/plain/whole"))
            .axum_scoped(HELD, router("/plain/forgets"))
            .axum_scoped(
                HELD,
                Router::new().route("/plain/asks", axum_get(asks_plain)),
            )
            .routes([
                get("/reader/forgets", HELD, reads_only),
                get("/visit/whole", HELD, says_nothing),
                get("/visit/forgets", HELD, says_nothing).scoped(),
                get("/visit/asks", HELD, asks).scoped(),
                put("/visit/changes", HELD, forgets).scoped(),
            ]),
    )
}

#[tokio::test]
async fn a_permission_held_in_one_place_is_not_held_in_all_because_nobody_asked() {
    let app = TestApp::start(held(), &[]).await;
    let (ann, admin) = (app.person("ann").await, app.admin().await);
    let [hers, other] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
    app.grant(&ann.account().await, "holder", Some(("here", &hers)))
        .await;
    for at in [
        "/reader/forgets",
        "/visit/whole",
        "/visit/forgets",
        "/plain/whole",
        "/plain/forgets",
        &format!("/visit/asks?here={other}"),
        &format!("/plain/asks?here={other}"),
    ] {
        let no = ann.get(at).await;
        no.refused(403, "not_allowed");
        assert_eq!(no.body["reason"], "out_of_scope", "{at}");
    }
    let no = ann.put("/visit/changes", json!({})).await;
    no.refused(403, "not_allowed");
    for at in ["/visit/asks", "/plain/asks"] {
        ann.get(&format!("{at}?here={hers}")).await.ok();
        admin.get(&format!("{at}?here={other}")).await.ok();
    }
    for at in [
        "/reader/forgets",
        "/visit/whole",
        "/plain/whole",
        "/plain/forgets",
    ] {
        admin.get(at).await.ok();
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Worker {
    id: Id<Worker>,
    branch: uuid::Uuid,
    name: String,
}
impl Resource for Worker {
    const NAME: &'static str = "worker";
    const TABLE: &'static str = "through.worker";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HERE.in_column(Worker::branch)]
    }
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Job {
    id: Id<Job>,
    branch: uuid::Uuid,
    title: String,
    hours: i32,
    worker: Id<Worker>,
}
impl Resource for Job {
    const NAME: &'static str = "job";
    const TABLE: &'static str = "through.job";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

async fn sets_down(tx: Tx, Json(at): Json<At>) -> Result<Json<Job>> {
    tx.require(HELD, HERE.at(at.here))?;
    let worker = Worker {
        id: tx.new_id(),
        branch: at.here,
        name: "w".to_owned(),
    };
    tx.insert(&worker).await?;
    let job = Job {
        id: tx.new_id(),
        branch: at.here,
        title: "j".to_owned(),
        hours: 1,
        worker: worker.id,
    };
    tx.insert(&job).await?;
    Ok(Json(job))
}
async fn by_the_worker(tx: Tx, Path(id): Path<Id<Job>>) -> Result<Json<i32>> {
    longer(tx, id, along_only(Job::worker, may(HELD))).await
}
async fn by_any(tx: Tx, Path(id): Path<Id<Job>>) -> Result<Json<i32>> {
    longer(tx, id, may_anywhere(HELD)).await
}
async fn by_its_title(tx: Tx, Path(id): Path<Id<Job>>) -> Result<Json<i32>> {
    longer(tx, id, Job::title.is("j")).await
}
async fn longer(tx: Tx, id: Id<Job>, rule: Rule<Job>) -> Result<Json<i32>> {
    let mut job: Job = tx.lock(id, rule).await?;
    job.hours += 1;
    tx.save(&mut job).await?;
    Ok(Json(job.hours))
}

#[tokio::test]
async fn it_is_asked_over_the_record_that_is_named_too() {
    let app = App::new("named", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("named")
                .place(HERE)
                .role(HOLDER)
                .resource::<Worker>()
                .resource::<Job>()
                .routes([
                    post("/jobs", HELD, sets_down),
                    post("/jobs/{id}/by-the-worker", HELD, by_the_worker),
                    post("/jobs/{id}/by-any", HELD, by_any),
                    post("/jobs/{id}/by-its-title", HELD, by_its_title),
                ]),
        );
    let app = TestApp::start(app, &[]).await;
    let (ann, admin) = (app.person("ann").await, app.admin().await);
    let [hers, other] = [(); 2].map(|()| uuid::Uuid::new_v4().to_string());
    app.grant(&ann.account().await, "holder", Some(("here", &hers)))
        .await;
    let job = async |here: &str| {
        let job = admin.post("/jobs", json!({"here": here})).await.ok();
        format!("/jobs/{}", job["id"].as_str().unwrap())
    };
    let (hers, other) = (job(&hers).await, job(&other).await);
    let by_the_worker = ann
        .post(&format!("{hers}/by-the-worker"), json!({}))
        .await
        .ok();
    assert_eq!(by_the_worker, 2);
    let no = ann.post(&format!("{other}/by-the-worker"), json!({})).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "not_yours");
    let by_any = ann.post(&format!("{other}/by-any"), json!({})).await.ok();
    assert_eq!(by_any, 2);
    let no = ann.post(&format!("{hers}/by-its-title"), json!({})).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "out_of_scope");
}

#[tokio::test]
async fn only_what_works_by_itself_says_that_it_asks_by_itself() {
    let app = App::new("wrong", "0.1.0").module(
        Module::new("wrong")
            .place(HERE)
            .role(HOLDER)
            .routes([get("/reads", HELD, reads_only).scoped()]),
    );
    none_begins([(app, "scoped() is for what takes a Visit")]).await;
}

async fn goes_on(visit: Visit, mut request: axum::extract::Request) -> axum::response::Response {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let on = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let mut line = hyper_util::rt::TokioIo::new(on.await.unwrap());
        let mut said = [0; 5];
        line.read_exact(&mut said).await.unwrap();
        line.write_all(&said).await.unwrap();
        visit.stopping().await;
        line.write_all(b"goodbye").await.unwrap();
        line.shutdown().await.unwrap();
    });
    let headers = [("connection", "upgrade"), ("upgrade", "echo")];
    let answer = (axum::http::StatusCode::SWITCHING_PROTOCOLS, headers);
    axum::response::IntoResponse::into_response(answer)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_goes_on_as_another_until_the_program_stops() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let module = Module::new("lines").axum(PUBLIC, Router::new().route("/line", axum_get(goes_on)));
    let app = TestApp::start(App::new("lines", "0.1.0").module(module), &[]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let (stop, stops) = tokio::sync::watch::channel(false);
    let longest = std::time::Duration::from_secs(20);
    let served = tokio::spawn(roka::web::serve(
        listener,
        app.router(),
        stops,
        longest,
        roka::web::Comes {
            direct: true,
            ..Default::default()
        },
    ));
    let mut line = tokio::net::TcpStream::connect(at).await.unwrap();
    let ask = "GET /line HTTP/1.1\r\nhost: x\r\nconnection: upgrade\r\nupgrade: echo\r\n\r\n";
    line.write_all(ask.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(line.read_u8().await.unwrap());
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    line.write_all(b"hello").await.unwrap();
    let mut said = [0; 5];
    line.read_exact(&mut said).await.unwrap();
    assert_eq!(&said, b"hello");
    let asks = async || {
        let answer = reqwest::get(format!("http://{at}/healthz")).await.unwrap();
        answer.headers().get("connection").cloned()
    };
    assert_eq!(asks().await, None);
    app.program.server.drain();
    assert_eq!(asks().await.unwrap(), "close", "it is about to stop");
    let mut last = String::new();
    line.read_to_string(&mut last).await.unwrap();
    assert_eq!(last, "goodbye");
    stop.send_replace(true);
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_on_which_nobody_said_a_word_does_not_hold_the_stop_up() {
    for http2 in [false, true] {
        let app = TestApp::start(App::new("lines", "0.1.0"), &[]).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let (stop, stops) = tokio::sync::watch::channel(false);
        let longest = std::time::Duration::from_secs(20);
        let direct = true;
        let comes = roka::web::Comes {
            direct,
            http2,
            ..Default::default()
        };
        let served = tokio::spawn(roka::web::serve(
            listener,
            app.router(),
            stops,
            longest,
            comes,
        ));
        let silent = tokio::net::TcpStream::connect(at).await.unwrap();
        let after = reqwest::get(format!("http://{at}/healthz")).await.unwrap();
        assert_eq!(after.status(), 200);
        let begun = std::time::Instant::now();
        stop.send_replace(true);
        served.await.unwrap();
        assert!(
            begun.elapsed() < longest / 4,
            "{http2} {:?}",
            begun.elapsed()
        );
        drop(silent);
    }
}

#[tokio::test]
async fn what_a_browser_opens_for_another_sites_page_is_no_line_to_us() {
    let module =
        Module::new("lines").axum(SIGNED_IN, Router::new().route("/line", axum_get(plain)));
    let app = TestApp::start(App::new("lines", "0.1.0").module(module), &[]).await;
    let ann = app.person("ann").await.with_header("upgrade", "websocket");
    let elsewhere = ann.clone().with_header("sec-fetch-site", "same-site");
    elsewhere.get("/line").await.refused(403, "cross_site");
    ann.with_header("sec-fetch-site", "same-origin")
        .get("/line")
        .await
        .ok();
}

#[tokio::test]
async fn a_method_that_an_address_has_not_is_refused_as_all_else_is() {
    let app = TestApp::start(doors(), &[]).await;
    for method in ["DELETE", "MADEUP"] {
        let method = Method::from_bytes(method.as_bytes()).unwrap();
        let said = told(&app.anyone(), method, "/route/public").await;
        assert_eq!(said, "405 method_not_allowed");
    }
}

#[tokio::test]
async fn a_page_that_is_as_it_was_is_kept_as_the_page_was() {
    let folder = std::env::temp_dir().join(format!("roka-doors-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("index.html"), "page").unwrap();
    let app = TestApp::start(doors(), &[("APP_WEB_DIR", folder.to_str().unwrap())]).await;
    let first = app.anyone().get("/").await;
    let since = first.headers["last-modified"].to_str().unwrap();
    let again = app
        .anyone()
        .with_header("if-modified-since", since)
        .get("/")
        .await;
    assert_eq!((first.status, again.status), (200, 304));
    for name in ["cache-control", "content-security-policy"] {
        assert_eq!(first.headers[name], again.headers[name], "{name}");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn one_more_live_answer_than_he_may_have_ends_the_oldest() {
    let live = Module::new("live").routes([get("/live", SIGNED_IN, looks).live()]);
    let app = TestApp::start(App::new("live", "0.1.0").module(live), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    let soon = std::time::Duration::from_secs(5);
    let mut bobs = bob.live("/live").await;
    let mut first = ann.live("/live").await;
    assert_eq!(first.next(soon).await, Some(json!(true)));
    let mut others = futures_util::future::join_all((0..40).map(|_| ann.live("/live"))).await;
    assert_eq!(first.end(soon).await.unwrap()["code"], "too_many_live");
    assert_eq!(others[0].next(soon).await, Some(json!(true)));
    assert_eq!(bobs.next(soon).await, Some(json!(true)));
    let short = std::time::Duration::from_millis(100);
    assert!(bobs.end(short).await.is_none(), "hers end none of his");
}

#[tokio::test]
async fn a_live_answer_that_breaks_at_first_ends_with_it() {
    async fn breaks(_: Reader) -> Result<Json<bool>> {
        Err(anyhow::anyhow!("it broke").into())
    }
    let live = Module::new("live").routes([get("/live", SIGNED_IN, breaks).live()]);
    let app = TestApp::start(App::new("live", "0.1.0").module(live), &[]).await;
    let ann = app.person("ann").await;
    let soon = std::time::Duration::from_secs(5);
    let end = ann.live("/live").await.end(soon).await.unwrap();
    assert_eq!(end["status"], json!(500));
}

#[tokio::test]
async fn a_live_answer_that_is_being_worked_out_is_let_go_as_the_program_stops() {
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
    struct LetGo(UnboundedSender<&'static str>);
    impl Drop for LetGo {
        fn drop(&mut self) {
            let _ = self.0.send("let go");
        }
    }
    let (says, mut said) = unbounded_channel();
    let for_ever = move |_: Reader| {
        let says = says.clone();
        async move {
            says.send("begun").unwrap();
            let _let_go = LetGo(says);
            std::future::pending::<Result<Json<bool>>>().await
        }
    };
    let live = Module::new("live").routes([get("/live", SIGNED_IN, for_ever).live()]);
    let app = TestApp::start(App::new("live", "0.1.0").module(live), &[]).await;
    let ann = app.person("ann").await;
    let asks = tokio::spawn(async move { ann.live("/live").await });
    let soon = std::time::Duration::from_secs(5);
    let mut next = async || tokio::time::timeout(soon, said.recv()).await;
    assert_eq!(next().await, Ok(Some("begun")));
    app.program.server.drain();
    assert_eq!(next().await, Ok(Some("let go")));
    asks.abort();
}

#[tokio::test]
async fn what_proves_nothing_is_not_looked_up_for_ever() {
    let app = TestApp::start(doors(), &[("APP_RATE", "1"), ("APP_BURST", "2")]).await;
    let ann = app.person("ann").await;
    ann.get("/route/signed").await.ok();
    let made_up = ann.clone().with_header("authorization", "Bearer nothing");
    let mut asked = 0;
    loop {
        let before = app.trips();
        let said = made_up.get("/route/signed").await;
        if said.status == 429 {
            assert!(
                app.trips() - before <= 1,
                "the last that is counted may be looked up"
            );
            break;
        }
        said.refused(401, "not_signed_in");
        asked += 1;
        assert!(asked < 100);
    }
    let before = app.trips();
    made_up
        .get("/route/signed")
        .await
        .refused(429, "too_many_requests");
    assert_eq!(app.trips(), before);
    ann.get("/route/signed").await.ok();
}

#[tokio::test]
async fn what_went_wrong_is_told_to_whoever_writes_it() {
    async fn wrong(db: Reader) -> Result<Json<i64>> {
        let sql =
            "SELECT count(*) FROM roka.audit WHERE account_id IS NOT NULL AND nothing_like_it = $1";
        db.scalar(sql, &[&"his secret"]).await.map(Json)
    }
    #[allow(clippy::panic, reason = "what is tried")]
    async fn breaks(_: Reader) -> Result<()> {
        panic!("nobody thought of this")
    }
    let app = || {
        App::new("wrong", "0.1.0").module(Module::new("wrong").routes([
            get("/api/wrong", PUBLIC, wrong),
            get("/api/breaks", PUBLIC, breaks),
        ]))
    };
    let written = TestApp::start(app(), &[]).await;
    let told = written.anyone().get("/api/wrong").await;
    let cause = told.body["cause"].as_str().unwrap();
    assert_eq!(told.status, 500);
    assert!(cause.contains("AND nothing_like_it = $1"), "{cause}");
    assert!(!cause.contains("his secret"), "{cause}");
    let told = written.anyone().get("/api/breaks").await;
    assert_eq!(told.body["cause"], "panic: nobody thought of this");
    let production = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let sold = TestApp::start(app(), &production).await;
    for at in ["/api/wrong", "/api/breaks"] {
        let told = sold.anyone().get(at).await;
        assert_eq!((told.status, told.body.get("cause")), (500, None), "{at}");
        assert!(told.body["trace"].is_string());
    }
}
