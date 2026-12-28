//! What has to be filled in for something, asked before it is done: for this one, for whoever asks, and now. What it offers and what
//! is taken are one, and whoever does not see something learns by neither that it is there.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::prelude::*;
use roka_testing::{Answer, Client, TestApp};

use crate::none_begins;
use uuid::Uuid;

const BRANCH: Place = Place::new("branch");
const JOBS: Permission = Permission::new("jobs.give", "Give out the jobs").in_places(&[BRANCH]);
const SEE_JOBS: Permission = Permission::new("jobs.see", "See the jobs").in_places(&[BRANCH]);
const PLAN: Permission = Permission::new("jobs.plan", "Plan the jobs").in_places(&[BRANCH]);
const WORKERS: Permission =
    Permission::new("workers.see", "See who works there").in_places(&[BRANCH]);
const GIVER: Role = Role::new("giver", "Giver", &[JOBS, SEE_JOBS]);
const LOOKER: Role = Role::new("looker", "Looker", &[SEE_JOBS]);
const PLANNER: Role = Role::new("planner", "Planner", &[JOBS, SEE_JOBS, PLAN]);
const TEAM: Role = Role::new("team", "Team", &[WORKERS]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Worker {
    id: Id<Worker>,
    branch: Uuid,
    name: String,
    away: bool,
}
impl Resource for Worker {
    const NAME: &'static str = "worker";
    const TABLE: &'static str = "through.worker";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Worker::branch)]
    }
    fn visible() -> Rule<Self> {
        may(WORKERS)
    }
    fn label() -> Option<Label<Self>> {
        Some(Worker::name.into())
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Tool {
    id: Id<Tool>,
    branch: Uuid,
    name: String,
}
impl Resource for Tool {
    const NAME: &'static str = "tool";
    const TABLE: &'static str = "through.tool";
    fn visible() -> Rule<Self> {
        anyone()
    }
    fn label() -> Option<Label<Self>> {
        Some(Tool::name.into())
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Job {
    id: Id<Job>,
    branch: Uuid,
    title: String,
    closed: bool,
    hours: i32,
    /// For whoever plans it, and no other.
    ceiling: Option<i32>,
    worker: Option<Ref<Worker>>,
    version: i64,
}
impl Resource for Job {
    const NAME: &'static str = "job";
    const TABLE: &'static str = "through.job";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Job::branch)]
    }
    fn visible() -> Rule<Self> {
        may(SEE_JOBS)
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Job::ceiling, may(PLAN))]
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![giving()]
    }
    fn version() -> Option<Column<Self, i64>> {
        Some(Job::version)
    }
}
fn giving() -> Operation<Job> {
    Operation::new("give", may(JOBS))
        .when(Job::closed.is(false), "job_closed")
        .only("urgent", may(PLAN))
}

#[derive(Debug, Serialize, Deserialize, Schema, Fields)]
struct Needed {
    tool: Id<Tool>,
    count: i32,
}

#[derive(Debug, Serialize, Deserialize, Schema, Fields)]
struct Give {
    to: Id<Worker>,
    hours: i32,
    #[check(length = ..=20)]
    note: Option<String>,
    /// Why it takes so long: where it does.
    reason: Option<String>,
    urgent: Option<bool>,
    #[serde(default)]
    needs: Vec<Needed>,
}

impl Asks for Give {
    type Of = Job;
    fn operation() -> Operation<Job> {
        giving()
    }
    async fn form(form: &mut Form<Self>, job: &Job, _: &Reader) -> Result<()> {
        check(job.title != "nothing", "nothing_to_do")?;
        let here = Worker::branch.is(job.branch).and(Worker::away.is(false));
        form.among(Give::to, here)
            .least(Give::hours, 1)
            .most(Give::hours, job.ceiling.unwrap_or(40).min(40))
            .usual(Give::hours, job.hours)
            .count(Give::needs, 0..=3)
            .each(Give::needs, |needed| {
                needed
                    .among(Needed::tool, Tool::branch.is(job.branch))
                    .least(Needed::count, 1)
                    .usual(Needed::count, 1);
            });
        if let Some(worker) = &job.worker {
            form.usual(Give::to, worker.id);
        }
        if form.given(Give::hours).is_some_and(|hours: i32| hours > 8) {
            form.required(Give::reason);
        } else {
            form.not_asked(Give::reason);
        }
        Ok(())
    }
}

async fn read(db: Reader, Path(id): Path<Id<Job>>) -> Result<Json<Job>> {
    Ok(Json(db.find(id).await?))
}

async fn give(tx: Tx, Path(id): Path<Id<Job>>, Json(input): Json<Give>) -> Result<Json<Job>> {
    let mut job = tx.lock_for(id, &input).await?;
    job.worker = Some(input.to.into());
    job.hours = input.hours;
    tx.save(&mut job).await?;
    Ok(Json(job))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Size {
    Small,
    Large,
    Huge,
}

#[derive(Debug, Serialize, Deserialize, Schema, Fields)]
struct Begin {
    #[form(answered_for)]
    branch: Uuid,
    #[check(length = 1..)]
    title: String,
    worker: Option<Id<Worker>>,
    resting: Option<Id<Worker>>,
    size: Option<Size>,
    #[check(range = 1..)]
    #[form(answered_for)]
    budget: Option<Money>,
}
impl Asks for Begin {
    type Of = New;
    async fn form(form: &mut Form<Self>, _: &New, _: &Reader) -> Result<()> {
        // Whose workers these are hangs on where it is.
        let branch: Uuid = form.given(Begin::branch).unwrap_or_default();
        form.among(Begin::worker, Worker::branch.is(branch))
            .one_of(Begin::size, [Size::Small, Size::Large])
            .not_now(
                Begin::size,
                Size::Large,
                roka::core::WhyNot::new("yard_full").telling("until", "2026-05-04"),
            )
            .most(Begin::budget, Money::new(5_000, "EUR"));
        if let Some(resting) = form.given::<_, Id<Worker>>(Begin::resting) {
            form.not_now(Begin::worker, resting, "resting");
        }
        Ok(())
    }
}
async fn begin(tx: Tx, Json(input): Json<Begin>) -> Result<Created<Job>> {
    tx.require(JOBS, BRANCH.at(input.branch))?;
    tx.fits(&input).await?;
    let job = Job {
        id: tx.new_id(),
        branch: input.branch,
        title: input.title,
        closed: false,
        hours: 1,
        ceiling: None,
        worker: input.worker.map(Ref::from),
        version: 1,
    };
    tx.insert(&job).await?;
    Ok(Created(job))
}

fn jobs() -> Module {
    Module::new("jobs")
        .resource::<Worker>()
        .resource::<Tool>()
        .resource::<Job>()
        .place(BRANCH)
        .role(GIVER)
        .role(LOOKER)
        .role(PLANNER)
        .role(TEAM)
}
fn app(module: Module) -> App {
    App::new("jobs", "0.1.0")
        .migrations(migrations!("through"))
        .module(module)
}
fn system() -> App {
    app(jobs().routes([
        post("/api/jobs/{id}/give", SIGNED_IN, give)
            .asks::<Give>()
            .refuses(&["nothing_to_do"]),
        get("/api/jobs/{id}", SIGNED_IN, read),
        post("/api/jobs", JOBS, begin).asks::<Begin>(),
    ]))
}

const SOON: Duration = Duration::from_secs(5);

/// Two branches, a worker and a tool of each, one more in the north who is away, and a job in the north.
struct Yard {
    app: TestApp,
    north: Uuid,
    south: Uuid,
    /// Of the north, of the south, and the one who is away.
    workers: [Uuid; 3],
    tools: [Uuid; 2],
    job: Uuid,
}

impl Yard {
    async fn open() -> Self {
        let app = TestApp::start(system(), &[]).await;
        let [north, south, n, s, away, t, u, job] = [(); 8].map(|()| Uuid::new_v4());
        app.sql::<i32>(
            "WITH w AS (INSERT INTO through.worker VALUES ($3, $1, 'Nora', false), ($4, $2, 'Sam', false), ($5, $1, 'Ann', true)),
               t AS (INSERT INTO through.tool VALUES ($6, $1, 'Saw'), ($7, $2, 'Axe'))
             INSERT INTO through.job (id, branch, title, hours, ceiling) VALUES ($8, $1, 'Roof', 6, 12) RETURNING 1",
            &[&north, &south, &n, &s, &away, &t, &u, &job],
        )
        .await;
        Self {
            app,
            north,
            south,
            workers: [n, s, away],
            tools: [t, u],
            job,
        }
    }
    /// Somebody new with these roles in a branch.
    async fn with(&self, name: &str, roles: &[&str], branch: Uuid) -> Client {
        let one = self.app.person(name).await;
        self.grant(&one, roles, branch).await;
        one
    }
    async fn grant(&self, one: &Client, roles: &[&str], branch: Uuid) {
        let account = one.account().await;
        for role in roles {
            let at = branch.to_string();
            self.app.grant(&account, role, Some(("branch", &at))).await;
        }
    }
    fn at(&self) -> String {
        format!("/api/jobs/{}/give", self.job)
    }
    fn form(&self) -> String {
        format!("{}/form", self.at())
    }
    /// Changes the job behind the back of the program, and tells of it.
    async fn job_is(&self, set: &str) {
        let sql = format!("UPDATE through.job SET {set} WHERE id = $1 RETURNING 1");
        self.app.sql::<i32>(&sql, &[&self.job]).await;
        self.tell("job", self.job);
    }
    fn tell(&self, kind: &'static str, id: Uuid) {
        let both = [Topic::new(kind), Topic::of(kind, id)];
        self.app.context().events.tell(both);
    }
}

/// What it was refused with, without what is another for every request.
#[track_caller]
fn no(answer: Answer, status: u16, code: &str) -> Value {
    answer.refused(status, code);
    let mut said = answer.body;
    said.as_object_mut().unwrap().remove("trace");
    said
}

/// One field of a form.
fn field<'a>(form: &'a Value, name: &str) -> &'a Value {
    let all = form["fields"].as_array().unwrap();
    all.iter()
        .find(|field| field["name"] == name)
        .unwrap_or(&Value::Null)
}

