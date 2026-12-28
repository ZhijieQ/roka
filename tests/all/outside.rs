#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use axum::http::{Request, Response};
use jiff::civil::time;
use roka::{
    EnvSetting, Program, Settings,
    outside::Answers,
    partners::{self, Asked, No, Partner, Twice},
    prelude::*,
    streams::{Kept, Streams},
};
use roka_testing::{Client, Receiver, SignedDuration, TestApp, Value, json};

const URL: EnvSetting = EnvSetting::new("APP_TEST_PAYS_URL", "Where it is paid").optional();
const KEY: EnvSetting = EnvSetting::new("APP_TEST_PAYS_KEY", "What it knows us by")
    .secret()
    .optional();
const PAYS: Partner = Partner::new("pays", URL)
    .key(KEY)
    .within(Duration::from_millis(400));
const MUTE_URL: EnvSetting =
    EnvSetting::new("APP_TEST_MUTE_URL", "Has no simulated side").optional();
const MUTE: Partner = Partner::new("mute", MUTE_URL);

#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}
impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Serialize, Deserialize)]
struct Pay {
    order: String,
}
impl Task for Pay {
    const NAME: &'static str = "orders.pay";
    async fn run(self, job: Job) -> Result<()> {
        let body = json!({"order": self.order});
        partners::post(&job, &PAYS, "/payments", &self.order, &body)
            .await
            .map(drop)
    }
}

#[derive(Serialize, Deserialize)]
struct PayLater {
    order: String,
}
impl Task for PayLater {
    const NAME: &'static str = "orders.pay_later";
    async fn run(self, job: Job) -> Result<()> {
        let order = &self.order;
        job.transaction(|tx| async move {
            tx.enqueue(Pay {
                order: order.clone(),
            })
        })
        .await
    }
}

#[derive(Serialize, Deserialize)]
struct AskMute;
impl Task for AskMute {
    const NAME: &'static str = "orders.ask_mute";
    async fn run(self, job: Job) -> Result<()> {
        let request = Request::get("/x").body(())?;
        partners::ask(&job, &MUTE, Twice::Harmless, request, partners::usual)
            .await
            .map(drop)
    }
}

async fn order(tx: Tx, Path(name): Path<String>) -> Result<()> {
    tx.enqueue(Pay {
        order: name.clone(),
    })?;
    tx.enqueue(PayLater {
        order: format!("{name}, later"),
    })?;
    tx.batch("orders.all")
        .then(&Pay {
            order: format!("{name}, after"),
        })?
        .enqueue([PayLater {
            order: format!("{name}, in it"),
        }])?;
    tx.mail(Mail::to_address(
        "ann@customer.example",
        name.clone(),
        "Thank you",
    ))?;
    tx.say("orders", &name, json!({"name": name}))?;
    let id = tx.new_id();
    tx.insert(&Consignment { id, name }).await
}

async fn mute(tx: Tx) -> Result<()> {
    tx.enqueue(AskMute)
}

const NIGHTLY: &str = "orders.nightly";
const FAILS: Setting<bool> =
    Setting::new("orders.fails", "The night goes wrong", || false).for_all();
async fn nightly(due: Due) -> Result<()> {
    if due.read().await?.setting(&FAILS, None).await? {
        return Err(anyhow::anyhow!("not tonight").into());
    }
    let pay = || Pay {
        order: "nightly".to_owned(),
    };
    due.transaction(async |tx| tx.enqueue(pay())).await
}

async fn tells(tx: Tx, Path(what): Path<String>) -> Result<()> {
    tx.notify(tx.account()?, Notice::new("orders.told", what))
}

async fn answers(asked: Asked) -> Result<Response<axum::body::Bytes>, No<String>> {
    let status = if asked.answers == Answers::Refuses {
        422
    } else {
        200
    };
    Ok(Response::builder()
        .status(status)
        .body("{}".into())
        .unwrap())
}

