#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use roka::{
    beside::{Beside, How, Runs},
    prelude::*,
    tasks::Lane,
};
use roka_testing::{Answer, Client, TestApp, Value, json};
use tokio::{sync::watch, task::JoinHandle};

use crate::until::holds;

const AT: EnvSetting = EnvSetting::new("APP_STAND_IN", "Where the stand-in is").optional();
const TOLD: EnvSetting = EnvSetting::new("APP_STAND_IN_TOLD", "What it is told of").optional();
const SOON: Runs = Runs {
    how: How::Work,
    idle: 1,
    from: None,
    to: None,
};
const STAND_IN: Beside = Beside::new("stand-in", AT, 64 << 20)
    .args(&["{socket}"])
    .env(&[TOLD])
    .runs(SOON)
    .piles_within(Duration::from_millis(300));

#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<Value>>>);

impl Heard {
    fn all(&self) -> Vec<Value> {
        self.0.lock().unwrap().clone()
    }
    fn processes(&self) -> BTreeSet<i64> {
        let all = self.all();
        all.iter()
            .filter_map(|one| one["process"].as_i64())
            .collect()
    }
}

#[derive(Serialize, Deserialize, Schema)]
struct Asks {
    path: String,
    input: i64,
    #[serde(default)]
    twice: bool,
}

impl Task for Asks {
    const NAME: &'static str = "stands.asks";
    const LANE: Lane = STAND_IN.lane();
    const WITHIN: Duration = Duration::from_mins(1);
    const AGAIN: &'static [Duration] = &[Duration::from_hours(1)];

    async fn run(self, job: Job) -> Result<()> {
        if self.twice {
            let ask = || STAND_IN.post::<_, Value>(&job, &self.path, &self.input);
            let (one, other) = tokio::join!(ask(), ask());
            job.shared::<Heard>()?
                .0
                .lock()
                .unwrap()
                .extend([one?, other?]);
            return Ok(());
        }
        let said: Value = STAND_IN.post(&job, &self.path, &self.input).await?;
        job.shared::<Heard>()?.0.lock().unwrap().push(said);
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Schema)]
struct Draws {
    #[serde(default)]
    until_told: bool,
}

impl Task for Draws {
    const NAME: &'static str = "stands.draws";
    const LANE: Lane = Lane::Own("graphics");

    async fn run(self, job: Job) -> Result<()> {
        let heard = job.shared::<Heard>()?;
        while self.until_told && !heard.all().contains(&json!("go on")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        heard.0.lock().unwrap().push(json!("drawn"));
        Ok(())
    }
}

async fn asks(tx: Tx, Json(input): Json<Asks>) -> Result<()> {
    tx.enqueue(input)
}
async fn draws(tx: Tx, Json(input): Json<Draws>) -> Result<()> {
    tx.enqueue(input)
}

fn system(heard: &Heard, beside: Beside) -> App {
    let module = Module::new("stands")
        .task::<Asks>()
        .task::<Draws>()
        .routes([
            post("/api/asks", SIGNED_IN, asks),
            post("/api/draws", SIGNED_IN, draws),
        ]);
    App::new("stands", "0.1.0")
        .share(heard.clone())
        .beside(beside)
        .module(module)
}

fn place() -> String {
    std::env::var("CARGO_BIN_EXE_stand-in").unwrap()
}

const SET: [(&str, &str); 4] = [
    ("APP_STAND_IN_TOLD", "yes"),
    ("APP_LISTEN", "127.0.0.1:0"),
    ("APP_MACHINE", "one"),
    ("APP_DRAIN", "0s"),
];

struct Serves {
    app: Arc<TestApp>,
    stop: watch::Sender<bool>,
    hand_over: watch::Sender<bool>,
    going: JoinHandle<anyhow::Result<()>>,
}

impl Serves {
    async fn begin(app: TestApp) -> Self {
        let app = Arc::new(app);
        let (stop, stops) = watch::channel(false);
        let (hand_over, hands_over) = watch::channel(false);
        let serving = app.clone();
        let going = tokio::spawn(async move {
            let told = |mut by: watch::Receiver<bool>| async move {
                let _ = by.wait_for(|is| *is).await;
            };
            let program = &serving.program;
            program.serve_until(told(stops), told(hands_over)).await
        });
        let it = Self {
            app,
            stop,
            hand_over,
            going,
        };
        let name = it.setting("APP_MACHINE");
        let sql = "SELECT count(*) FROM roka.machine_run WHERE name = $1 AND ended_at IS NULL";
        holds("it says that it is there", async || {
            it.app.sql::<i64>(sql, &[&name]).await == [1]
        })
        .await;
        it
    }