#[tokio::test]
async fn a_form_says_of_each_field_what_can_stand_there() {
    let yard = Yard::open().await;
    let [nora, ..] = yard.workers;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let form = one.get(&yard.form()).await.ok();
    assert_eq!(
        form,
        json!({"can": true, "fields": [
            {"name": "to", "type": "id", "of": "worker", "required": true, "options": [{"value": nora, "label": "Nora"}]},
            {"name": "hours", "type": "integer", "required": true, "again": true, "least": 1, "most": 40, "usual": 6},
            {"name": "note", "type": "text", "required": false, "length": {"most": 20}},
            {"name": "needs", "type": "row", "required": false, "many": true, "count": {"most": 3}, "fields": [
                {"name": "tool", "type": "id", "of": "tool", "required": true, "options": [{"value": yard.tools[0], "label": "Saw"}]},
                {"name": "count", "type": "integer", "required": true, "least": 1, "usual": 1},
            ]},
        ]})
    );
    // What stands in a field that says `again` changes what else is asked.
    let form = one
        .get(&format!("{}?given.hours=9", yard.form()))
        .await
        .ok();
    assert_eq!(field(&form, "reason")["required"], true);
    // He is still writing: what cannot be there is as if nothing were.
    let form = one.get(&format!("{}?given.hours=", yard.form())).await.ok();
    assert!(field(&form, "reason").is_null());
    let answer = one.get(&format!("{}?hours=9", yard.form())).await;
    answer.refused(400, "query_invalid");

    // Done as it was asked, it is done.
    let sent = json!({"to": nora, "hours": 9, "reason": "steep", "needs": [{"tool": yard.tools[0], "count": 2}]});
    let job = one.post(&yard.at(), sent).await.ok();
    assert_eq!(job["worker"]["label"], "Nora");
    // Whom it is given to already stands there, by his name.
    let form = one.get(&yard.form()).await.ok();
    assert_eq!(field(&form, "to")["usual"], json!(nora));
    assert_eq!(
        form["labels"],
        json!({"worker": {nora.to_string(): "Nora"}})
    );
}

