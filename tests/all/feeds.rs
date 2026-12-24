//! One system outside sends all its messages to one address, and their types belong to different modules (`Inbound::by_type`):
//! each goes to the module it is of, one of a type nobody takes is refused, and what does not fit together does not start.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Mutex;

use roka::{
    hooks::{Answer, Arrival, Arrived, Inbound, Judge as _, Message, Received, Stopped, Verify},
    prelude::*,
};
use roka_testing::{Body, Method, SignedDuration, TestApp, json};

/// What each module took, in order, by the message's id.
static TAKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn taker(module: &'static str) -> impl Fn(Tx, Received) -> std::future::Ready<Result<()>> + Clone {
    move |_tx, got| {
        TAKEN.lock().unwrap().push(format!("{module} {}", got.id));
        std::future::ready(Ok(()))
    }
}

fn source() -> Inbound {
    Inbound::by_type("payments", Verify::StandardWebhooks, "type")
}
fn payments() -> Inbound {
    Inbound::types("payments", &["payment.succeeded"], taker("orders"))
}
fn refunds() -> Inbound {
    Inbound::types(
        "payments",
        &["refund.succeeded", "refund.failed"],
        taker("aftersales"),
    )
}

async fn sent(app: &TestApp, secret: &str, id: &str, body: serde_json::Value) -> u16 {
    let bytes = serde_json::to_vec(&body).unwrap();
    let at = app.now().as_second();
    let (answer, _) = app
        .anyone()
        .with_header("webhook-id", id)
        .with_header("webhook-timestamp", &at.to_string())
        .with_header(
            "webhook-signature",
            &roka::hooks::signature(&[secret], id, at, &bytes),
        )
        .raw(
            Method::POST,
            "/api/inbound/payments",
            Body::from(bytes),
            "application/json",
        )
        .await;
    answer.status
}

#[tokio::test]
async fn each_type_of_one_source_s_messages_goes_to_its_own_module() {
    let app = App::new("feeds", "0.1.0")
        .inbound(source())
        .inbound(payments())
        .inbound(refunds());
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("payments").await;
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    app.admin()
        .await
        .put(
            "/api/inbound/sources/payments",
            json!({"account_id": account.to_string(), "secret": secret}),
        )
        .await
        .ok();
    for (id, what) in [
        ("m1", "payment.succeeded"),
        ("m2", "refund.failed"),
        ("m3", "chargeback"),
    ] {
        assert_eq!(sent(&app, secret, id, json!({"type": what})).await, 204);
    }
    app.work().await;
    let taken = TAKEN.lock().unwrap().clone();
    assert_eq!(taken, ["orders m1", "aftersales m2"]);
    // The one of a type nobody takes waits for a person.
    let stuck = app.admin().await.get("/api/inbound/stuck").await.ok();
    assert!(stuck.to_string().contains("event_unknown"), "{stuck}");
    let sources = app.admin().await.get("/api/inbound/sources").await.ok();
    assert_eq!(sources[0]["name"], "payments");
    assert!(sources[0]["account_id"].is_string(), "{sources}");
    assert_eq!(sources[0]["stuck"], 1);
    assert_eq!(sources[0]["stuck_since"], json!(app.now().to_string()));
    // No role was given to that account: it is said where it is set.
    assert_eq!(sources[0]["unfit"], "holds_nothing");
    app.grant(&account.to_string(), "administrator", None).await;
    let sources = app.admin().await.get("/api/inbound/sources").await.ok();
    assert_eq!(sources[0]["unfit"], json!(null));
    // The secret is never shown again.
    assert!(!sources.to_string().contains(secret), "{sources}");
}