fn app(kept: &Kept) -> App {
    let heard = Ear::new("orders", "log", |tx: Tx, all: Vec<Message>| async move {
        for one in all {
            let name = format!("heard {}", one.key_in_words()?);
            let id = tx.new_id();
            tx.insert(&Consignment { id, name }).await?;
        }
        Ok(())
    });
    App::new("outside", "0.1.0")
        .migrations(migrations!("through"))
        .partner(PAYS)
        .partner(MUTE)
        .simulates("pays", answers)
        .streams(kept.clone())
        .hear(heard)
        .notices_by_default("orders.told", &["mail"])
        .module(
            Module::new("orders")
                .notices(&["orders.told"])
                .setting(&FAILS)
                .round(Round::at(When::Daily(time(3, 0, 0, 0)), NIGHTLY, nightly))
                .resource::<Consignment>()
                .task::<Pay>()
                .task::<PayLater>()
                .task::<AskMute>()
                .routes([
                    post("/api/orders/{name}", SIGNED_IN, order),
                    post("/api/mute", SIGNED_IN, mute),
                    post("/api/tells/{what}", SIGNED_IN, tells),
                ]),
        )
}

struct Others {
    pays: Receiver,
    hook: Receiver,
    kept: Kept,
}

impl Others {
    async fn there() -> Self {
        Self {
            pays: Receiver::start().await,
            hook: Receiver::start().await,
            kept: Kept::default(),
        }
    }

    async fn start(&self, more: &[(&str, &str)]) -> TestApp {
        let allow = self.hook.allow();
        let mut settings = vec![
            ("APP_TEST_PAYS_URL", self.pays.url.as_str()),
            ("APP_TEST_PAYS_KEY", "live-key"),
            ("APP_SMTP_URL", "smtp://127.0.0.1:1"),
            ("APP_SMTP_FROM", "Shop <shop@shop.example>"),
            ("APP_STREAMS_URL", "amqp://127.0.0.1:1"),
            ("APP_OUTGOING_ALLOW", &allow),
        ];
        settings.extend(more);
        let app = TestApp::start(app(&self.kept), &settings).await;
        let admin = app.admin().await;
        let me = admin.account().await;
        let hook = json!({"url": self.hook.url, "kinds": ["consignment"], "account_id": me});
        admin.post("/api/hooks", hook).await.ok();
        app
    }

    fn came(&self) -> (Vec<String>, usize, Vec<String>) {
        let paid = self.pays.take();
        let mut paid: Vec<_> = paid
            .iter()
            .map(|got| got.headers["idempotency-key"].to_str().unwrap().to_owned())
            .collect();
        paid.sort_unstable();
        (paid, self.hook.take().len(), self.kept.said("orders"))
    }
}