/// Each field that is not as the form has it is told, and nothing is done.
#[tokio::test]
async fn what_no_form_would_have_offered_is_not_taken() {
    let yard = Yard::open().await;
    let [nora, _, away] = yard.workers;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let row = |tool: Uuid, count: i32| json!({"tool": tool, "count": count});
    let sent =
        json!({"to": away, "hours": 41, "needs": [row(yard.tools[0], 1), row(yard.tools[1], 0)]});
    let refusal = no(one.post(&yard.at(), sent).await, 422, "input_invalid");
    assert_eq!(
        sorted(&refusal["faults"]),
        sorted(&json!([
            {"field": "hours", "code": "too_large"},
            {"field": "reason", "code": "required"},
            {"field": "needs.1.count", "code": "too_small", "values": {"least": 1}},
            {"field": "needs.1.tool", "code": "not_among"},
            {"field": "to", "code": "not_among"},
        ]))
    );
    let many = vec![row(yard.tools[0], 1); 4];
    let sent = json!({"to": nora, "hours": 2, "reason": "none", "needs": many});
    let refusal = no(one.post(&yard.at(), sent).await, 422, "input_invalid");
    assert_eq!(
        sorted(&refusal["faults"]),
        sorted(&json!([
            {"field": "needs", "code": "too_long", "values": {"most": 3}},
            {"field": "reason", "code": "not_asked"},
        ]))
    );
    let sql = "SELECT hours FROM through.job WHERE id = $1";
    assert_eq!(yard.app.sql::<i32>(sql, &[&yard.job]).await, [6]);
}

