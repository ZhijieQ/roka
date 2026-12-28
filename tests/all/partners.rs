//! A system outside at the address the deployment sets (`App::partner`, `roka::partners::post`): what goes there carries the key
//! that makes it one, the token, the trace; a refusal waits for a person, a fault is tried again, one with no address is refused.
//! Any other request goes by `roka::partners::ask`: made by whoever knows the other side, and its answer read by him. What it would
//! do twice is asked once.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use axum::{
    body::Bytes,
    http::{Request, Response},
};
use std::time::Duration;

use roka::{
    EnvSetting,
    partners::{self, Body, No, Partner, Twice},
    prelude::*,
};
use roka_testing::{Receiver, TestApp, json};

use crate::none_begins;

const CARRIER_URL: EnvSetting =
    EnvSetting::new("APP_TEST_CARRIER_URL", "Where the carrier is called").optional();
const CARRIER_KEY: EnvSetting = EnvSetting::new("APP_TEST_CARRIER_KEY", "What it knows us by")
    .secret()
    .optional();
const CARRIER: Partner = Partner::new("carrier", CARRIER_URL).key(CARRIER_KEY);

#[derive(Serialize, Deserialize)]
struct Label {
    parcel: String,
}

impl Task for Label {
    const NAME: &'static str = "parcels.label";

    async fn run(self, job: Job) -> Result<()> {
        let body = json!({"parcel": self.parcel});
        partners::post(&job, &CARRIER, "/labels", &self.parcel, &body)
            .await
            .map(drop)
    }
}

#[derive(Deserialize, Schema)]
struct Asked {
    parcel: String,
}

const VAULT_URL: EnvSetting =
    EnvSetting::new("APP_TEST_VAULT_URL", "Where papers are kept").optional();
const VAULT_POLL_URL: EnvSetting = EnvSetting::new(
    "APP_TEST_VAULT_POLL_URL",
    "Where it is asked what became of a paper",
)
.optional();
const VAULT_KEY: EnvSetting = EnvSetting::new("APP_TEST_VAULT_KEY", "What it knows us by")
    .secret()
    .optional();
const VAULT: Partner = Partner::new("vault", VAULT_URL)
    .key_in("x-api-key", VAULT_KEY)
    .also(&[("poll", VAULT_POLL_URL)])
    .most(1000);

/// What the vault says, whose answers are all 200 and say in their first word what they are.
fn said(answer: Response<Bytes>) -> std::result::Result<Bytes, No<String>> {
    let answer = partners::usual(answer)?.into_body();
    match answer.split_first_chunk() {
        Some((b"yes ", rest)) => Ok(answer.slice_ref(rest)),
        Some((b"no: ", why)) => Err(No::Refused(String::from_utf8_lossy(why).into_owned())),
        _ => Err(No::Unknown(String::from_utf8_lossy(&answer).into_owned())),
    }
}

/// One thing asked of the vault; what it said goes back to it, for the test to see what was read.
#[derive(Serialize, Deserialize)]
enum Vault {
    Paper {
        parcel: String,
        file: Id<File>,
    },
    Look {
        parcel: String,
        at: String,
    },
    /// With a key of its own in the request, and one that is said beside it.
    Change {
        parcel: String,
        own: String,
    },
    /// Asked at its other host.
    Poll {
        parcel: String,
    },
}

impl Task for Vault {
    const NAME: &'static str = "parcels.vault";