async fn all_done(app: &TestApp) {
    let cx = app.context();
    let streams: Arc<Streams> = cx.shared().unwrap();
    while streams.carry(cx).await.unwrap() > 0 {}
    let untold = "SELECT count(*) FROM roka.audit a WHERE a.kind = 'consignment' AND NOT EXISTS (SELECT FROM roka_hooks.delivery d WHERE d.change_id = a.id)";
    for _ in 0..200 {
        app.program.run_round("hooks.tail").await.unwrap();
        if app.sql::<i64>(untold, &[]).await == [0] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    app.work().await;
    app.work().await;
}

fn all_real(app: &TestApp) -> Vec<bool> {
    app.mails().iter().map(|mail| !mail.simulated).collect()
}

async fn switch(admin: &Client, name: &str, simulated: bool) -> roka_testing::Answer {
    let to = json!({ "simulated": simulated });
    admin.put(&format!("/api/outside/{name}"), to).await
}

async fn stands(admin: &Client, name: &str) -> (Value, Value, Value) {
    let all = admin.get("/api/outside").await.ok();
    let mut all = all.as_array().unwrap().iter();
    let one = all.find(|one| one["name"] == name).unwrap();
    let of = |field: &str| one.get(field).cloned().unwrap_or_default();
    (of("simulated"), of("why"), of("may_switch"))
}

const TESTED: (&str, &str) = (
    "APP_TEST_ACCOUNTS",
    "pays@127.0.0.1,mail@127.0.0.1,hooks@127.0.0.1,streams@127.0.0.1",
);
const DEVELOP: (&str, &str) = ("APP_SYSTEM", "develop");
const ALL: [&str; 4] = ["pays", "mail", "hooks", "streams"];

#[tokio::test]
async fn in_a_system_for_trying_nothing_goes_to_an_address_nobody_said_is_for_tests() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP]).await;
    let admin = app.admin().await;
    admin.post("/api/orders/tea", json!({})).await.ok();
    all_done(&app).await;
    assert_eq!(others.came(), (vec![], 0, vec![]));
    assert_eq!(all_real(&app), [false]);
    let left: Vec<i64> = app.sql("SELECT count(*) FROM roka_tasks.task", &[]).await;
    assert_eq!(left, [0]);
    let heard = "SELECT name FROM through.consignment ORDER BY name";
    assert_eq!(app.sql::<String>(heard, &[]).await, ["heard tea", "tea"]);

    for name in ALL {
        let is = (json!(true), json!("not_a_test_account"), json!(false));
        assert_eq!(stands(admin, name).await, is, "{name}");
        let no = switch(admin, name, false).await;
        no.refused(422, "not_switchable");
    }
    assert_eq!(stands(admin, "mute").await.1, json!("no_address"));
    switch(admin, "nobody", false)
        .await
        .refused(404, "not_found");

    let sent = admin.get("/api/outside/pays/sent").await.ok();
    let first = &sent["data"][3];
    assert_eq!(sent["data"].as_array().unwrap().len(), 4);
    assert_eq!(first["goes_to"], "https://pays.simulated.invalid/payments");
    assert_eq!(first["said"]["headers"]["idempotency-key"], "tea");
    assert!(!sent.to_string().contains("live-key"), "{sent}");
    let sent = admin.get("/api/outside/hooks/sent").await.ok();
    let headers = &sent["data"][0]["said"]["headers"];
    assert!(headers["webhook-signature"].is_string(), "{sent}");

    let guest = app.anyone().get("/api/system").await.ok();
    let mail = json!([{"name": "mail", "why": "not_a_test_account"}]);
    assert_eq!(guest["simulated"], mail);
    let here = admin.get("/api/system").await.ok();
    let here = here["simulated"].as_array().unwrap().iter();
    let here: BTreeSet<_> = here.map(|one| one["name"].as_str().unwrap()).collect();
    let all = [
        "hooks",
        "mail",
        "mute",
        "pays",
        "provider",
        "sign_of_life",
        "streams",
    ];
    assert_eq!(here, all.into());
}

#[tokio::test]
async fn what_was_put_in_before_the_switch_never_goes_to_the_real_one() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    let refuses = json!({"answers": "refuses"});
    let how = "/api/outside/pays/answers";
    admin.put(how, refuses).await.ok();
    admin.post("/api/orders/stops", json!({})).await.ok();
    all_done(&app).await;
    let stopped = "SELECT id FROM roka_tasks.task WHERE stopped ORDER BY id";
    let stopped: Vec<i64> = app.sql(stopped, &[]).await;
    assert_eq!(stopped.len(), 4);
    admin.put(how, json!({"answers": "usual"})).await.ok();
    admin.post("/api/orders/waits", json!({})).await.ok();

    for name in ALL {
        let is = (json!(true), json!("not_switched"), json!(true));
        assert_eq!(stands(admin, name).await, is, "{name}");
        switch(admin, name, false).await.ok();
        let is = (json!(false), json!(null), json!(true));
        assert_eq!(stands(admin, name).await, is, "{name}");
    }
    for id in stopped {
        let again = format!("/api/tasks/{id}/retry");
        admin.post(&again, json!({"why": "it is well"})).await.ok();
    }
    all_done(&app).await;
    assert_eq!(others.came(), (vec![], 0, vec![]));
    assert_eq!(all_real(&app), [false, false]);
    let left: Vec<i64> = app.sql("SELECT count(*) FROM roka_tasks.task", &[]).await;
    assert_eq!(left, [0]);

    admin.post("/api/orders/goes", json!({})).await.ok();
    all_done(&app).await;
    let paid = ["goes", "goes, after", "goes, in it", "goes, later"];
    let (came, hooks, said) = others.came();
    assert_eq!(came, paid);
    assert_eq!((hooks, said), (1, vec!["goes".to_owned()]));
    assert_eq!(all_real(&app), [true]);

    switch(admin, "pays", true).await.ok();
    admin.post("/api/orders/back", json!({})).await.ok();
    all_done(&app).await;
    assert_eq!(others.came().0, Vec::<String>::new());
}