/// The module whose message it was is told that it stopped, for its own people to know: once, and not again for being tried again in vain
/// that day. One of a type nobody takes is nobody's.
#[tokio::test]
async fn whose_message_stopped_is_told_once_for_a_reason_and_a_day() {
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static NO: Mutex<&str> = Mutex::new("product_unknown");
    let told = |_tx, it: Stopped| {
        let say = |of: Option<String>| of.unwrap_or_default();
        let (id, about, code) = (it.received.id, say(it.about), say(it.code));
        if code == "not_today" {
            return std::future::ready(Err(std::io::Error::other("no line").into()));
        }
        TOLD.lock().unwrap().push(format!("{id} {about} {code}"));
        std::future::ready(Ok(()))
    };
    let orders = Inbound::types("payments", &["order.placed"], |_tx, _got| {
        std::future::ready(Err(refuse(*NO.lock().unwrap())))
    })
    .about("/order/id")
    .stopped(told);
    let app = App::new("feeds", "0.1.0")
        .inbound(source())
        .inbound(orders)
        .inbound(refunds());
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("payments").await;
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let admin = app.admin().await;
    let set = json!({"account_id": account.to_string(), "secret": secret});
    admin.put("/api/inbound/sources/payments", set).await.ok();
    let placed = json!({"type": "order.placed", "order": {"id": "A-1000"}});
    sent(&app, secret, "m1", placed).await;
    sent(&app, secret, "m2", json!({"type": "chargeback"})).await;
    let works = async || while app.work().await > 0 {};
    works().await;
    let first = "m1 A-1000 product_unknown";
    assert_eq!(*TOLD.lock().unwrap(), [first]);
    let stuck = admin.get("/api/inbound/stuck").await.ok();
    let at = format!("/api/inbound/received/{}", stuck[1]["id"].as_str().unwrap());
    let again = async || {
        admin.post(&format!("{at}/again"), json!({})).await.ok();
        works().await;
    };
    again().await;
    assert_eq!(*TOLD.lock().unwrap(), [first], "it is known already");
    *NO.lock().unwrap() = "address_missing";
    again().await;
    let second = "m1 A-1000 address_missing";
    assert_eq!(*TOLD.lock().unwrap(), [first, second], "it is another now");
    app.later(SignedDuration::from_hours(25));
    let admin = app
        .anyone()
        .signed_in("admin@example.test", roka_testing::PASSWORD)
        .await;
    admin.post(&format!("{at}/again"), json!({})).await.ok();
    works().await;
    assert_eq!(*TOLD.lock().unwrap(), [first, second, second]);
    // That it could not be told leaves it stopped, and it is tried again; not where it is not wanted any more by then.
    *NO.lock().unwrap() = "not_today";
    admin.post(&format!("{at}/again"), json!({})).await.ok();
    works().await;
    let waits = admin.get("/api/tasks/failing").await.ok();
    assert!(waits.to_string().contains("hooks.tell_stopped"), "{waits}");
    let why = json!({"why": "written by hand"});
    admin.post(&format!("{at}/drop"), why).await.ok();
    app.later(SignedDuration::from_mins(30));
    works().await;
    let waits = admin.get("/api/tasks/failing").await.ok();
    assert!(!waits.to_string().contains("tell_stopped"), "{waits}");
    assert_eq!(TOLD.lock().unwrap().len(), 3);
}

/// What could not be done says which one it was, as the other system calls it, and what was wrong in it; whoever sets the source is
/// told what its account has to hold, and what it lacks.
#[tokio::test]
async fn what_could_not_be_done_says_which_one_it_was_and_what_was_wrong() {
    let no = |_tx, _got| {
        std::future::ready(
            check(false, "product_unknown")
                .at_field("lines.0.sku")
                .given("NOPE-1"),
        )
    };
    let needs = [roka::READ_AUDIT, roka::MANAGE_TASKS];
    let orders = Inbound::types("payments", &["order.placed"], no)
        .about("/order/id")
        .needs(&needs);
    let app = App::new("feeds", "0.1.0")
        .inbound(source())
        .inbound(orders)
        .inbound(refunds());
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("payments").await;
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let admin = app.admin().await;
    let sources = async || admin.get("/api/inbound/sources").await.ok()[0].clone();
    assert_eq!(
        sources().await["needs"],
        json!(["audit.read", "tasks.manage"])
    );
    let set = json!({"account_id": account.to_string(), "secret": secret});
    let set = admin.put("/api/inbound/sources/payments", set).await;
    set.ok();
    let role = json!({"name": "feed", "title": "Feed", "permissions": ["audit.read"]});
    admin.post("/api/roles", role).await.ok();
    app.grant(&account.to_string(), "feed", None).await;
    let now = sources().await;
    assert_eq!(
        (&now["unfit"], &now["lacks"]),
        (&json!("lacks"), &json!(["tasks.manage"]))
    );
    let placed = json!({"type": "order.placed", "order": {"id": "A-1000"}});
    sent(&app, secret, "m1", placed).await;
    sent(&app, secret, "m2", json!({"type": "chargeback"})).await;
    app.work().await;
    let stuck = admin.get("/api/inbound/stuck").await.ok();
    assert_eq!(stuck[0]["about"], json!(null));
    assert_eq!(stuck[1]["about"], "A-1000");
    assert_eq!(
        stuck[1]["refusal"]["faults"],
        json!([{"field": "lines.0.sku", "code": "product_unknown", "given": "NOPE-1"}])
    );
}