fn sorted(faults: &Value) -> Vec<String> {
    let mut all: Vec<_> = faults
        .as_array()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    all.sort();
    all
}

/// Two look at one job. What one does not see he learns neither by what he can choose from, nor by a search, nor by what he is refused with.
#[tokio::test]
async fn whom_he_does_not_see_he_is_not_told_of() {
    let yard = Yard::open().await;
    let [nora, sam, away] = yard.workers;
    let all = yard.with("all", &["planner", "team"], yard.north).await;
    let some = yard.with("some", &["giver"], yard.north).await;
    yard.grant(&some, &["team"], yard.south).await;
    let sql = "UPDATE through.job SET worker = $1 RETURNING 1";
    yard.app.sql::<i32>(sql, &[&nora]).await;

    let form = all.get(&yard.form()).await.ok();
    assert_eq!(
        field(&form, "to")["options"],
        json!([{"value": nora, "label": "Nora"}])
    );
    assert_eq!(field(&form, "to")["usual"], json!(nora));
    assert_eq!(field(&form, "hours")["most"], 12);
    assert_eq!(field(&form, "urgent")["type"], "boolean");

    for query in ["", "?like.to=No", "?like.to=Sam"] {
        let form = some.get(&format!("{}{query}", yard.form())).await.ok();
        // He sees Sam, who is not of the job's branch, and does not see Nora, who is.
        assert_eq!(field(&form, "to")["options"], json!([]), "{query}");
        assert!(field(&form, "to")["more"].is_null() && field(&form, "to")["usual"].is_null());
        assert!(field(&form, "urgent").is_null());
        let said = form.to_string();
        assert!(
            !said.contains(&nora.to_string()) && !said.contains("Nora"),
            "{said}"
        );
        // A bound worked out of what he does not see is not told: he is asked for what he would be without it.
        assert_eq!(field(&form, "hours")["most"], 40);
    }

    // One he does not see, one that is away, one that is not there: word for word the same.
    let mut said = Vec::new();
    for to in [nora, away, sam, Uuid::new_v4()] {
        let sent = json!({"to": to, "hours": 2});
        said.push(no(some.post(&yard.at(), sent).await, 422, "input_invalid"));
    }
    assert!(said.windows(2).all(|two| two[0] == two[1]), "{said:?}");
    assert_eq!(
        said[0]["faults"],
        json!([{"field": "to", "code": "not_among"}])
    );

    // What is kept from him is kept to all the same, and he is not told how much it is.
    let sent = json!({"to": nora, "hours": 13, "reason": "steep"});
    let refusal = no(
        some.post(&yard.at(), sent.clone()).await,
        422,
        "input_invalid",
    );
    assert!(
        refusal["faults"]
            .as_array()
            .unwrap()
            .contains(&json!({"field": "hours", "code": "too_large"}))
    );
    assert!(!refusal.to_string().contains("12"), "{refusal}");
    let refusal = no(all.post(&yard.at(), sent).await, 422, "input_invalid");
    assert_eq!(
        refusal["faults"],
        json!([{"field": "hours", "code": "too_large", "values": {"most": 12}}])
    );
    // What is only for some is refused of others, without a word of the code that does it.
    yard.grant(&some, &["team"], yard.north).await;
    let sent = json!({"to": nora, "hours": 2, "urgent": true});
    some.post(&yard.at(), sent.clone())
        .await
        .refused(403, "not_allowed");
    all.post(&yard.at(), sent).await.ok();
}

