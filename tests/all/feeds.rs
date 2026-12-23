//! One system outside sends all its messages to one address, and their types belong to different modules (`Inbound::events`):
//! each goes to the module it is of, one of a type nobody takes is refused, and what does not fit together does not start.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::Mutex;

use roka::{
    hooks::{Arrived, Inbound, Received, Stopped, Verify},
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

fn payments() -> Inbound {
    Inbound::events(
        "payments",
        Verify::StandardWebhooks,
        "type",
        &["payment.succeeded"],
        taker("orders"),
    )
}
fn refunds() -> Inbound {
    Inbound::events(
        "payments",
        Verify::StandardWebhooks,
        "type",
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
    let orders = Inbound::events(
        "payments",
        Verify::StandardWebhooks,
        "type",
        &["order.placed"],
        |_tx, _got| std::future::ready(Err(refuse(*NO.lock().unwrap()))),
    )
    .about("/order/id")
    .stopped(told);
    let app = App::new("feeds", "0.1.0")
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
    let orders = Inbound::events(
        "payments",
        Verify::StandardWebhooks,
        "type",
        &["order.placed"],
        no,
    )
    .about("/order/id")
    .needs(&needs);
    let app = App::new("feeds", "0.1.0")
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

#[tokio::test]
#[should_panic(expected = "the messages refund.failed of the source payments go to two")]
async fn one_type_taken_by_two_modules_does_not_start() {
    let twice = Inbound::events(
        "payments",
        Verify::StandardWebhooks,
        "type",
        &["refund.failed"],
        taker("other"),
    );
    let app = App::new("feeds", "0.1.0").inbound(refunds()).inbound(twice);
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "the source payments is given whole and by type of message")]
async fn one_source_given_whole_and_by_type_does_not_start() {
    let whole = Inbound::new("payments", Verify::StandardWebhooks, taker("all"));
    let app = App::new("feeds", "0.1.0")
        .inbound(payments())
        .inbound(whole);
    TestApp::start(app, &[]).await;
}

#[tokio::test]
#[should_panic(expected = "the source payments is seen to be itself in two ways")]
async fn one_source_seen_two_ways_does_not_start() {
    let other = Inbound::events(
        "payments",
        Verify::Token {
            header: "x-token",
            id: "/id",
        },
        "type",
        &["refund.failed"],
        taker("aftersales"),
    );
    let app = App::new("feeds", "0.1.0")
        .inbound(payments())
        .inbound(other);
    TestApp::start(app, &[]).await;
}

/// What stands behind an address under this name.
fn behind<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    let mut all = query.split('&').filter_map(|p| p.split_once('='));
    all.find(|(n, _)| *n == name).map(|(_, said)| said)
}

/// One that signs nothing: its secret stands behind the address, it wants to hear "success", and before it sends anything it asks
/// whether the address is ours.
fn parcels() -> Inbound {
    let its_id = |came: &Arrived<'_>| {
        let body: serde_json::Value = serde_json::from_slice(came.body).ok()?;
        let id = body["id"].as_str().map(str::to_owned);
        id.filter(|_| behind(came.query, "key") == Some(came.secret))
    };
    Inbound::new("parcels", Verify::Own(its_id), taker("shipping"))
        .thanks("text/plain", "success")
        .greets(|came| {
            let known = behind(came.query, "key") == Some(came.secret);
            let word = behind(came.query, "echo").filter(|_| known);
            word.map(str::to_owned)
        })
}

#[tokio::test]
async fn one_who_asks_first_and_wants_to_hear_its_own_word_is_answered_so() {
    let app = App::new("feeds", "0.1.0").inbound(parcels());
    let app = TestApp::start(app, &[]).await;
    let (_, account) = app.program("parcels").await;
    let secret = "a-secret-behind-the-address-1234";
    let set = json!({"account_id": account.to_string(), "secret": secret});
    let admin = app.admin().await;
    admin.put("/api/inbound/sources/parcels", set).await.ok();
    let ask = async |method: Method, behind: &str, body: &'static str| {
        let path = format!("/api/inbound/parcels{behind}");
        let outside = app.anyone();
        let sent = outside.raw(method, &path, Body::from(body), "application/json");
        let (answer, said) = sent.await;
        (answer.status, String::from_utf8(said).unwrap())
    };
    let good = format!("?key={secret}");
    // It asks whether the address is ours: its word comes back; one who does not know the secret hears nothing of it.
    let hears = ask(Method::GET, &format!("{good}&echo=8812"), "").await;
    assert_eq!(hears, (200, "8812".to_owned()));
    assert_eq!(ask(Method::GET, "?key=guess&echo=8812", "").await.0, 401);
    assert_eq!(ask(Method::GET, &good, "").await.0, 401);
    // What it sends is taken once, and each time it hears its word.
    let body = r#"{"id": "p1"}"#;
    for _ in 0..2 {
        assert_eq!(
            ask(Method::POST, &good, body).await,
            (200, "success".to_owned())
        );
    }
    assert_eq!(ask(Method::POST, "?key=guess", body).await.0, 401);
    app.work().await;
    let taken = TAKEN.lock().unwrap().clone();
    assert_eq!(taken, ["shipping p1"]);
}

#[tokio::test]
#[should_panic(expected = "what the source payments is answered is said by two modules")]
async fn one_source_answered_by_two_modules_does_not_start() {
    let app = App::new("feeds", "0.1.0")
        .inbound(payments().thanks("text/plain", "ok"))
        .inbound(refunds().thanks("text/plain", "success"));
    TestApp::start(app, &[]).await;
}