#[tokio::test]
async fn what_a_round_begins_goes_where_it_went_when_that_began_or_was_asked_for() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    app.rounds().await;
    let now = format!("/api/rounds/{NIGHTLY}/now");
    let why = json!({"why": "it is wanted now"});
    admin.post(&now, why.clone()).await.ok();
    switch(admin, "pays", false).await.ok();
    app.rounds().await;
    app.work().await;
    assert_eq!(others.came().0, Vec::<String>::new());
    admin.post(&now, why.clone()).await.ok();
    app.rounds().await;
    app.work().await;
    assert_eq!(others.came().0, ["nightly"]);

    switch(admin, "pays", true).await.ok();
    let fails = "/api/settings/orders.fails";
    admin.put(fails, json!({"value": true})).await.ok();
    admin.post(&now, why).await.ok();
    app.rounds().await;
    admin.put(fails, json!({"value": false})).await.ok();
    switch(admin, "pays", false).await.ok();
    app.later(SignedDuration::from_mins(2));
    app.rounds().await;
    app.work().await;
    assert_eq!(others.came().0, Vec::<String>::new());
    let sent = admin.get("/api/outside/pays/sent").await.ok();
    assert_eq!(sent["data"].as_array().unwrap().len(), 2, "{sent}");
}

#[tokio::test]
async fn what_waits_to_go_together_is_not_put_together_with_what_came_after_the_switch() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    for what in ["first", "second"] {
        let tells = format!("/api/tells/{what}");
        admin.post(&tells, json!({})).await.ok();
        app.work().await;
    }
    switch(admin, "mail", false).await.ok();
    admin.post("/api/tells/third", json!({})).await.ok();
    app.work().await;
    app.later(SignedDuration::from_mins(11));
    app.work().await;
    let mut went: Vec<_> = app.mails();
    went.sort_by(|a, b| a.subject.cmp(&b.subject));
    let went: Vec<_> = went
        .iter()
        .map(|mail| (mail.text.trim(), mail.simulated))
        .collect();
    assert_eq!(went, [("first", true), ("second", true), ("third", false)]);
}

