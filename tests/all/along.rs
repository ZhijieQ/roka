//! A kind seen through the record it points to (`along`): a task is seen by the members of its team while it is open. Who
//! belongs where is a rule over the data as it is, not shares to keep in step: one who joins sees at once, one who leaves no more,
//! and a task that closes goes out of sight. The same rule lists, counts, searches, opens, locks and tells of changes.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Client, TestApp, Value, json};

const MANAGE: Permission = Permission::new("teams.manage", "Manage the teams");
const MANAGER: Role = Role::new("manager", "Manages the teams", &[MANAGE]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Team {
    id: Id<Team>,
    name: String,
}

impl Resource for Team {
    const NAME: &'static str = "team";
    const TABLE: &'static str = "through.team";
    fn visible() -> Rule<Self> {
        may(MANAGE).or(through_only(
            Member::team_id,
            Member::account_id.is_caller(),
        ))
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Member {
    id: Id<Member>,
    team_id: Id<Team>,
    account_id: Id<Account>,
}

impl Resource for Member {
    const NAME: &'static str = "member";
    const TABLE: &'static str = "through.member";
    fn visible() -> Rule<Self> {
        may(MANAGE).or(Member::account_id.is_caller())
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Task {
    id: Id<Task>,
    team_id: Id<Team>,
    title: String,
    state: String,
}

impl Resource for Task {
    const NAME: &'static str = "task";
    const TABLE: &'static str = "through.task";
    /// Managers see all; a member sees the open tasks of his team, and not by managing: by being in it.
    fn visible() -> Rule<Self> {
        may(MANAGE).or(along_only(
            Task::team_id,
            through_only(Member::team_id, Member::account_id.is_caller()),
        )
        .and(Task::state.is("open".to_owned())))
    }
}

async fn read(db: Reader, Path(id): Path<Id<Task>>) -> Result<Json<Task>> {
    Ok(Json(db.find(id).await?))
}

#[derive(Deserialize, Schema)]
struct Title {
    title: String,
}

async fn rename(tx: Tx, Path(id): Path<Id<Task>>, Json(input): Json<Title>) -> Result<()> {
    let mut task: Task = tx.lock(id, Task::visible()).await?;
    task.title = input.title;
    tx.save(&mut task).await
}

fn teams() -> App {
    App::new("along", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("teams")
                .resource::<Team>()
                .resource::<Member>()
                .resource::<Task>()
                .role(MANAGER)
                .routes([
                    list(
                        "/api/tasks",
                        SIGNED_IN,
                        Listing::<Task>::new().sort(Task::title).search(Task::title),
                    ),
                    get("/api/tasks/{id}", SIGNED_IN, read),
                    post("/api/tasks/{id}/rename", SIGNED_IN, rename),
                ]),
        )
}

fn titles(listed: &Value) -> Vec<String> {
    listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn what_lets_one_see_the_record_pointed_to_is_no_permission_over_this_one() {
    let rule = Task::visible();
    assert_eq!(rule.permissions(), [MANAGE]);
    assert!(rule.via().contains(&MANAGE));
    assert_eq!(rule.searched(), [("through.member", "team_id")]);
    assert_eq!(rule.broken(), None);
}

#[tokio::test]
async fn a_task_is_seen_by_the_members_of_its_team_while_it_is_open_in_every_way_it_is_read() {
    let app = TestApp::start(teams(), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    let db = app.owner_connection().await;
    let (red, blue) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    for (id, name) in [(red, "red"), (blue, "blue")] {
        db.execute("INSERT INTO through.team VALUES ($1, $2)", &[&id, &name])
            .await
            .unwrap();
    }
    let ann_id: uuid::Uuid = ann.account().await.parse().unwrap();
    let membership = uuid::Uuid::new_v4();
    db.execute(
        "INSERT INTO through.member VALUES ($1, $2, $3)",
        &[&membership, &red, &ann_id],
    )
    .await
    .unwrap();
    let task = |team: uuid::Uuid, title: &'static str, state: &'static str| {
        let db = &db;
        async move {
            let id = uuid::Uuid::new_v4();
            db.execute(
                "INSERT INTO through.task VALUES ($1, $2, $3, $4)",
                &[&id, &team, &title, &state],
            )
            .await
            .unwrap();
            id
        }
    };
    let paint = task(red, "paint the door", "open").await;
    let done = task(red, "paint the wall", "done").await;
    let other = task(blue, "paint the fence", "open").await;
    // listed, counted and searched alike
    let listed = ann.get("/api/tasks?sort=title").await.ok();
    assert_eq!(titles(&listed), ["paint the door"]);
    assert_eq!(listed["total"], json!(1));
    assert_eq!(
        titles(&ann.get("/api/tasks?search=paint").await.ok()),
        ["paint the door"]
    );
    // opened and locked alike: what is not his is not there
    ann.get(&format!("/api/tasks/{paint}")).await.ok();
    for hidden in [done, other] {
        ann.get(&format!("/api/tasks/{hidden}"))
            .await
            .refused(404, "not_found");
        ann.post(
            &format!("/api/tasks/{hidden}/rename"),
            json!({"title": "mine now"}),
        )
        .await
        .refused(404, "not_found");
    }
    ann.post(
        &format!("/api/tasks/{paint}/rename"),
        json!({"title": "paint the red door"}),
    )
    .await
    .ok();
    // nobody else; bob joins blue and sees its task at once, no share to make
    assert_eq!(
        titles(&bob.get("/api/tasks").await.ok()),
        Vec::<String>::new()
    );
    let bob_id: uuid::Uuid = bob.account().await.parse().unwrap();
    db.execute(
        "INSERT INTO through.member VALUES ($1, $2, $3)",
        &[&uuid::Uuid::new_v4(), &blue, &bob_id],
    )
    .await
    .unwrap();
    assert_eq!(
        titles(&bob.get("/api/tasks").await.ok()),
        ["paint the fence"]
    );
    // ann leaves red, and sees nothing of it any more
    db.execute("DELETE FROM through.member WHERE id = $1", &[&membership])
        .await
        .unwrap();
    assert_eq!(
        titles(&ann.get("/api/tasks").await.ok()),
        Vec::<String>::new()
    );
    ann.get(&format!("/api/tasks/{paint}"))
        .await
        .refused(404, "not_found");
}

/// Waits for the changes after `after` until `done` holds.
async fn changes(c: &Client, after: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    for _ in 0..100 {
        let got = c
            .get(&format!("/api/changes?kinds=task&after={after}"))
            .await
            .ok();
        let data = got["data"].as_array().unwrap().clone();
        if done(&data) {
            return data;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("what was waited for did not come");
}

#[tokio::test]
async fn whoever_fetches_the_changes_learns_only_of_the_tasks_of_his_team() {
    let app = TestApp::start(teams(), &[]).await;
    let (ann, boss) = (app.person("ann").await, app.person("boss").await);
    app.grant(&boss.account().await, "manager", None).await;
    let db = app.owner_connection().await;
    let (red, blue) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    for (id, name) in [(red, "red"), (blue, "blue")] {
        db.execute("INSERT INTO through.team VALUES ($1, $2)", &[&id, &name])
            .await
            .unwrap();
    }
    let ann_id: uuid::Uuid = ann.account().await.parse().unwrap();
    db.execute(
        "INSERT INTO through.member VALUES ($1, $2, $3)",
        &[&uuid::Uuid::new_v4(), &red, &ann_id],
    )
    .await
    .unwrap();
    let (mine, theirs) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    for (id, team) in [(mine, red), (theirs, blue)] {
        db.execute(
            "INSERT INTO through.task VALUES ($1, $2, 'a task', 'open')",
            &[&id, &team],
        )
        .await
        .unwrap();
    }
    let start = |c: &Client| {
        let c = c.clone();
        async move {
            c.get("/api/changes?kinds=task").await.ok()["after"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (from_ann, from_boss) = (start(&ann).await, start(&boss).await);
    for id in [mine, theirs] {
        boss.post(
            &format!("/api/tasks/{id}/rename"),
            json!({"title": "renamed"}),
        )
        .await
        .ok();
    }
    let boss_saw = changes(&boss, &from_boss, |all| all.len() >= 2).await;
    assert_eq!(boss_saw.len(), 2, "{boss_saw:?}");
    let ann_saw = changes(&ann, &from_ann, |all| !all.is_empty()).await;
    let ids: Vec<&Value> = ann_saw.iter().map(|c| &c["id"]).collect();
    assert_eq!(ids, [&json!(mine)], "only the task of her team");
}
