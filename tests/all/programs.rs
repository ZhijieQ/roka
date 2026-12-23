//! Another program run by a task (`roka::programs`): in a folder of its own, without our secrets, its lines heard as they come, and
//! ended with all it began where it takes too much, too long, or the task is over.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::Mutex, time::Duration};

use roka::{
    EnvSetting,
    prelude::*,
    programs::{Limits, Program, run},
};
use roka_testing::{TestApp, json};

const SHELL_AT: EnvSetting = EnvSetting::new("APP_TEST_SHELL", "Where a shell is").optional();
const SHELL: Program = Program::new("shell", SHELL_AT);

#[derive(Serialize, Deserialize, Schema)]
struct Runs {
    script: String,
}

/// What it said, line by line, how it ended, and what it left in its folder.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn heard() -> Vec<String> {
    std::mem::take(&mut *HEARD.lock().unwrap())
}

impl Task for Runs {
    const NAME: &'static str = "runs.script";
    const WITHIN: Duration = Duration::from_secs(4);
    const AGAIN: &'static [Duration] = &[];

    async fn run(self, job: Job) -> Result<()> {
        let folder = job.scratch(1 << 20)?;
        let words = futures_util::stream::iter([Ok("some "), Ok("words")]);
        folder.put("in.txt", words).await?;
        HEARD
            .lock()
            .unwrap()
            .push(folder.path().display().to_string());
        let limits = Limits::new(Duration::from_secs(2), 100 << 20);
        let args = ["-c", &self.script, "shell", "it's; $(one) \"argument\""];
        let mut running = run(&job, &SHELL, &folder, args, limits)?;
        let mut done = 0;
        while let Some(line) = running.line().await? {
            HEARD.lock().unwrap().push(line);
            done += 1;
            job.step(done, 3, &()).await?;
        }
        let ended = running.ended().await?;
        let made = std::fs::read_to_string(folder.path().join("out.txt")).unwrap_or_default();
        HEARD.lock().unwrap().push(made);
        ended.ok()
    }
}

async fn puts_in(tx: Tx, Json(runs): Json<Runs>) -> Result<()> {
    tx.enqueue(runs)
}

async fn with_shell() -> TestApp {
    let module = Module::new("runs")
        .task::<Runs>()
        .routes([post("/api/runs", SIGNED_IN, puts_in)]);
    let app = App::new("runs", "0.1.0").program(SHELL).module(module);
    TestApp::start(app, &[("APP_TEST_SHELL", "/bin/sh")]).await
}

/// Runs it, and says what became of the task: empty where it was done.
async fn runs(app: &TestApp, script: &str) -> String {
    let admin = app.admin().await;
    admin
        .post("/api/runs", json!({"script": script}))
        .await
        .ok();
    app.work().await;
    let failed: Vec<String> = app
        .sql(
            "SELECT failed FROM roka_tasks.task WHERE stopped ORDER BY id",
            &[],
        )
        .await;
    failed.into_iter().next_back().unwrap_or_default()
}

/// Whether a program with this among its arguments is there still.
fn is_there(said: &str) -> bool {
    let all = std::fs::read_dir("/proc").unwrap();
    all.filter_map(|one| std::fs::read(one.ok()?.path().join("cmdline")).ok())
        .any(|line| String::from_utf8_lossy(&line).contains(said))
}

#[tokio::test]
async fn a_program_works_in_a_folder_of_its_own_and_is_heard_as_it_goes() {
    let app = with_shell().await;
    let script = "echo one; cat in.txt; echo; echo \"$1\"; tr a-z A-Z <in.txt >out.txt; env | grep -c APP_ >&2 || true";
    assert_eq!(runs(&app, script).await, "");
    let heard = heard();
    assert_eq!(
        heard[1..],
        [
            "one",
            "some words",
            "it's; $(one) \"argument\"",
            "SOME WORDS"
        ]
    );
    assert!(!std::path::Path::new(&heard[0]).exists(), "it is gone");
}

#[tokio::test]
async fn one_that_did_not_go_well_says_why() {
    let app = with_shell().await;
    let why = runs(&app, "echo no such codec >&2; exit 3").await;
    assert!(why.contains("shell ended with 3: no such codec"), "{why}");
}

#[tokio::test]
async fn one_that_takes_too_much_is_ended_with_all_it_began() {
    let app = with_shell().await;
    for (script, why) in [
        // Of another that it began, and says nothing more.
        ("sleep 61.25 & wait", "longer than"),
        (
            "echo x; sleep 61.25 & head -c 3000000 /dev/zero >a & wait",
            "on the disk",
        ),
        (
            "sleep 61.25 & x=$(head -c 150000000 /dev/zero | tr '\\0' a); sleep 1",
            "of memory",
        ),
    ] {
        let said = runs(&app, script).await;
        assert!(
            said.contains("shell_over_limits") && said.contains(why),
            "{script}: {said}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!is_there("61.25"), "{script}");
    }
}