    async fn run(self, job: Job) -> Result<()> {
        let request = match self {
            Self::Paper { file, .. } => {
                let (file, coming) = roka::files::read(job.context(), file).await?;
                Request::put("/papers?kind=customs")
                    .header("content-type", file.r#type)
                    .body(Body::stream(file.size.map(i64::unsigned_abs), coming))?
            }
            Self::Look { at, .. } => Request::get(at).body(().into())?,
            Self::Change { own, .. } => {
                let request = Request::post("/papers").header("idempotency-key", own);
                let request = request.body(Body::from(()))?;
                return partners::ask(&job, &VAULT, Twice::Known("said"), request, said)
                    .await
                    .map(drop);
            }
            Self::Poll { .. } => {
                let there = partners::access(&job, &VAULT).await?;
                Request::get(format!("{}/papers/7", there.at("poll")?)).body(().into())?
            }
        };
        let read = partners::ask(&job, &VAULT, Twice::Harmless, request, said).await?;
        let back = Request::put("/read").body(read)?;
        partners::ask(&job, &VAULT, Twice::Known("back"), back, Ok)
            .await
            .map(drop)
    }
}

#[derive(Deserialize, Schema)]
struct Paper {
    parcel: String,
    file: Id<File>,
}

async fn paper(tx: Tx, Json(asked): Json<Paper>) -> Result<()> {
    let Paper { parcel, file } = asked;
    tx.enqueue(Vault::Paper { parcel, file })
}

#[derive(Deserialize, Schema)]
struct Look {
    parcel: String,
    at: Option<String>,
}

async fn look(tx: Tx, Json(asked): Json<Look>) -> Result<()> {
    let parcel = asked.parcel;
    tx.enqueue(match asked.at {
        Some(at) if at == "poll" => Vault::Poll { parcel },
        Some(at) => Vault::Look { parcel, at },
        None => {
            let own = parcel.clone();
            Vault::Change { parcel, own }
        }
    })
}

async fn label(tx: Tx, Json(asked): Json<Asked>) -> Result<()> {
    tx.enqueue(Label {
        parcel: asked.parcel,
    })
}

/// A payment to somebody who does not know one again: asked twice, he pays twice. What became of it is looked for by itself, where
/// that is `watched`.
#[derive(Serialize, Deserialize, Schema)]
struct Pay {
    parcel: String,
    /// What comes after the call goes wrong so often.
    then_fails: i64,
    watched: bool,
}

impl Task for Pay {
    const NAME: &'static str = "parcels.pay";
    const AGAIN: &'static [Duration] = &[Duration::from_mins(1); 3];

    async fn run(self, job: Job) -> Result<()> {
        let request = Request::post("/pay").body(self.parcel.clone())?;
        let paid = partners::ask(&job, &CARRIER, Twice::Double, request, partners::usual).await;
        if self.watched
            && let Err(error) = &paid
            && partners::unknown(error, &CARRIER)
        {
            return job
                .transaction(|tx| async move {
                    tx.enqueue(Vault::Poll {
                        parcel: "looks".to_owned(),
                    })
                })
                .await;
        }
        paid?;
        if job.tries() <= self.then_fails {
            return Err(std::io::Error::other("no paper").into());
        }
        Ok(())
    }
}

async fn pay(tx: Tx, Json(asked): Json<Pay>) -> Result<()> {
    tx.enqueue(asked)
}

#[derive(Serialize, Schema)]
struct Price {
    price: String,
}

#[derive(Deserialize, Schema)]
struct Wants {
    /// It would do it twice.
    double: bool,
}

/// Somebody waits for what the carrier says.
async fn price(visit: Visit, Query(wants): Query<Wants>) -> Result<Json<Price>> {
    let twice = if wants.double {
        Twice::Double
    } else {
        Twice::Harmless
    };
    let request = Request::get("/price").body(())?;
    let said = partners::ask(&visit, &CARRIER, twice, request, partners::usual).await?;
    let price = String::from_utf8_lossy(said.body()).into_owned();
    Ok(Json(Price { price }))
}

fn app() -> App {
    App::new("partners", "0.1.0")
        .partner(CARRIER)
        .partner(VAULT)
        .module(
            Module::new("parcels")
                .task::<Label>()
                .task::<Vault>()
                .task::<Pay>()
                .routes([
                    post("/api/labels", SIGNED_IN, label),
                    post("/api/papers", SIGNED_IN, paper),
                    post("/api/looks", SIGNED_IN, look),
                    post("/api/pays", SIGNED_IN, pay),
                    get("/api/price", SIGNED_IN, price).refuses(&[
                        "carrier_away",
                        "carrier_refused",
                        "carrier_unknown",
                        "app_test_carrier_url_not_set",
                    ]),
                ]),
        )
}

/// How the task of a parcel stands: stopped for a person, and why.
async fn stands(app: &TestApp, parcel: &str) -> (bool, String) {
    let rows: Vec<String> = app
        .sql(
            "SELECT stopped::text || ' ' || coalesce(failed, '') FROM roka_tasks.task WHERE jsonb_path_exists(input, '$.**.parcel ? (@ == $p)', jsonb_build_object('p', $1::text))",
            &[&parcel],
        )
        .await;
    let (stopped, why) = rows[0].split_once(' ').unwrap();
    (stopped == "true", why.to_owned())
}

#[tokio::test]
async fn a_call_carries_its_key_token_and_trace_and_a_refusal_waits_while_a_fault_is_tried_again() {
    let carrier = Receiver::start().await;
    let app = TestApp::start(
        app(),
        &[
            ("APP_TEST_CARRIER_URL", &carrier.url),
            ("APP_TEST_CARRIER_KEY", "our-key"),
        ],
    )
    .await;
    let ann = app.person("ann").await;
    carrier.answers(200);
    ann.post("/api/labels", json!({"parcel": "P-1"})).await.ok();
    app.work().await;
    let got = carrier.take();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/labels");
    assert_eq!(got[0].headers["idempotency-key"], "P-1");
    assert_eq!(got[0].headers["authorization"], "Bearer our-key");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&got[0].body).unwrap(),
        json!({"parcel": "P-1"})
    );
    // Refused: it waits for a person, with what was said.
    carrier.answers(422);
    ann.post("/api/labels", json!({"parcel": "P-2"})).await.ok();
    app.work().await;
    let (stopped, why) = stands(&app, "P-2").await;
    assert!(stopped && why.contains("carrier_refused (422"), "{why}");
    // A fault: tried again later, not stopped.
    carrier.answers(503);
    ann.post("/api/labels", json!({"parcel": "P-3"})).await.ok();
    app.work().await;
    assert!(!stands(&app, "P-3").await.0);
    carrier.answers(429);
    ann.post("/api/labels", json!({"parcel": "P-4"})).await.ok();
    app.work().await;
    assert!(!stands(&app, "P-4").await.0);
}

