//! What a system makes at its start of the settings of its deployment (`App::share_made`), and a token another system gives for a
//! while (`roka::tokens`): got by one, used by all, got anew before it ends.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::SeqCst},
    },
    time::Duration,
};

use roka::{
    EnvSetting,
    prelude::*,
    tokens::{self, Given},
};
use roka_testing::{TestApp, json};

use crate::{none_begins, until};

const DESK_KEY: EnvSetting = EnvSetting::new("APP_TEST_DESK_KEY", "What the desk knows us by")
    .secret()
    .optional();

/// The other system, which gives tokens.
#[derive(Default)]
struct Desk {
    asked: AtomicU32,
    gave: AtomicU32,
    held: tokio::sync::Mutex<()>,
    takes: std::sync::Mutex<Duration>,
    shut: std::sync::atomic::AtomicBool,
}

impl Desk {
    async fn token(&self, key: &str) -> Result<Given> {
        self.asked.fetch_add(1, SeqCst);
        drop(self.held.lock().await);
        let takes = *self.takes.lock().unwrap();
        tokio::time::sleep(takes).await;
        if self.shut.load(SeqCst) {
            return Err(std::io::Error::other("the desk is shut").into());
        }
        let nth = self.gave.fetch_add(1, SeqCst) + 1;
        Ok(Given {
            token: format!("{key} {nth}"),
            lasts: Duration::from_hours(2),
        })
    }
}

/// Our client of it, made at the start.
struct Client {
    key: String,
    desk: Arc<Desk>,
}

struct Shares(Arc<Desk>);

#[derive(Serialize, Schema)]
struct Says {
    token: String,
}

async fn asks(visit: Visit) -> Result<Json<Says>> {
    let client = visit.context().shared::<Client>()?;
    let token = tokens::token(&visit, "desk", || client.desk.token(&client.key)).await?;
    Ok(Json(Says { token }))
}

fn app(desk: &Arc<Desk>) -> App {
    App::new("desk", "0.1.0")
        .setting(DESK_KEY)
        .share(Shares(desk.clone()))
        .share_made(|with| async move {
            let key = with
                .setting(&DESK_KEY)
                .ok_or_else(|| std::io::Error::other("no key for the desk"))?;
            Ok(Client {
                key: key.to_owned(),
                desk: with.shared::<Shares>()?.0.clone(),
            })
        })
        .module(Module::new("desk").routes([get("/api/token", SIGNED_IN, asks)]))
}

#[tokio::test]
async fn what_cannot_be_made_does_not_start() {
    none_begins([(app(&Arc::default()), "no key for the desk")]).await;
}

#[tokio::test]
async fn a_token_is_got_by_one_and_used_by_all_until_shortly_before_it_ends() {
    let desk = Arc::new(Desk::default());
    let settings = [("APP_TEST_DESK_KEY", "our-key")];
    let app = TestApp::start(app(&desk), &settings).await;
    let ann = app.person("ann").await;
    let other = app.again(self::app(&desk), &settings).await;
    let bob = other.person("bob").await;
    let later = |minutes| {
        for app in [&app, &other] {
            app.later(SignedDuration::from_mins(minutes));
        }
    };
    let token = async |who: &roka_testing::Client| {
        let said = who.get("/api/token").await.ok();
        said["token"].as_str().unwrap().to_owned()
    };
    // Both ask at once, and it takes a while: one gets it, the other waits for that one.
    *desk.takes.lock().unwrap() = Duration::from_millis(300);
    let (one, two) = tokio::join!(token(&ann), token(&bob));
    assert_eq!((&*one, &*two), ("our-key 1", "our-key 1"));
    let kept: Vec<String> = app
        .sql("SELECT encode(sealed, 'escape') FROM roka.token", &[])
        .await;
    assert!(!kept[0].contains("our-key"), "{}", kept[0]);
    // Shortly before it ends one gets another; who comes meanwhile goes on with the old one, at once.
    later(100);
    let held = desk.held.lock().await;
    let (one, two) = tokio::join!(token(&ann), async {
        until::holds("one that asks the desk", async || {
            desk.asked.load(SeqCst) == 2
        })
        .await;
        let old = tokio::time::timeout(Duration::from_secs(20), token(&bob)).await;
        drop(held);
        old.expect("he goes on with the old one")
    });
    assert_eq!((&*one, &*two), ("our-key 2", "our-key 1"));
    // The other side does not answer: the old one is good for as long as it holds.
    *desk.takes.lock().unwrap() = Duration::ZERO;
    desk.shut.store(true, SeqCst);
    later(100);
    assert_eq!(token(&ann).await, "our-key 2");
    later(30);
    assert_eq!(ann.get("/api/token").await.status, 500);
    desk.shut.store(false, SeqCst);
    assert_eq!(token(&bob).await, "our-key 3");
    assert_eq!(token(&ann).await, "our-key 3");
}

#[derive(Serialize, Deserialize)]
struct Uses {}

static USED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The desk says of the token it gave that it is none any more.
impl Task for Uses {
    const NAME: &'static str = "desk.uses";
    async fn run(self, job: Job) -> Result<()> {
        let client = job.shared::<Client>()?;
        let token = async || tokens::token(&job, "desk", || client.desk.token(&client.key)).await;
        let first = token().await?;
        tokens::not_any_more(&job, "desk", &first).await?;
        let second = token().await?;
        // Said late, of the one before: the one there is now stays.
        tokens::not_any_more(&job, "desk", &first).await?;
        let third = token().await?;
        USED.lock().unwrap().extend([first, second, third]);
        Ok(())
    }
}

async fn puts_in(tx: Tx) -> Result<()> {
    tx.enqueue(Uses {})
}

#[tokio::test]
async fn one_that_is_none_any_more_is_got_anew() {
    let module = Module::new("uses")
        .task::<Uses>()
        .routes([post("/api/uses", SIGNED_IN, puts_in)]);
    let app = app(&Arc::default()).module(module);
    let app = TestApp::start(app, &[("APP_TEST_DESK_KEY", "k")]).await;
    let ann = app.person("ann").await;
    ann.post("/api/uses", json!({})).await.ok();
    app.work().await;
    assert_eq!(*USED.lock().unwrap(), ["k 1", "k 2", "k 2"]);
}

#[tokio::test]
async fn who_found_none_just_before_another_got_it_does_not_ask_again() {
    let desk = Arc::new(Desk::default());
    let settings = [("APP_TEST_DESK_KEY", "our-key")];
    let app = TestApp::start(app(&desk), &settings).await;
    let ann = app.person("ann").await;
    // The other side answers at once: between looking for the one that is kept and asking, it was got by somebody else.
    for round in 1..=10 {
        let mut all = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let ann = ann.clone();
            all.spawn(async move { ann.get("/api/token").await.ok()["token"].clone() });
        }
        while let Some(said) = all.join_next().await {
            assert_eq!(said.unwrap(), format!("our-key {round}"));
        }
        assert_eq!(desk.gave.load(SeqCst), round);
        app.later(SignedDuration::from_mins(121));
    }
}