#[tokio::test]
async fn a_hook_the_simulated_side_refuses_is_told_as_simulated_and_begins_anew_with_the_real_one()
{
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    let how = "/api/outside/hooks/answers";
    admin.put(how, json!({"answers": "refuses"})).await.ok();
    admin.post("/api/orders/tea", json!({})).await.ok();
    all_done(&app).await;
    let failing = "SELECT count(*) FROM roka_hooks.hook WHERE failing_since IS NOT NULL";
    assert_eq!(app.sql::<i64>(failing, &[]).await, [1]);
    app.later(SignedDuration::from_hours(2));
    app.program.run_round("watch.look").await.unwrap();
    app.work().await;
    let seen = admin.get("/api/watch").await.ok();
    let hooks = seen["things"].as_array().unwrap();
    let hooks = hooks.iter().find(|one| one["name"] == "roka.watch.hooks");
    let trouble = &hooks.unwrap()["troubles"][0];
    assert_eq!(trouble["simulated"], true, "{trouble}");
    let told = admin.get("/api/me/notices").await.ok().to_string();
    assert!(told.contains("(this is simulated)"), "{told}");

    switch(admin, "hooks", false).await.ok();
    assert_eq!(app.sql::<i64>(failing, &[]).await, [0]);
    app.later(SignedDuration::from_hours(2));
    all_done(&app).await;
    assert_eq!(app.sql::<i64>(failing, &[]).await, [0]);
    assert_eq!(others.came().1, 0);
    admin.post("/api/orders/salt", json!({})).await.ok();
    all_done(&app).await;
    assert_eq!(others.came().1, 1);
}

#[tokio::test]
async fn it_is_asked_for_with_the_connection_one_has() {
    let others = Others::there().await;
    let app = others
        .start(&[DEVELOP, TESTED, ("APP_DB_MAX_CONNS", "2")])
        .await;
    let admin = app.admin().await;
    let all = async {
        switch(admin, "pays", false).await.ok();
        admin.get("/api/system").await.ok();
    };
    let done = tokio::time::timeout(Duration::from_secs(10), all).await;
    assert!(done.is_ok(), "it waits for a second connection");
    assert_eq!(stands(admin, "pays").await.0, json!(false));
}

#[tokio::test]
async fn another_key_or_address_behind_a_switched_one_is_simulated_again() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    switch(admin, "pays", false).await.ok();
    let other = app
        .again(
            self::app(&others.kept),
            &[("APP_TEST_PAYS_KEY", "another-key")],
        )
        .await;
    let is = (json!(true), json!("altered"), json!(true));
    let there = other
        .anyone()
        .signed_in("admin@example.test", roka_testing::PASSWORD);
    assert_eq!(stands(&there.await, "pays").await, is);
    other
        .admin()
        .await
        .post("/api/orders/tea", json!({}))
        .await
        .ok();
    all_done(&other).await;
    assert_eq!(others.came().0, Vec::<String>::new());
}

#[tokio::test]
async fn in_the_real_system_an_instance_with_the_old_settings_sends_nothing_either() {
    let others = Others::there().await;
    let old = others.start(&[]).await;
    let admin = old.admin().await;
    assert_eq!(
        stands(admin, "pays").await,
        (json!(false), json!(null), json!(false))
    );
    switch(admin, "pays", true)
        .await
        .refused(422, "not_switchable");
    admin
        .get("/api/outside/pays/sent")
        .await
        .refused(404, "not_found");
    admin.post("/api/orders/before", json!({})).await.ok();

    let new = old
        .again(app(&others.kept), &[("APP_SIMULATED", "pays")])
        .await;
    let is = (json!(true), json!("by_deployment"), json!(false));
    assert_eq!(stands(new.admin().await, "pays").await, is);
    all_done(&old).await;
    assert_eq!(others.came().0, Vec::<String>::new());
    let is = (json!(true), json!("was_by_deployment"), json!(true));
    assert_eq!(stands(admin, "pays").await, is);
    admin.post("/api/orders/between", json!({})).await.ok();

    switch(admin, "pays", false).await.ok();
    all_done(&old).await;
    assert_eq!(others.came().0, Vec::<String>::new());
    admin.post("/api/orders/after", json!({})).await.ok();
    all_done(&new).await;
    assert_eq!(others.came().0, Vec::<String>::new());
    admin.post("/api/orders/real", json!({})).await.ok();
    all_done(&old).await;
    assert_eq!(others.came().0.len(), 4);
}