/// The system with a vault at `base` behind the address of the receiver, and somebody in it.
async fn with_vault(base: &str) -> (Receiver, TestApp, roka_testing::Client) {
    let vault = Receiver::start().await;
    let settings = [
        ("APP_TEST_VAULT_URL", format!("{}{base}", vault.url)),
        ("APP_TEST_VAULT_KEY", "our-key".to_owned()),
    ];
    let settings: Vec<_> = settings.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let app = TestApp::start(app(), &settings).await;
    let ann = app.person("ann").await;
    (vault, app, ann)
}

#[tokio::test]
async fn any_request_goes_as_it_was_made_and_its_answer_is_read_by_whoever_made_it() {
    let (vault, app, ann) = with_vault("/v1/").await;
    let bytes = b"%PDF-1.7 a paper".repeat(5000);
    let file = ann.upload("customs.pdf", bytes.clone()).await.ok();
    vault.answers_with(200, "yes \0\x01 kept");
    let paper = json!({"parcel": "P-1", "file": file["id"]});
    ann.post("/api/papers", paper).await.ok();
    app.work().await;
    let got = vault.take();
    assert_eq!(got.len(), 2);
    assert_eq!(
        (got[0].method.as_str(), got[0].path.as_str()),
        ("PUT", "/v1/papers")
    );
    assert_eq!(got[0].query, "kind=customs");
    assert_eq!(got[0].headers["content-type"], "application/pdf");
    assert_eq!(got[0].headers["content-length"], bytes.len().to_string());
    assert_eq!(got[0].headers["x-api-key"], "our-key");
    assert!(!got[0].headers.contains_key("authorization"));
    assert!(!got[0].headers.contains_key("idempotency-key"));
    assert!(got[0].body == bytes);
    assert_eq!(got[1].body.as_ref(), b"\0\x01 kept");
    assert_eq!(got[1].headers["idempotency-key"], "back");
    // It says no with a 200: that waits for a person, as a refusal by its status does.
    vault.answers_with(200, "no: not today");
    let at = format!("{}/v1/papers/7", vault.url);
    ann.post("/api/looks", json!({"parcel": "P-2", "at": at}))
        .await
        .ok();
    app.work().await;
    assert_eq!(vault.take()[0].method, "GET");
    let (stopped, why) = stands(&app, "P-2").await;
    assert!(stopped && why.contains("vault_refused"), "{why}");
    // What it says has our key in it: that is not written down.
    vault.answers_with(200, "too busy for our-key");
    ann.post("/api/looks", json!({"parcel": "P-4", "at": "/papers/7"}))
        .await
        .ok();
    app.work().await;
    let (stopped, why) = stands(&app, "P-4").await;
    assert!(!stopped && why.contains("too busy for …"), "{why}");
    // More than is taken of it is no answer.
    vault.answers_with(200, "yes ".repeat(300));
    ann.post("/api/looks", json!({"parcel": "P-3", "at": "/papers/7"}))
        .await
        .ok();
    app.work().await;
    assert!(!stands(&app, "P-3").await.0);
}