/// What a message is about may come after it: tried again by itself for half a day, and then a person looks at it.
#[tokio::test]
async fn what_is_not_there_yet_is_done_once_it_is() {
    static THERE: Mutex<bool> = Mutex::new(false);
    let orders = Inbound::new("parcels", Verify::StandardWebhooks, |_tx, got| {
        std::future::ready(match *THERE.lock().unwrap() {
            true => Ok(()),
            false => Err(got.not_yet("the order")),
        })
    });
    let app = TestApp::start(App::new("feeds", "0.1.0").inbound(orders), &[]).await;
    let parcels = app.source("parcels", &[]).await;
    let states = "SELECT string_agg(state, ' ' ORDER BY their_id) FROM roka_hooks.received";
    // Each a little later than it says, so that what failed together is not tried together.
    let tried = async |minutes: i64| {
        app.later(SignedDuration::from_mins(minutes) * 3 / 2);
        app.work().await;
        app.sql::<String>(states, &[]).await.remove(0)
    };
    assert_eq!(parcels.says("p1", json!({})).await.status, 204);
    assert_eq!(tried(0).await, "waiting");
    *THERE.lock().unwrap() = true;
    assert_eq!(tried(1).await, "done");
    *THERE.lock().unwrap() = false;
    parcels.says("p2", json!({})).await.ok();
    for minutes in [0, 1, 5, 30, 120] {
        assert_eq!(tried(minutes).await, "done waiting");
    }
    assert_eq!(tried(480).await, "done stuck");
    let stuck = app.admin().await.get("/api/inbound/stuck").await.ok();
    let why = stuck[0]["error"].as_str().unwrap();
    assert!(why.starts_with("the order is not there yet"), "{why}");
}

#[tokio::test]
#[should_panic(expected = "the messages refund.failed of the source payments go to two")]
async fn one_type_taken_by_two_modules_does_not_start() {
    let twice = Inbound::types("payments", &["refund.failed"], taker("other"));
    let app = App::new("feeds", "0.1.0")
        .inbound(source())
        .inbound(refunds())
        .inbound(twice);
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "the source payments is given whole and by type of message")]
async fn one_source_given_whole_and_by_type_does_not_start() {
    let whole = Inbound::new("payments", Verify::StandardWebhooks, taker("all"));
    let app = App::new("feeds", "0.1.0")
        .inbound(whole)
        .inbound(payments());
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "the source payments is given twice")]
async fn one_source_seen_two_ways_does_not_start() {
    let app = App::new("feeds", "0.1.0")
        .inbound(source())
        .inbound(payments())
        .inbound(source());
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "how the source payments is seen to be itself is said by nobody")]
async fn types_of_a_source_nobody_says_do_not_start() {
    TestApp::start(App::new("feeds", "0.1.0").inbound(refunds()), &[]).await;
}

/// What stands behind an address under this name.
fn behind<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    let mut all = query.split('&').filter_map(|p| p.split_once('='));
    all.find(|(n, _)| *n == name).map(|(_, said)| said)
}

/// What opens what the parcels' source seals: made at the start, by its own client.
struct Opens(u8);