    fn setting(&self, name: &str) -> String {
        let all = self.app.settings().iter().rev();
        let found = all.clone().find(|(known, _)| known == name);
        found.unwrap().1.clone()
    }

    async fn end(self) {
        self.stop.send_replace(true);
        self.going.await.unwrap().unwrap();
    }

    async fn next(&self, heard: &Heard, beside: Beside) -> Self {
        let next = self.app.again(system(heard, beside), &[]).await;
        let run = "SELECT count(*) FROM roka.machine_run WHERE ended_at IS NULL";
        let it = Self::begin(next).await;
        holds("the next is there too", async || {
            it.app.sql::<i64>(run, &[]).await == [2]
        })
        .await;
        it
    }
}

async fn started(beside: Beside, more: &[(&str, &str)]) -> (Serves, Heard) {
    let (app, heard) = stands_with(beside, more).await;
    (Serves::begin(app).await, heard)
}

async fn stands_with(beside: Beside, more: &[(&str, &str)]) -> (TestApp, Heard) {
    let heard = Heard::default();
    let place = place();
    let set = [&SET[..], &[("APP_STAND_IN", &place)], more].concat();
    (TestApp::start(system(&heard, beside), &set).await, heard)
}

trait IsNo {
    fn is_no(&self, status: u16, code: &str) -> bool;
}
impl IsNo for Answer {
    fn is_no(&self, status: u16, code: &str) -> bool {
        (self.status, self.code()) == (status, code)
    }
}

async fn ask(by: &Client, path: &str, input: i64) {
    let what = json!({"path": path, "input": input});
    by.post("/api/asks", what).await.ok();
}

struct Holds(tempfile::TempDir);

impl Holds {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn told(&self) -> std::path::PathBuf {
        self.0.path().join("go-on")
    }
    async fn asked(&self, by: &Client) {
        ask(by, &format!("/until{}", self.told().display()), 0).await;
    }
    fn go_on(&self) {
        std::fs::write(self.told(), "").unwrap();
    }
}

async fn seen(by: &Client) -> Value {
    by.get("/api/machines").await.ok()
}

async fn here(by: &Client, machine: &str) -> Value {
    let all = seen(by).await;
    let all = all["data"].as_array().unwrap();
    let one = all.iter().find(|one| one["name"] == machine);
    one.unwrap().clone()
}

async fn stands(by: &Client) -> Value {
    here(by, "one").await["programs"][0].clone()
}

async fn at_it(by: &Client) -> i64 {
    let all = by.get("/api/programs").await.ok();
    all["data"][0]["doing"].as_i64().unwrap()
}

fn lives(process: i64) -> bool {
    std::path::Path::new(&format!("/proc/{process}/stat")).exists()
}

#[tokio::test]
async fn one_is_there_while_there_is_work_and_hears_only_what_it_is_told_of() {
    let (it, heard) = started(STAND_IN, &[]).await;
    let admin = it.app.admin().await;
    let is = stands(admin).await;
    assert_eq!((&is["ready"], &is["fits"]), (&json!(0), &json!(true)));
    ask(admin, "/job", 10).await;
    ask(admin, "/job", 10).await;
    holds("both are done", async || heard.all().len() == 2).await;
    assert_eq!(heard.processes().len(), 1);
    let both = json!({"path": "/job", "input": 50, "twice": true});
    admin.post("/api/asks", both).await.ok();
    holds("one asks twice at once", async || heard.all().len() == 4).await;
    assert_eq!(heard.all()[0]["known"], json!(["APP_STAND_IN_TOLD"]));
    holds("it is closed when there is nothing to do", async || {
        stands(admin).await["ready"] == 0
    })
    .await;
    let process = *heard.processes().first().unwrap();
    holds("and gone", async || !lives(process)).await;
    it.end().await;
}

#[tokio::test]
async fn more_come_when_work_piles_up_and_go_with_the_program() {
    let (it, heard) = started(STAND_IN.between(0, 2), &[]).await;
    let admin = it.app.admin().await;
    let many = Holds::new();
    for _ in 0..8 {
        many.asked(admin).await;
    }
    holds("two are at it", async || at_it(admin).await == 2).await;
    many.go_on();
    holds("all are done", async || heard.all().len() == 8).await;
    assert_eq!(heard.processes().len(), 2, "no more than the most");
    let last = Holds::new();
    last.asked(admin).await;
    holds("one is at it", async || at_it(admin).await == 1).await;
    it.stop.send_replace(true);
    holds("it stops", async || {
        here(admin, "one").await["state"] == "stopping"
    })
    .await;
    last.go_on();
    it.end().await;
    assert_eq!(heard.all().len(), 9, "what was in hand is finished");
    assert!(heard.processes().into_iter().all(|one| !lives(one)));
}

#[tokio::test]
async fn one_that_dies_is_begun_anew_and_what_it_had_is_tried_again() {
    let (it, heard) = started(STAND_IN, &[]).await;
    let admin = it.app.admin().await;
    ask(admin, "/die", 0).await;
    let failed = "SELECT count(*) FROM roka_tasks.task WHERE failed IS NOT NULL AND NOT stopped";
    holds("the task failed", async || {
        it.app.sql::<i64>(failed, &[]).await == [1]
    })
    .await;
    ask(admin, "/job", 0).await;
    holds("another does the next", async || heard.all().len() == 1).await;
    ask(admin, "/eat", 0).await;
    holds("one that holds too much is ended", async || {
        let why = stands(admin).await["why"].clone();
        why.as_str().is_some_and(|why| why.contains("of memory"))
    })
    .await;
    it.end().await;
}

#[tokio::test]
async fn one_that_does_not_start_is_told_of_with_what_it_said() {
    let broken = Beside {
        args: &["{socket}", "--broken"],
        ..STAND_IN
    };
    let (it, _) = started(broken, &[]).await;
    let admin = it.app.admin().await;
    ask(admin, "/job", 0).await;
    holds("it is seen not to start", async || {
        stands(admin).await["failing"] == true
    })
    .await;
    let why = stands(admin).await["why"].clone();
    assert!(
        why.as_str().unwrap().contains("it ended by itself"),
        "{why}"
    );
    it.app.program.run_round("watch.look").await.unwrap();
    let told = admin.get("/api/watch").await.ok().to_string();
    assert!(told.contains("roka.watch.programs.failing"), "{told}");
    it.end().await;
}

#[tokio::test]
async fn a_person_opens_and_closes_it_and_what_is_not_begun_waits() {
    let (it, heard) = started(STAND_IN, &[]).await;
    let admin = it.app.admin().await;
    let why = json!({"why": "a new model comes"});
    let held = Holds::new();
    held.asked(admin).await;
    holds("it is at it", async || at_it(admin).await == 1).await;
    admin
        .post("/api/programs/stand-in/off", why.clone())
        .await
        .ok();
    ask(admin, "/job", 0).await;
    holds("it takes nothing more", async || {
        let is = stands(admin).await;
        is["ready"] == 0 && is["in_hand"] == 1
    })
    .await;
    held.go_on();
    holds("it is closed", async || {
        let is = stands(admin).await;
        is["ready"] == 0 && is["in_hand"] == 0
    })
    .await;
    assert_eq!(heard.all().len(), 1, "what it had in hand is done");
    let program = admin.get("/api/programs").await.ok()["data"][0].clone();
    assert_eq!(
        (&program["on"], &program["waiting"]),
        (&json!(false), &json!(1))
    );
    admin
        .post("/api/programs/stand-in/on", why.clone())
        .await
        .ok();
    holds("the rest is done", async || heard.all().len() == 2).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(stands(admin).await["ready"], 1, "it stays open");
    let at_hours = json!({"how": "hours", "from": "20:00", "to": "06:00", "why": "at night"});
    admin
        .post("/api/programs/stand-in/how", at_hours)
        .await
        .ok();
    admin.post("/api/programs/stand-in/auto", why).await.ok();
    holds("at nine it is closed", async || {
        stands(admin).await["ready"] == 0
    })
    .await;
    it.end().await;
}

#[tokio::test]
async fn as_many_as_are_chosen_and_as_memory_lets() {
    let always = Runs {
        how: How::Always,
        ..SOON
    };
    let (it, _) = started(STAND_IN.runs(always), &[("APP_BESIDE_MEMORY", "128MB")]).await;
    let admin = it.app.admin().await;
    holds("one is there", async || stands(admin).await["ready"] == 1).await;
    let span = |least, most| {
        let programs = json!([{"name": "stand-in", "least": least, "most": most}]);
        json!({"programs": programs, "why": "much to do"})
    };
    let at = "/api/machines/one/does";
    admin.post(at, span(3, 3)).await.ok();
    holds("as many as fit", async || {
        let is = stands(admin).await;
        is["ready"] == 2 && is["fits"] == false
    })
    .await;
    admin.post(at, span(0, 0)).await.ok();
    holds("none", async || stands(admin).await["ready"] == 0).await;
    admin
        .post(at, span(2, 1))
        .await
        .refused(422, "input_invalid");
    it.end().await;
}

#[tokio::test]
async fn one_left_behind_by_a_program_that_was_killed_is_ended() {
    let folder = tempfile::tempdir().unwrap();
    let mut left = std::process::Command::new(place())
        .arg(folder.path().join("s"))
        .env("ROKA_BESIDE", "999999999.1")
        .spawn()
        .unwrap();
    let (it, _) = started(STAND_IN, &[]).await;
    holds("it is ended", async || left.try_wait().unwrap().is_some()).await;
    it.end().await;
}

#[tokio::test]
async fn what_a_machine_does_is_altered_at_once_and_the_last_is_not_taken_away() {
    let (one, heard) = started(STAND_IN, &[]).await;
    let two = one
        .app
        .again(system(&heard, STAND_IN), &[("APP_MACHINE", "two")])
        .await;
    let two = Serves::begin(two).await;
    let admin = one.app.admin().await;
    let off = |what: &str| json!({what: false, "why": "it is to reckon"});

    admin
        .post("/api/machines/one/does", off("requests"))
        .await
        .ok();
    let ready = |app: Arc<TestApp>| async move { app.anyone().get("/readyz").await };
    holds("the proxy is told", async || {
        ready(one.app.clone()).await.is_no(503, "requests_off")
    })
    .await;
    assert_eq!(ready(two.app.clone()).await.status, 200);
    let is = here(admin, "two").await;
    assert_eq!(
        (&is["last_for_requests"], &is["last_for_rounds"]),
        (&json!(true), &json!(false))
    );
    let no = admin.post("/api/machines/two/does", off("requests")).await;
    assert!(no.is_no(422, "last_for_requests"));

    let (first, then) = tokio::join!(
        admin.post("/api/machines/one/does", off("rounds")),
        admin.post("/api/machines/two/does", off("rounds")),
    );
    let refused = [first, then]
        .iter()
        .filter(|one| one.is_no(422, "last_for_rounds"))
        .count();
    assert_eq!(refused, 1, "one of two at the same time");

    admin.post("/api/draws", json!({})).await.ok();
    let nobody = seen(admin).await["nobody"].clone();
    assert_eq!(nobody, json!([{"lane": "graphics", "waiting": 1}]));
    let graphics = json!([{"name": "graphics", "places": 1}]);
    let gives = json!({"lanes": graphics, "why": "it has a card"});
    admin.post("/api/machines/two/does", gives).await.ok();
    holds("it is drawn", async || heard.all() == [json!("drawn")]).await;

    let back = json!({"why": "all as it was"});
    admin.post("/api/machines/one/usual", back).await.ok();
    holds("it takes requests again", async || {
        ready(one.app.clone()).await.status == 200
    })
    .await;
    two.end().await;
    let is = here(admin, "two").await;
    assert_eq!(
        (&is["state"], &is["lanes"][1]["name"]),
        (&json!("stopped"), &json!("graphics"))
    );
    one.end().await;
}

#[tokio::test]
async fn a_word_that_nothing_goes_by_is_told_at_the_start() {
    let heard = Heard::default();
    let app = TestApp::start(system(&heard, STAND_IN), &SET).await;
    let starts = async |does: &str| {
        let given = app.settings().to_vec();
        let get = |name: &str| {
            let given = given.iter().rev().find(|(known, _)| known == name);
            let given = given.map(|(_, value)| value.clone());
            (name == "APP_DOES").then(|| does.to_owned()).or(given)
        };
        let own = system(&heard, STAND_IN);
        let settings = roka::Settings::read(&get, own.own_settings()).unwrap();
        let made = roka::Program::new(own, settings).await;
        made.map(drop).map_err(|wrong| format!("{wrong:#}"))
    };
    starts("requests graphics=1 stand-in=2").await.unwrap();
    let wrong = starts("requests grafics=1").await.unwrap_err();
    assert!(wrong.contains("APP_DOES says grafics=1"), "{wrong}");
}

fn open_here() -> usize {
    let word = format!("ROKA_BESIDE={}.", std::process::id());
    let all = std::fs::read_dir("/proc").unwrap().flatten();
    let told = all.filter_map(|one| std::fs::read(one.path().join("environ")).ok());
    told.filter(|told| {
        let mut each = told.split(|b| *b == 0);
        each.any(|one| one.starts_with(word.as_bytes()))
    })
    .count()
}

struct MostOpen(JoinHandle<()>, watch::Receiver<usize>);

impl MostOpen {
    fn from_now() -> Self {
        let (most, seen) = watch::channel(0);
        let looks = tokio::spawn(async move {
            loop {
                let open = tokio::task::spawn_blocking(open_here).await.unwrap();
                most.send_modify(|most| *most = open.max(*most));
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Self(looks, seen)
    }
    fn seen(self) -> usize {
        self.0.abort();
        *self.1.borrow()
    }
}

const ALWAYS: Beside = STAND_IN.between(1, 1).runs(Runs {
    how: How::Always,
    ..SOON
});

#[tokio::test]
async fn whoever_takes_over_opens_its_own_once_there_is_room_and_nothing_is_done_twice() {
    let (old, heard) = started(ALWAYS, &[]).await;
    let admin = old.app.admin().await;
    holds("it is open", async || stands(admin).await["ready"] == 1).await;
    let most = MostOpen::from_now();
    let held = Holds::new();
    held.asked(admin).await;
    holds("the old one is at it", async || at_it(admin).await == 1).await;
    let new = old.next(&heard, ALWAYS).await;
    old.hand_over.send_replace(true);
    ask(admin, "/job", 0).await;
    let by = new.app.admin().await;
    holds("the old one is going", async || {
        let all = seen(by).await;
        let all = all["data"].as_array().unwrap().clone();
        all.iter().any(|one| one["state"] == "stopping")
    })
    .await;
    new.app.program.run_round("watch.look").await.unwrap();
    let told = by.get("/api/watch").await.ok().to_string();
    assert!(!told.contains("roka.watch.programs."), "{told}");
    held.go_on();
    old.going.await.unwrap().unwrap();
    holds("both are done", async || heard.all().len() == 2).await;
    assert_eq!(heard.processes().len(), 2);
    assert_eq!(most.seen(), 1);
    let all = seen(by).await;
    let all = all["data"].as_array().unwrap();
    assert_eq!((all.len(), &all[0]["state"]), (1, &json!("here")));
    let failed = "SELECT count(*) FROM roka_tasks.task WHERE failed IS NOT NULL";
    assert_eq!(new.app.sql::<i64>(failed, &[]).await, [0]);
    new.end().await;
}

#[tokio::test]
async fn what_is_beside_one_that_hands_over_goes_before_what_else_it_has_in_hand() {
    let (old, heard) = started(ALWAYS, &[("APP_DOES", "requests graphics=1 stand-in=1")]).await;
    let admin = old.app.admin().await;
    holds("it is open", async || stands(admin).await["ready"] == 1).await;
    let draws = json!({"until_told": true});
    admin.post("/api/draws", draws).await.ok();
    let doing = "SELECT count(*) FROM roka_tasks.task WHERE until IS NOT NULL";
    holds("it draws", async || {
        old.app.sql::<i64>(doing, &[]).await == [1]
    })
    .await;
    let new = old.next(&heard, ALWAYS).await;
    old.hand_over.send_replace(true);
    ask(admin, "/job", 0).await;
    holds("the new one does it", async || heard.all().len() == 1).await;
    assert!(!old.going.is_finished());
    heard.0.lock().unwrap().push(json!("go on"));
    old.going.await.unwrap().unwrap();
    assert!(heard.all().contains(&json!("drawn")));
    new.end().await;
}

#[tokio::test]
async fn where_there_is_room_for_two_the_new_one_opens_before_the_old_one_closes() {
    let two = ALWAYS.between(1, 2);
    let (old, heard) = started(two, &[("APP_BESIDE_MEMORY", "128MB")]).await;
    let admin = old.app.admin().await;
    holds("it is open", async || stands(admin).await["ready"] == 1).await;
    let new = old.next(&heard, two).await;
    holds("both are open", async || open_here() == 2).await;
    old.hand_over.send_replace(true);
    old.going.await.unwrap().unwrap();
    assert_eq!(open_here(), 1);
    new.end().await;
}

#[tokio::test]
async fn what_a_program_has_in_hand_when_the_time_is_over_is_handed_back_untried() {
    let (mut app, heard) = stands_with(ALWAYS, &[]).await;
    app.program.settings.last = Duration::from_secs(1);
    let old = Serves::begin(app).await;
    let admin = old.app.admin().await;
    holds("it is open", async || stands(admin).await["ready"] == 1).await;
    let held = Holds::new();
    held.asked(admin).await;
    holds("it is at it", async || at_it(admin).await == 1).await;
    let app = old.app.clone();
    old.end().await;
    assert_eq!((open_here(), heard.all().len()), (0, 0));
    let back =
        "SELECT count(*) FROM roka_tasks.task WHERE tries = 0 AND until IS NULL AND failed IS NULL";
    assert_eq!(app.sql::<i64>(back, &[]).await, [1]);
}