#[tokio::test]
async fn a_request_that_would_go_elsewhere_or_has_another_key_is_not_sent() {
    let (vault, app, ann) = with_vault("/v1").await;
    let elsewhere = Receiver::start().await;
    let other = format!("{}/v1/papers", elsewhere.url);
    for (parcel, at) in [
        ("P-1", Some("/../admin")),
        ("P-2", Some(other.as_str())),
        ("P-3", None),
    ] {
        let look = json!({"parcel": parcel, "at": at});
        ann.post("/api/looks", look).await.ok();
        app.work().await;
        let (stopped, why) = stands(&app, parcel).await;
        assert!(stopped && why.contains("vault_request_unfit"), "{why}");
    }
    assert_eq!((vault.waiting(), elsewhere.waiting()), (0, 0));
}

/// Its other host has a setting of its own, and is asked by its whole address, with the same key.
#[tokio::test]
async fn a_partner_is_asked_at_its_other_host_too() {
    let vault = Receiver::start().await;
    let poll = Receiver::start().await;
    let at = |other: Option<String>| {
        let settings = [
            ("APP_TEST_VAULT_URL", Some(vault.url.clone())),
            ("APP_TEST_VAULT_POLL_URL", other),
            ("APP_TEST_VAULT_KEY", Some("our-key".to_owned())),
        ];
        async move {
            let settings: Vec<_> = settings
                .iter()
                .filter_map(|(name, value)| Some((*name, value.as_deref()?)))
                .collect();
            let app = TestApp::start(app(), &settings).await;
            let ann = app.person("ann").await;
            ann.post("/api/looks", json!({"parcel": "P-1", "at": "poll"}))
                .await
                .ok();
            app.work().await;
            app
        }
    };
    vault.answers_with(200, "yes ");
    poll.answers_with(200, "yes there");
    at(Some(poll.url.clone())).await;
    let got = poll.take();
    assert_eq!((got.len(), got[0].path.as_str()), (1, "/papers/7"));
    assert_eq!(got[0].headers["x-api-key"], "our-key");
    assert_eq!(vault.take()[0].body.as_ref(), b"there");
    // Not set: it says which.
    let app = at(None).await;
    let (stopped, why) = stands(&app, "P-1").await;
    assert!(
        stopped && why.contains("app_test_vault_poll_url_not_set"),
        "{why}"
    );
}