/// One that signs nothing: its secret stands behind the address, it seals what it sends, wants to hear "success" and the number, and
/// before it sends anything it asks whether the address is ours.
fn parcels(sealed: bool) -> Inbound {
    let seen = |got: &Arrived<'_>| {
        if behind(got.query, "key") != Some(got.secret) {
            return Arrival::NotFromThere;
        }
        if let Some(word) = behind(got.query, "echo") {
            return Arrival::Hello(Answer::text(word));
        }
        let Ok(key) = got.shared::<Opens>() else {
            return Arrival::NotFromThere;
        };
        let open: Vec<u8> = got.body.iter().map(|byte| byte ^ key.0).collect();
        let body: serde_json::Value = serde_json::from_slice(&open).unwrap_or_default();
        let Some(id) = body["id"].as_str() else {
            return Arrival::NotFromThere;
        };
        let (answer, kind) = (json!({"success": id}), behind(got.query, "kind"));
        Arrival::Message(
            Message::new(id, open.clone())
                .keep("kind", kind.unwrap_or_default())
                .answered(Answer::json(&answer).unwrap()),
        )
    };
    let take = |_tx, got: Received| {
        let body: serde_json::Value = got.json().unwrap();
        let kept = got
            .kept
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"));
        let kept = kept.collect::<Vec<_>>().join(" ");
        let said = format!("{} {} {kept}", got.id, body["what"]);
        TAKEN.lock().unwrap().push(said);
        std::future::ready(check(body["what"] != "lost", "parcel_lost"))
    };
    let source = Inbound::new("parcels", seen, take)
        .keeps(&["x-attempt"])
        .about("/number");
    if sealed { source.sealed() } else { source }
}

async fn with_parcels(sealed: bool) -> (TestApp, String) {
    let app = App::new("feeds", "0.1.0")
        .share(Opens(7))
        .inbound(parcels(sealed));
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("parcels").await;
    let secret = "a-secret-behind-the-address-1234";
    let set = json!({"account_id": account.to_string(), "secret": secret});
    let admin = app.admin().await;
    admin.put("/api/inbound/sources/parcels", set).await.ok();
    (app, format!("?key={secret}"))
}

async fn asks(app: &TestApp, method: Method, behind: &str, body: &str) -> (u16, String) {
    let path = format!("/api/inbound/parcels{behind}");
    let body: Vec<u8> = body.bytes().map(|byte| byte ^ 7).collect();
    let outside = app
        .anyone()
        .with_header("x-attempt", "2")
        .with_header("x-secret-thing", "of-theirs");
    let sent = outside.raw(method, &path, Body::from(body), "application/octet-stream");
    let (answer, said) = sent.await;
    (answer.status, String::from_utf8(said).unwrap())
}