#[tokio::test]
async fn each_way_to_answer_is_met_as_from_the_real_one() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP]).await;
    let admin = app.admin().await;
    for name in ["pays", "mail", "streams"] {
        let how = format!("/api/outside/{name}/answers");
        admin.put(&how, json!({"answers": "twice"})).await.ok();
    }
    admin.post("/api/orders/twice", json!({})).await.ok();
    all_done(&app).await;
    assert_eq!(app.mails().len(), 2);
    let heard = "SELECT count(*) FROM through.consignment WHERE name = 'heard twice'";
    assert_eq!(app.sql::<i64>(heard, &[]).await, [1]);

    let how = "/api/outside/pays/answers";
    let failed = "SELECT failed FROM roka_tasks.task WHERE input ->> 'order' = $1";
    for (answers, says) in [("slow", None), ("silent", Some("took too long"))] {
        admin.put(how, json!({"answers": answers})).await.ok();
        let order = format!("/api/orders/{answers}");
        admin.post(&order, json!({})).await.ok();
        all_done(&app).await;
        let failed: Vec<String> = app.sql(failed, &[&answers]).await;
        assert_eq!(failed.len(), usize::from(says.is_some()), "{answers}");
        assert!(
            says.is_none_or(|says| failed[0].contains(says)),
            "{failed:?}"
        );
    }
    admin.post("/api/mute", json!({})).await.ok();
    all_done(&app).await;
    let failed = "SELECT failed FROM roka_tasks.task WHERE name = 'orders.ask_mute' AND stopped";
    let failed: Vec<String> = app.sql(failed, &[]).await;
    assert!(failed[0].contains("mute_not_simulated"), "{failed:?}");
}

#[tokio::test]
async fn a_reset_leaves_nothing_waiting_and_the_switch_as_it_is() {
    let others = Others::there().await;
    let app = others.start(&[DEVELOP, TESTED]).await;
    let admin = app.admin().await;
    admin.post("/api/orders/tea", json!({})).await.ok();
    all_done(&app).await;
    switch(admin, "pays", false).await.ok();
    admin.post("/api/orders/salt", json!({})).await.ok();
    admin.post("/api/system/reset", json!({})).await.ok();
    all_done(&app).await;
    assert_eq!(others.came().0, Vec::<String>::new());
    let sent = admin.get("/api/outside/pays/sent").await.ok();
    assert_eq!(sent["data"], json!([]));
    assert_eq!(stands(admin, "pays").await.0, json!(false));
}

#[tokio::test]
async fn what_is_written_wrongly_does_not_start() {
    let app = TestApp::start(app(&Kept::default()), &[]).await;
    let starts = async |more: &[(&str, &str)]| -> Result<(), String> {
        let given: Vec<_> = app.settings().to_vec();
        let get = |name: &str| {
            let more = more.iter().find(|(n, _)| *n == name);
            let given = given.iter().rev().find(|(n, _)| n == name);
            more.map(|(_, v)| (*v).to_owned())
                .or_else(|| given.map(|(_, v)| v.clone()))
        };
        let own = self::app(&Kept::default());
        let settings = Settings::read(&get, own.own_settings())?;
        let program = Program::new(own, settings).await;
        program.map(drop).map_err(|wrong| format!("{wrong:#}"))
    };
    starts(&[("APP_SIMULATED", "pays, mail")]).await.unwrap();
    for (wrong, says) in [
        (&[("APP_SIMULATED", "pay")][..], "there is no service pay;"),
        (&[TESTED], "APP_TEST_ACCOUNTS is of a system for trying"),
        (
            &[DEVELOP, ("APP_SIMULATED", "pays")],
            "APP_SIMULATED is of the real system",
        ),
        (
            &[DEVELOP, ("APP_TEST_ACCOUNTS", "mails@x.example")],
            "there is no service mails;",
        ),
        (
            &[DEVELOP, ("APP_TEST_ACCOUNTS", "mail")],
            "APP_TEST_ACCOUNTS",
        ),
    ] {
        let said = starts(wrong).await.unwrap_err();
        assert!(said.contains(says), "{said}");
    }
}