#[tokio::test]
async fn what_would_be_done_twice_is_asked_once() {
    let carrier = Receiver::start().await;
    let app = TestApp::start(app(), &[("APP_TEST_CARRIER_URL", &carrier.url)]).await;
    let ann = app.person("ann").await;
    let pays = |parcel: &'static str, then_fails: i64, watched: bool| {
        let pay = json!({"parcel": parcel, "then_fails": then_fails, "watched": watched});
        let (ann, app) = (&ann, &app);
        async move {
            ann.post("/api/pays", pay).await.ok();
            app.work().await;
        }
    };
    let later = || async {
        app.later(SignedDuration::from_mins(2));
        app.work().await;
    };
    // It did not get to it: it is asked again.
    carrier.answers(429);
    pays("P-1", 0, false).await;
    assert!(!stands(&app, "P-1").await.0);
    carrier.answers(204);
    later().await;
    assert_eq!(carrier.take().len(), 2);
    // It broke at it, and may have done it: it waits for a person, who has it asked again.
    carrier.answers_with(500, "ouch");
    pays("P-2", 0, false).await;
    let (stopped, why) = stands(&app, "P-2").await;
    assert!(
        stopped && why.contains("carrier_unknown") && why.contains("ouch"),
        "{why}"
    );
    later().await;
    assert_eq!(carrier.take().len(), 1);
    carrier.answers(204);
    let resolve = app
        .context()
        .transaction(
            &Caller::system("test"),
            &Action::new("test.retry"),
            |tx| async move {
                let queue = tx.shared::<roka::tasks::Queue>()?;
                queue
                    .resolve_all(&tx, Pay::NAME, true, "he has not got it")
                    .await
            },
        )
        .await;
    assert_eq!(resolve.unwrap(), 1);
    app.work().await;
    assert_eq!(carrier.take().len(), 1);
    // It was done, and what came after went wrong: nor is it done again then.
    pays("P-3", 1, false).await;
    later().await;
    assert_eq!(carrier.take().len(), 1);
    let (stopped, why) = stands(&app, "P-3").await;
    assert!(stopped && why.contains("carrier_unknown"), "{why}");
    // Whoever asked goes on with it himself.
    carrier.answers(500);
    pays("P-4", 0, true).await;
    assert!(stands(&app, "looks").await.0, "it is looked for");
    let left: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_tasks.task WHERE input->>'parcel' = 'P-4'",
            &[],
        )
        .await;
    assert_eq!(left, [0]);
}

#[tokio::test]
async fn somebody_who_waits_for_the_answer_is_told_what_came_of_it() {
    let carrier = Receiver::start().await;
    let settings = [
        ("APP_TEST_CARRIER_URL", carrier.url.as_str()),
        ("APP_TEST_CARRIER_KEY", "our-key"),
    ];
    let app = TestApp::start(app(), &settings).await;
    let ann = app.person("ann").await;
    let price = |double: bool| {
        ann.get(if double {
            "/api/price?double=true"
        } else {
            "/api/price?double=false"
        })
    };
    carrier.answers_with(200, "12.50");
    assert_eq!(price(false).await.ok()["price"], "12.50");
    assert_eq!(carrier.take()[0].headers["authorization"], "Bearer our-key");
    for (status, double, told) in [
        (404, false, (422, "carrier_refused")),
        (500, true, (502, "carrier_unknown")),
        (429, true, (503, "carrier_away")),
        (500, false, (503, "carrier_away")),
    ] {
        carrier.answers_with(status, "for our-key only");
        let got = price(double).await;
        assert_eq!((got.status, got.code()), told, "{status}");
        assert!(
            !got.body.to_string().contains("only"),
            "what it said is not told"
        );
        assert_eq!(carrier.take().len(), 1, "nor is it asked again by itself");
    }
    let nowhere = TestApp::start(self::app(), &[]).await;
    let ann = nowhere.person("ann").await;
    let got = ann.get("/api/price?double=false").await;
    assert_eq!(got.code(), "app_test_carrier_url_not_set");
}

#[tokio::test]
async fn a_partner_whose_address_is_not_set_is_refused_at_once() {
    let app = TestApp::start(app(), &[]).await;
    let ann = app.person("ann").await;
    ann.post("/api/labels", json!({"parcel": "P-9"})).await.ok();
    app.work().await;
    let (stopped, why) = stands(&app, "P-9").await;
    assert!(
        stopped && why.contains("app_test_carrier_url_not_set"),
        "{why}"
    );
}

#[tokio::test]
async fn one_partner_put_in_twice_does_not_start() {
    none_begins([(
        app().partner(CARRIER),
        "the partner carrier is put in twice",
    )])
    .await;
}