#[tokio::test]
async fn one_with_a_way_of_its_own_is_seen_opened_and_answered_by_its_own_code() {
    let (app, good) = with_parcels(false).await;
    // It asks whether the address is ours: its word comes back; one who does not know the secret hears nothing of it.
    let hears = asks(&app, Method::GET, &format!("{good}&echo=8812"), "").await;
    assert_eq!(hears, (200, "8812".to_owned()));
    assert_eq!(
        asks(&app, Method::GET, "?key=guess&echo=8812", "").await.0,
        401
    );
    assert_eq!(asks(&app, Method::GET, &good, "").await.0, 401);
    // What it sends is opened, taken once, and each time it hears its answer.
    let body = r#"{"id": "p1", "what": "there", "number": 77}"#;
    for _ in 0..2 {
        assert_eq!(
            asks(&app, Method::POST, &format!("{good}&kind=moved"), body).await,
            (200, r#"{"success":"p1"}"#.to_owned())
        );
    }
    app.work().await;
    let taken = TAKEN.lock().unwrap().clone();
    assert_eq!(taken, [r#"p1 "there" kind=moved x-attempt=2"#]);
    // Of what stood beside it only what was asked for is kept: a header or a word behind the address may be what gives the right.
    let kept: Vec<String> = app
        .sql("SELECT r::text FROM roka_hooks.received r", &[])
        .await;
    assert_eq!(kept.len(), 1);
    assert!(
        !kept[0].contains("of-theirs") && !kept[0].contains("a-secret"),
        "{}",
        kept[0]
    );
    // The audit has the one that was taken, and points to what is there.
    let about = "SELECT count(*) FROM roka.audit a WHERE action = 'hooks.arrive' AND kind = 'received' AND EXISTS (SELECT FROM roka_hooks.received r WHERE r.id = a.record_id)";
    let all = "SELECT count(*) FROM roka.audit WHERE action = 'hooks.arrive' AND kind = 'received'";
    let counted = (
        app.sql::<i64>(about, &[]).await,
        app.sql::<i64>(all, &[]).await,
    );
    assert_eq!(counted, (vec![1], vec![1]));
    // Months later the message itself is gone, and it is known all the same; its way of showing itself says no time.
    app.later(SignedDuration::from_hours(24 * 90));
    app.rounds().await;
    let left = "SELECT count(*) FROM roka_hooks.received";
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
    assert_eq!(asks(&app, Method::POST, &good, body).await.0, 200);
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
}

#[tokio::test]
async fn what_a_source_sends_can_be_kept_sealed() {
    let (app, good) = with_parcels(true).await;
    let body = r#"{"id": "p2", "what": "lost", "number": 78}"#;
    assert_eq!(asks(&app, Method::POST, &good, body).await.0, 200);
    app.work().await;
    assert!(TAKEN.lock().unwrap()[0].starts_with(r#"p2 "lost""#));
    let kept: Vec<String> = app
        .sql(
            "SELECT encode(coalesce(body, sealed), 'escape') FROM roka_hooks.received",
            &[],
        )
        .await;
    assert!(!kept[0].contains("lost"), "{}", kept[0]);
    // Whoever looks at what stopped sees which one it is, and not what it said.
    let stuck = app.admin().await.get("/api/inbound/stuck").await.ok();
    let one = &stuck[0];
    assert_eq!(
        (&one["about"], &one["sealed"], &one["body"]),
        (&json!("78"), &json!(true), &json!(""))
    );
    assert_eq!(one["refusal"]["code"], "parcel_lost");
}

/// Anybody can send something to the address of a source: what is not from there does not fill the audit.
#[tokio::test]
async fn what_is_not_from_there_is_in_the_audit_once_a_minute() {
    let (app, _) = with_parcels(false).await;
    let told = async || -> Vec<i64> {
        app.sql(
            "SELECT (detail->>'times')::bigint FROM roka.audit WHERE action = 'hooks.arrive' AND outcome = 'refused' ORDER BY id",
            &[],
        )
        .await
    };
    for _ in 0..5 {
        assert_eq!(asks(&app, Method::POST, "?key=guess", "{}").await.0, 401);
    }
    assert_eq!(told().await, [1]);
    app.later(SignedDuration::from_mins(2));
    asks(&app, Method::POST, "?key=guess", "{}").await;
    assert_eq!(told().await, [1, 5]);
}

/// One of the usual ways, answered with a word of its own.
#[tokio::test]
async fn a_usual_way_can_be_answered_otherwise() {
    const WAY: Verify = Verify::Token {
        header: "x-token",
        id: "/id",
    };
    let seen = |got: &Arrived<'_>| WAY.judge(got).answered(Answer::text("OK"));
    let app = App::new("feeds", "0.1.0").inbound(Inbound::new("texts", seen, taker("texts")));
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("texts").await;
    let set = json!({"account_id": account.to_string(), "secret": "a long enough one"});
    let admin = app.admin().await;
    admin.put("/api/inbound/sources/texts", set).await.ok();
    let sends = async |token: &str| {
        let outside = app.anyone().with_header("x-token", token);
        let body = Body::from(r#"{"id": 5}"#);
        let sent = outside.raw(Method::POST, "/api/inbound/texts", body, "application/json");
        let (answer, said) = sent.await;
        (answer.status, String::from_utf8(said).unwrap())
    };
    assert_eq!(sends("a long enough one").await, (200, "OK".to_owned()));
    assert_eq!(sends("a guess").await.0, 401);
}