/// What is in the way is told as where he does it; who may not do it, or does not see it, hears the same as there.
#[tokio::test]
async fn a_form_says_why_it_cannot_be_done_now() {
    let yard = Yard::open().await;
    let [nora, ..] = yard.workers;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let looks = yard.with("looks", &["looker"], yard.north).await;
    let far = yard.with("far", &["giver", "team"], yard.south).await;
    let sent = json!({"to": nora, "hours": 2});

    looks.get(&yard.form()).await.refused(403, "not_allowed");
    looks
        .post(&yard.at(), sent.clone())
        .await
        .refused(403, "not_allowed");
    let gone = format!("/api/jobs/{}/give/form", Uuid::new_v4());
    let unseen = no(far.get(&yard.form()).await, 404, "not_found");
    let nothing = no(far.get(&gone).await, 404, "not_found");
    assert_eq!(unseen, nothing);
    far.get("/api/jobs/7/give/form")
        .await
        .refused(404, "not_found");

    // By what the operation needs, and by what the form finds.
    for (set, code) in [
        ("closed = true", "job_closed"),
        ("closed = false, title = 'nothing'", "nothing_to_do"),
    ] {
        yard.job_is(set).await;
        let form = one.get(&yard.form()).await.ok();
        assert_eq!((&form["can"], &form["code"]), (&json!(false), &json!(code)));
        one.post(&yard.at(), sent.clone()).await.refused(422, code);
    }
    // It cannot be done, and what would be asked is told all the same as far as it was come to.
    yard.job_is("title = 'Roof', closed = true").await;
    let form = one.get(&yard.form()).await.ok();
    assert_eq!(field(&form, "to")["options"][0]["label"], "Nora");
}

/// Something new: there is no record yet, and who makes it needs the permission where it will be.
#[tokio::test]
async fn what_is_made_is_asked_for_too() {
    let yard = Yard::open().await;
    let [nora, sam, _] = yard.workers;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let looks = yard.with("looks", &["looker"], yard.north).await;
    looks
        .get("/api/jobs/form")
        .await
        .refused(403, "not_allowed");
    let form = one.get("/api/jobs/form").await.ok();
    assert_eq!(field(&form, "branch")["again"], true);
    for (name, is) in [
        ("branch", json!(true)),
        ("budget", json!(true)),
        ("title", Value::Null),
    ] {
        assert_eq!(field(&form, name)["answered_for"], is, "{name}");
    }
    assert_eq!(field(&form, "worker")["options"], json!([]));
    let at = |branch| format!("/api/jobs/form?given.branch={branch}");
    let form = one.get(&at(yard.north)).await.ok();
    let options = field(&form, "worker")["options"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    // He sees none of the south, and is not told that there are some.
    let form = one.get(&at(yard.south)).await.ok();
    assert_eq!(field(&form, "worker")["options"], json!([]));
    let job = |worker| json!({"branch": yard.north, "title": "Wall", "worker": worker});
    let refusal = no(one.post("/api/jobs", job(sam)).await, 422, "input_invalid");
    assert_eq!(
        refusal["faults"],
        json!([{"field": "worker", "code": "not_among"}])
    );
    // Some of the words, and an amount in one currency.
    let full = json!({"value": "large", "code": "yard_full", "values": {"until": "2026-05-04"}});
    assert_eq!(
        field(&form, "size")["options"],
        json!([{"value": "small"}, full])
    );
    // One of the records that cannot be chosen now stands there with the reason, and is refused all the same.
    let path = format!("{}&given.resting={nora}", at(yard.north));
    let resting = one.get(&path).await.ok();
    let options = field(&resting, "worker")["options"].as_array().unwrap();
    let of = |id: Uuid| {
        options
            .iter()
            .find(|one| one["value"] == json!(id))
            .unwrap()
    };
    assert_eq!((options.len(), &of(nora)["code"]), (2, &json!("resting")));
    assert!(options.iter().filter(|one| one["code"].is_null()).count() == 1);
    let mut sent = job(nora);
    sent["resting"] = json!(nora);
    let refusal = no(one.post("/api/jobs", sent).await, 422, "input_invalid");
    assert_eq!(
        refusal["faults"],
        json!([{"field": "worker", "code": "not_among"}])
    );
    let most = json!({"amount": 5000, "currency": "EUR"});
    assert_eq!(field(&form, "budget")["most"], most);
    // What is written at the field holds in any currency.
    assert_eq!(field(&form, "budget")["least"], json!({"amount": 1}));
    for (budget, fault) in [
        (
            json!({"amount": 5001, "currency": "EUR"}),
            json!({"field": "budget", "code": "too_large", "values": {"most": most}}),
        ),
        (
            json!({"amount": 1, "currency": "USD"}),
            json!({"field": "budget", "code": "invalid"}),
        ),
    ] {
        let mut sent = job(nora);
        sent["budget"] = budget;
        sent["size"] = json!(if fault["code"] == "invalid" {
            "large"
        } else {
            "huge"
        });
        let refusal = no(one.post("/api/jobs", sent).await, 422, "input_invalid");
        let of_size = json!({"field": "size", "code": "not_among"});
        assert_eq!(sorted(&refusal["faults"]), sorted(&json!([fault, of_size])));
    }
    let mut sent = job(nora);
    sent["budget"] = most;
    sent["size"] = json!("small");
    let made = one.post_with_key("/api/jobs", sent.clone(), "k1").await;
    assert_eq!(made.status, 201, "{}", made.body);
    // The same again has the same answer, though it could not be chosen any more.
    let sql = "UPDATE through.worker SET branch = $1 WHERE id = $2 RETURNING 1";
    yard.app.sql::<i32>(sql, &[&yard.south, &nora]).await;
    let again = one.post_with_key("/api/jobs", sent, "k1").await;
    assert_eq!((again.status, &again.body["id"]), (201, &made.body["id"]));
}

/// The form on the screen goes with what it is about, and with what whoever looks may see.
#[tokio::test]
async fn an_open_form_follows_what_changes_and_who_may_see_it() {
    let yard = Yard::open().await;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let account = one.account().await;
    let mut open = one.live(&yard.form()).await;
    let first = open.next(SOON).await.unwrap();
    assert_eq!(field(&first, "to")["options"].as_array().unwrap().len(), 1);

    // Another can be chosen.
    let sql = "UPDATE through.worker SET away = false WHERE id = $1 RETURNING 1";
    yard.app.sql::<i32>(sql, &[&yard.workers[2]]).await;
    yard.tell("worker", yard.workers[2]);
    let then = open.next(SOON).await.unwrap();
    let options = &field(&then, "to")["options"];
    assert_eq!(
        (&options[0]["label"], &options[1]["label"]),
        (&json!("Ann"), &json!("Nora"))
    );

    yard.job_is("closed = true").await;
    assert_eq!(open.next(SOON).await.unwrap()["code"], "job_closed");

    // Whom he may see no more is gone from it.
    yard.app.revoke(&account, "team").await;
    let then = open.next(SOON).await.unwrap();
    assert_eq!(field(&then, "to")["options"], json!([]));
    assert!(!then.to_string().contains("Nora"), "{then}");
    // And he hears that it is not his to do any more.
    yard.app.revoke(&account, "giver").await;
    assert!(open.next(SOON).await.is_none());
}

/// However many there are to choose from, and however many fields choose: one trip for all of that, and one to check what came.
#[tokio::test]
async fn a_form_over_very_many_is_one_trip_more() {
    let yard = Yard::open().await;
    yard.app
        .sql::<i64>(
            "WITH w AS (INSERT INTO through.worker SELECT gen_random_uuid(), CASE WHEN n % 2 = 0 THEN $1::uuid ELSE $2 END, 'Worker ' || lpad(n::text, 6, '0') FROM generate_series(1, 100000) n),
               t AS (INSERT INTO through.tool SELECT gen_random_uuid(), $1, 'Tool ' || n FROM generate_series(1, 10000) n RETURNING 1)
             SELECT count(*) FROM t",
            &[&yard.north, &yard.south],
        )
        .await;
    let owner = yard.app.owner_connection().await;
    owner
        .batch_execute("ANALYZE through.worker; ANALYZE through.tool")
        .await
        .unwrap();
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    yard.app.hears(&yard.app).await;
    let trips = async |path: &str| {
        // Once before: who he is, and what the database makes of the statement, is known then.
        one.get(path).await.ok();
        let before = yard.app.trips();
        let began = std::time::Instant::now();
        let form = one.get(path).await.ok();
        (yard.app.trips() - before, began.elapsed(), form)
    };
    let (alone, ..) = trips(&format!("/api/jobs/{}", yard.job)).await;
    let (many, took, form) = trips(&yard.form()).await;
    let to = field(&form, "to");
    assert_eq!(to["options"].as_array().unwrap().len(), 200);
    assert_eq!(to["more"], true);
    assert_eq!(field(&form, "needs")["fields"][0]["more"], true);
    assert_eq!(many, alone + 1, "the job, and all there is to choose from");
    assert!(took < Duration::from_secs(1), "{took:?}");
    // One far down is found by some of its letters, and one of the other branch is not.
    let (few, _, form) = trips(&format!("{}?like.to=099998", yard.form())).await;
    let options = field(&form, "to")["options"].as_array().unwrap();
    assert_eq!((few, options.len()), (many, 1));
    let (_, _, form) = trips(&format!("{}?like.to=099999", yard.form())).await;
    assert_eq!(field(&form, "to")["options"], json!([]));

    // Checking three fields that choose is one trip, as for one.
    let to = options[0]["value"].clone();
    let with = async |needs: Value| {
        let before = yard.app.trips();
        let sent = json!({"to": to, "hours": 2, "needs": needs});
        one.post(&yard.at(), sent).await.ok();
        yard.app.trips() - before
    };
    with(json!([])).await;
    let saw = json!({"tool": yard.tools[0], "count": 1});
    let less = with(json!([])).await;
    let more = with(json!([saw, saw, saw])).await;
    assert_eq!(less, more);
    println!("a form {many} trips, {took:?}; the job alone {alone}; doing it {more}");
}

/// Neither the audit nor a page that shows the interface takes the form for the thing itself.
#[tokio::test]
async fn a_form_does_nothing_and_is_described() {
    let yard = Yard::open().await;
    let one = yard.with("one", &["giver", "team"], yard.north).await;
    let kept = "SELECT count(*) FROM roka.audit";
    let before = yard.app.sql::<i64>(kept, &[]).await;
    one.get(&yard.form()).await.ok();
    assert_eq!(yard.app.sql::<i64>(kept, &[]).await, before);
    let all = yard.app.admin().await.get("/api/openapi.json").await.ok();
    let form = &all["paths"]["/api/jobs/{id}/give/form"]["get"];
    assert_eq!(form["operationId"], "jobs.post_jobs_id_give_form", "{form}");
    let names: Vec<_> = form["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    for name in [
        "id",
        "given.hours",
        "given.urgent",
        "like.to",
        "like.needs.tool",
    ] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    assert!(!names.contains(&"given.needs"));

    // And a page asks for it by its types.
    let program = roka::Program::described(system()).await.unwrap();
    let client = program.client().unwrap();
    for line in [
        "'GET /api/jobs/{id}/give/form': {",
        "\"like.needs.tool\"?: string | undefined;",
        "\"given.hours\"?: number | undefined;",
        "gives: AskedForm;",
        "fields?: AskedField[] | undefined;",
        "\n  'POST /api/jobs/{id}/give',\n",
    ] {
        assert!(client.contains(line), "{line}: {client}");
    }
}

/// Where somebody answers for what is chosen, the page is told so; and nothing can be said to stand there usually.
#[tokio::test]
async fn what_somebody_answers_for_is_not_chosen_for_him() {
    #[derive(Debug, Serialize, Deserialize, Schema, Fields)]
    struct Pay {
        #[form(answered_for)]
        amount: Money,
        tip: Money,
    }
    impl Asks for Pay {
        type Of = Job;
        fn operation() -> Operation<Job> {
            giving()
        }
        async fn form(form: &mut Form<Self>, job: &Job, _: &Reader) -> Result<()> {
            let usual = Money::new(5, "EUR");
            form.usual(Pay::tip, usual.clone());
            if job.closed {
                form.usual(Pay::amount, usual);
            }
            Ok(())
        }
    }
    async fn pay(tx: Tx, Path(id): Path<Id<Job>>, Json(input): Json<Pay>) -> Result<()> {
        tx.lock_for(id, &input).await?;
        Ok(())
    }
    let route = post("/api/jobs/{id}/give", SIGNED_IN, pay).asks::<Pay>();
    let app = TestApp::start(app(jobs().routes([route])), &[]).await;
    let [branch, open, closed] = [(); 3].map(|()| Uuid::new_v4());
    let sql = "INSERT INTO through.job (id, branch, title, hours, closed) VALUES ($1, $3, 'Roof', 6, false), ($2, $3, 'Roof', 6, true) RETURNING 1";
    app.sql::<i32>(sql, &[&open, &closed, &branch]).await;
    let one = app.person("one").await;
    app.grant(&one.account().await, "giver", None).await;
    let form = |id| format!("/api/jobs/{id}/give/form");
    let asked = one.get(&form(open)).await.ok();
    assert_eq!(field(&asked, "amount")["answered_for"], true);
    assert!(field(&asked, "tip")["answered_for"].is_null());
    let answer = one.get(&form(closed)).await;
    assert_eq!(answer.status, 500, "{}", answer.body);
    let cause = answer.body["cause"].as_str().unwrap();
    assert!(cause.contains("somebody answers for amount"), "{cause}");

    // Both are the same money, and what is said of one is said beside it.
    let all = app.admin().await.get("/api/openapi.json").await.ok();
    let of = &all["components"]["schemas"]["Pay"]["properties"];
    assert_eq!(of["amount"]["$ref"], of["tip"]["$ref"]);
    assert_eq!(of["amount"]["x-answered-for"], true);
}

/// Code that takes what was sent and never asks its form would let through what no page offers.
#[tokio::test]
async fn who_forgets_to_ask_the_form_does_nothing() {
    async fn forgets(tx: Tx, Path(id): Path<Id<Job>>, Json(input): Json<Give>) -> Result<()> {
        let mut job = tx.lock(id, giving().given([])).await?;
        job.hours = input.hours;
        tx.save(&mut job).await?;
        Ok(())
    }
    let route = post("/api/jobs/{id}/give", SIGNED_IN, forgets)
        .asks::<Give>()
        .refuses(&["nothing_to_do"]);
    let app = TestApp::start(app(jobs().routes([route])), &[]).await;
    let [branch, job] = [(); 2].map(|()| Uuid::new_v4());
    let sql =
        "INSERT INTO through.job (id, branch, title, hours) VALUES ($1, $2, 'Roof', 6) RETURNING 1";
    app.sql::<i32>(sql, &[&job, &branch]).await;
    let one = app.person("one").await;
    app.grant(&one.account().await, "giver", None).await;
    let sent = json!({"to": Uuid::new_v4(), "hours": 7});
    let answer = one.post(&format!("/api/jobs/{job}/give"), sent).await;
    assert_eq!(answer.status, 500, "{}", answer.body);
    let cause = answer.body["cause"].as_str().unwrap();
    assert!(cause.contains("never asked whether"), "{cause}");
    let sql = "SELECT hours FROM through.job WHERE id = $1";
    assert_eq!(app.sql::<i32>(sql, &[&job]).await, [6]);
}

#[tokio::test]
async fn a_form_that_is_not_of_its_operation_does_not_start() {
    let with = |route: Route| app(jobs().routes([route]));
    none_begins([
        (
            with(post("/api/jobs/{id}/give", SIGNED_IN, give).asks::<Begin>()),
            "that is not what it takes as Json",
        ),
        (
            with(post("/api/jobs/{id}/hand", SIGNED_IN, give).asks::<Give>()),
            "its form says that it does \"give\"",
        ),
    ])
    .await;
}
