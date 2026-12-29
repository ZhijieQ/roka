//! A field that names another record is answered with what that one is called, and to whom does not see it with nothing: not its id
//! nor its label, not by a filter, not in the history nor in a file.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::prelude::*;
use roka_testing::{Client, Live, TestApp};

use crate::none_begins;
use uuid::Uuid;

const BRANCH: Place = Place::new("branch");
const ERRANDS: Permission =
    Permission::new("errands.see", "See the errands of a branch").in_places(&[BRANCH]);
const CLIENTS: Permission =
    Permission::new("clients.see", "See the clients of a branch").in_places(&[BRANCH]);
const CODES: Permission = Permission::new(
    "clients.codes",
    "See the clients of a branch by their codes",
)
.in_places(&[BRANCH]);
const HELPERS: Permission =
    Permission::new("helpers.see", "See who helps in a branch").in_places(&[BRANCH]);
const ERRANDS_ROLE: Role = Role::new("errands", "Errands", &[ERRANDS]);
const CLIENTS_ROLE: Role = Role::new("clients", "Clients", &[CLIENTS]);
const CODES_ROLE: Role = Role::new("codes", "Codes of clients", &[CODES]);
const HELPERS_ROLE: Role = Role::new("helpers", "Helpers", &[HELPERS]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Customer {
    id: Id<Customer>,
    branch: Uuid,
    code: String,
    name: String,
}
impl Resource for Customer {
    const NAME: &'static str = "client";
    const TABLE: &'static str = "through.client";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Customer::branch)]
    }
    fn visible() -> Rule<Self> {
        may(CLIENTS).or(may(CODES))
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![covered(Customer::name, may(CLIENTS))]
    }
    fn label() -> Option<Label<Self>> {
        Some(Label::of(Customer::code).and(Customer::name))
    }
}

/// Whoever helps: his id is that of his account.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Helper {
    id: Id<Helper>,
    branch: Uuid,
    name: String,
}
impl Resource for Helper {
    const NAME: &'static str = "helper";
    const TABLE: &'static str = "through.helper";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Helper::branch)]
    }
    fn visible() -> Rule<Self> {
        may(HELPERS)
    }
    fn label() -> Option<Label<Self>> {
        Some(Helper::name.into())
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Errand {
    id: Id<Errand>,
    branch: Uuid,
    client: Ref<Customer>,
    helper: Option<Ref<Helper>>,
    what: String,
    version: i64,
}
impl Resource for Errand {
    const NAME: &'static str = "errand";
    const TABLE: &'static str = "through.errand";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Errand::branch)]
    }
    fn visible() -> Rule<Self> {
        may(ERRANDS)
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![changing()]
    }
    fn history() -> Option<Rule<Self>> {
        Some(may(ERRANDS))
    }
    fn version() -> Option<Column<Self, i64>> {
        Some(Errand::version)
    }
}

/// The same, by bare ids, for who brings the names together himself.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Trip {
    id: Id<Errand>,
    branch: Uuid,
    client: Id<Customer>,
    helper: Option<Id<Account>>,
}
impl Resource for Trip {
    const NAME: &'static str = "trip";
    const TABLE: &'static str = "through.errand";
    const SHOWN_ONLY: bool = true;
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Trip::branch)]
    }
    fn visible() -> Rule<Self> {
        may(ERRANDS)
    }
}
fn changing() -> Operation<Errand> {
    Operation::new("change", may(ERRANDS))
}

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Record)]
struct Stop {
    errand_id: Id<Errand>,
    nth: i32,
    whom: Ref<Customer>,
}
impl Part for Stop {
    const TABLE: &'static str = "through.stop";
    const OF: &'static str = "errand_id";
    const ORDER_BY: &'static str = "nth";
    type Of = Errand;
}

#[derive(Serialize, Schema)]
struct Seen {
    errand: Opened<Errand>,
    stops: Vec<Stop>,
}

async fn read(db: Reader, Path(id): Path<Id<Errand>>) -> Result<Json<Seen>> {
    Ok(Json(Seen {
        errand: db.open(id).await?,
        stops: db.parts_of(id).await?,
    }))
}

#[derive(Deserialize, Schema)]
struct ErrandInput {
    client: Id<Customer>,
    helper: Option<Id<Helper>>,
    stops: Vec<Id<Customer>>,
}

async fn change(
    tx: Tx,
    Path(id): Path<Id<Errand>>,
    Json(input): Json<ErrandInput>,
) -> Result<Json<Errand>> {
    let mut errand = tx.lock(id, changing()).await?;
    errand.client = input.client.into();
    errand.helper = input.helper.map(Ref::from);
    let stops = input.stops.into_iter().zip(1..);
    let stops: Vec<_> = stops
        .map(|(client, nth)| Stop {
            errand_id: id,
            nth,
            whom: client.into(),
        })
        .collect();
    tx.replace_parts(id, &stops).await?;
    tx.save(&mut errand).await?;
    Ok(Json(errand))
}

/// Named by what is no one transaction.
async fn by_visit(visit: Visit, Path(id): Path<Id<Errand>>) -> Result<Json<Errand>> {
    let errand = visit.reader().await?.find(id).await?;
    Ok(Json(errand))
}

fn system() -> App {
    App::new("labels", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("errands")
                .resource::<Customer>()
                .resource::<Helper>()
                .resource::<Errand>()
                .resource::<Trip>()
                .called_as::<Account, Helper>()
                .part::<Stop>()
                .place(BRANCH)
                .role(ERRANDS_ROLE)
                .role(CLIENTS_ROLE)
                .role(CODES_ROLE)
                .role(HELPERS_ROLE)
                .glance(Glance::first(
                    "errands.of",
                    SIGNED_IN,
                    Listing::<Errand>::new().filter(Errand::client),
                    "client=!00000000-0000-0000-0000-000000000000",
                    5,
                ))
                .routes([
                    list(
                        "/api/errands",
                        SIGNED_IN,
                        Listing::<Errand>::new()
                            .filter(Errand::client)
                            .filter(Errand::helper)
                            .group(Errand::client)
                            .filter_part(Stop::whom)
                            .exported("errands", 10_000),
                    )
                    .live(),
                    list("/api/trips", SIGNED_IN, Listing::<Trip>::new()).live(),
                    get("/api/errands/{id}", SIGNED_IN, read).live(),
                    get("/api/errands/{id}/by-visit", SIGNED_IN, by_visit),
                    put("/api/errands/{id}", SIGNED_IN, change),
                ]),
        )
}

const SOON: Duration = Duration::from_secs(5);

/// Two branches, each with a client, and an errand of the first branch for the client of the second, done by Hal.
struct Town {
    app: TestApp,
    north: String,
    /// Of the north, and of the south.
    clients: [String; 2],
    errand: String,
    hal: Client,
}

impl Town {
    async fn open() -> Self {
        let app = TestApp::start(system(), &[]).await;
        let [north, south, a, b, errand] = [(); 5].map(|()| Uuid::new_v4());
        let hal = app.person("hal").await;
        let h: Uuid = hal.account().await.parse().unwrap();
        app.sql::<i32>(
            "WITH c AS (INSERT INTO through.client VALUES ($1, $3, 'N1', 'Nora'), ($2, $4, 'S1', 'Sam') RETURNING id),
               h AS (INSERT INTO through.helper VALUES ($5, $4, 'Hal') RETURNING id),
               e AS (INSERT INTO through.errand SELECT $6, $3, $2, h.id, 'Flowers', 1 FROM h, c WHERE c.id = $2 RETURNING id),
               s AS (INSERT INTO through.stop SELECT e.id, n, i FROM e, unnest(ARRAY[1, 2], ARRAY[$1, $2]::uuid[]) stop (n, i) RETURNING nth)
             SELECT 1 FROM s LIMIT 1",
            &[&a, &b, &north, &south, &h, &errand],
        )
        .await;
        Self {
            app,
            north: north.to_string(),
            clients: [a, b].map(|id| id.to_string()),
            errand: errand.to_string(),
            hal,
        }
    }
    /// Somebody new with these roles, each in a place or over everything.
    async fn with(&self, name: &str, roles: &[(&str, Option<&str>)]) -> Client {
        let one = self.app.person(name).await;
        let account = one.account().await;
        for (role, at) in roles {
            let at = at.map(|id| ("branch", id));
            self.app.grant(&account, role, at).await;
        }
        one
    }
    async fn found(&self, by: &Client, query: &str) -> i64 {
        let page = by.get(&format!("/api/errands?{query}")).await.ok();
        assert_eq!(
            page["data"].as_array().unwrap().len() as i64,
            page["total"].as_i64().unwrap()
        );
        page["total"].as_i64().unwrap()
    }
    fn at(&self) -> String {
        format!("/api/errands/{}", self.errand)
    }
}

#[tokio::test]
async fn what_is_named_is_told_to_whom_sees_it_and_to_no_other() {
    let town = Town::open().await;
    let [nora, sam] = &town.clients;
    let h = town.hal.account().await;
    let all = ["errands", "clients", "helpers"].map(|role| (role, None));
    let all = town.with("all", &all).await;
    let north = Some(town.north.as_str());
    let some = town
        .with("some", &[("errands", north), ("clients", north)])
        .await;
    let codes = town
        .with("codes", &[("errands", None), ("codes", None)])
        .await;

    let (nora_is, sam_is) = (
        json!({"id": nora, "label": "N1 Nora"}),
        json!({"id": sam, "label": "S1 Sam"}),
    );
    let seen = all.get(&town.at()).await.ok();
    assert_eq!(seen["errand"]["client"], sam_is);
    assert_eq!(seen["errand"]["helper"], json!({"id": h, "label": "Hal"}));
    assert_eq!(seen["stops"][0]["whom"], nora_is);
    assert_eq!(seen["stops"][1]["whom"], sam_is);
    // Of what somebody does not see neither the id nor the label is there, as where nothing is named.
    let answer = some.get(&town.at()).await.ok();
    assert_eq!(answer["errand"]["client"], Value::Null);
    assert_eq!(answer["errand"]["helper"], Value::Null);
    assert_eq!(answer["errand"]["can"], json!([{"name": "change"}]));
    assert_eq!(answer["stops"][0]["whom"], nora_is);
    assert_eq!(answer["stops"][1]["whom"], Value::Null);
    for at in ["/api/errands".to_owned(), format!("{}/by-visit", town.at())] {
        let said = some.get(&at).await.ok().to_string();
        assert!(said.contains(&town.errand), "{said}");
        assert!(!said.contains(sam) && !said.contains(&h), "{said}");
        let said = all.get(&at).await.ok().to_string();
        assert!(said.contains(sam) && said.contains("S1 Sam"), "{said}");
    }
    // What of it he does not see whole is covered in what it is called too.
    let answer = codes.get(&town.at()).await.ok();
    assert_eq!(answer["errand"]["client"]["id"], json!(sam));
    let label = answer["errand"]["client"]["label"].as_str().unwrap();
    assert!(
        label.starts_with("S1 S") && !label.contains("Sam"),
        "{label}"
    );
    // Whoever is named himself is told so.
    let hal = &town.hal;
    town.app.grant(&h, "errands", None).await;
    let answer = hal.get(&town.at()).await.ok();
    assert_eq!(answer["errand"]["helper"], json!({"id": h, "label": "Hal"}));
    assert_eq!(answer["errand"]["client"], Value::Null);
}

#[tokio::test]
async fn a_list_tells_the_names_of_those_it_names_once_each_and_only_where_it_is_asked_to() {
    let town = Town::open().await;
    let sam = &town.clients[1];
    let h = town.hal.account().await;
    let all = ["errands", "clients", "helpers"].map(|role| (role, None));
    let all = town.with("all", &all).await;
    let some = town.with("some", &[("errands", None)]).await;
    let codes = town
        .with("codes", &[("errands", None), ("codes", None)])
        .await;
    town.app
        .sql::<i32>(
            "INSERT INTO through.errand SELECT gen_random_uuid(), branch, client, helper, 'Bread', 1 FROM through.errand RETURNING 1",
            &[],
        )
        .await;
    let at = "/api/trips?tells=names";
    let trips = |told: &Value| told["data"].as_array().unwrap().len();
    let told = all.get(at).await.ok();
    assert_eq!(
        (trips(&told), &told["names"]),
        (
            2,
            &json!({"client": {sam: "S1 Sam"}, "helper": {&h: "Hal"}})
        )
    );
    assert!(all.get("/api/trips").await.ok().get("names").is_none());
    // He sees the trips; of whom they are for and who makes them he sees nobody, and what he sees covered stays covered.
    let told = some.get(at).await.ok();
    assert_eq!((trips(&told), &told["names"]), (2, &json!({})));
    let told = codes.get(at).await.ok();
    let label = told["names"]["client"][sam].as_str().unwrap();
    assert!(
        label.starts_with("S1 S") && !label.contains("Sam"),
        "{label}"
    );
    assert_eq!(told["names"].get("helper"), None);
    let no = all.get("/api/trips?tells=can").await;
    no.refused(400, "query_invalid");

    let one = async || {
        let before = town.app.trips();
        all.get(at).await.ok();
        town.app.trips() - before
    };
    assert_eq!(one().await, 3, "who asks, the page, all that it names");

    let mut live = all.live(at).await;
    live.next(SOON).await.unwrap();
    town.app
        .sql::<i32>(
            "UPDATE through.client SET name = 'Samuel' WHERE code = 'S1' RETURNING 1",
            &[],
        )
        .await;
    town.app
        .context()
        .events
        .tell([Topic::of("client", sam.parse::<Uuid>().unwrap())]);
    let told = live.next(SOON).await.unwrap();
    assert_eq!(told["names"]["client"][sam], "S1 Samuel");
}

#[tokio::test]
async fn a_group_is_called_what_it_is_by_and_nothing_to_whom_does_not_see_that() {
    let town = Town::open().await;
    let [nora, sam] = &town.clients;
    town.app
        .sql::<i32>(
            "INSERT INTO through.errand SELECT gen_random_uuid(), branch, $1, helper, 'Bread', 1 FROM through.errand, generate_series(1, 2) RETURNING 1",
            &[&nora.parse::<Uuid>().unwrap()],
        )
        .await;
    let all = [("errands", None), ("clients", None)];
    let all = town.with("all", &all).await;
    let some = [("errands", None), ("clients", Some(town.north.as_str()))];
    let some = town.with("some", &some).await;
    let groups = async |by: &Client| -> Vec<(Value, Value)> {
        let answer = by.get("/api/errands?group=client").await.ok();
        let groups = answer["groups"].as_array().unwrap().iter();
        let mut groups: Vec<_> = groups
            .map(|one| (one["value"].clone(), one["total"].clone()))
            .collect();
        groups.sort_by_key(|(_, total)| total.as_i64());
        groups
    };
    let noras = (json!({"id": nora, "label": "N1 Nora"}), json!(2));
    let sams = (json!({"id": sam, "label": "S1 Sam"}), json!(1));
    assert_eq!(groups(&all).await, [sams, noras.clone()]);
    assert_eq!(groups(&some).await, [(Value::Null, json!(1)), noras]);
}

#[tokio::test]
async fn nothing_is_found_by_what_is_not_seen() {
    let town = Town::open().await;
    let [nora, sam] = &town.clients;
    let h = town.hal.account().await;
    let all = ["errands", "clients", "helpers"].map(|role| (role, None));
    let all = town.with("all", &all).await;
    let some = town
        .with("some", &[("errands", None), ("clients", Some(&town.north))])
        .await;
    town.app.grant(&h, "errands", None).await;
    let hal = &town.hal;
    for (query, whole, part) in [
        (format!("client={sam}"), 1, 0),
        (format!("client={sam},{nora}"), 1, 0),
        // None of these: as far as he knows it is none of them.
        (format!("client=!{sam}"), 0, 1),
        (format!("whom={sam}"), 1, 0),
        (format!("whom={nora}"), 1, 1),
        (format!("whom=!{sam}"), 0, 1),
        (format!("helper={h}"), 1, 0),
        // Whether anybody is named at all is not told either.
        ("helper=".to_owned(), 0, 1),
        ("helper=!".to_owned(), 1, 0),
        // Each has a client: those are found of whom he does not see him.
        ("client=".to_owned(), 0, 1),
        ("client=!".to_owned(), 1, 0),
    ] {
        assert_eq!(town.found(&all, &query).await, whole, "all by {query}");
        assert_eq!(town.found(&some, &query).await, part, "some by {query}");
    }
    assert_eq!(town.found(hal, &format!("helper={h}")).await, 1);
}

#[tokio::test]
async fn the_history_and_a_file_tell_no_more_than_the_record() {
    let town = Town::open().await;
    let [nora, sam] = &town.clients;
    let h = town.hal.account().await;
    let all = ["errands", "clients", "helpers"].map(|role| (role, None));
    let all = town.with("all", &all).await;
    let some = town
        .with("some", &[("errands", None), ("clients", Some(&town.north))])
        .await;
    let input = json!({"client": nora, "helper": null, "stops": [sam, nora]});
    let done = all.put(&town.at(), input).await.ok();
    assert_eq!(done["client"]["label"], "N1 Nora");
    assert_eq!(done["helper"], Value::Null);

    let at = format!("/api/history?kind=errand&record_id={}", town.errand);
    let told = all.get(&at).await.ok();
    let changes = &told["data"][0]["changes"];
    let sam_is = json!({"id": sam, "label": "S1 Sam"});
    let nora_is = json!({"id": nora, "label": "N1 Nora"});
    assert_eq!(changes["client"], json!([sam_is, nora_is]));
    assert_eq!(changes["helper"][0]["label"], "Hal");
    assert_eq!(
        changes["parts.through.stop"]["added"][0]["whom"], sam_is,
        "{changes}"
    );
    let told = some.get(&at).await.ok();
    assert_eq!(told["data"][0]["changes"]["client"], json!([null, nora_is]));
    assert!(!told.to_string().contains(sam) && !told.to_string().contains(&h));
    // What is kept in the audit is the id, whoever changed it.
    let kept: Vec<Value> = town
        .app
        .sql(
            "SELECT changes -> 'client' FROM roka.audit WHERE op = 'update' AND kind = 'errand'",
            &[],
        )
        .await;
    assert_eq!(kept, [json!([sam, nora])]);

    let csv = |by: &Client| by.copied().with_header("accept", "text/csv");
    let (_, file) = csv(&all)
        .bytes("/api/errands?columns=client:Client,what:What")
        .await;
    let file = String::from_utf8(file).unwrap();
    assert!(
        file.ends_with("Client,What\r\nN1 Nora,Flowers\r\n"),
        "{file}"
    );
    all.put(
        &town.at(),
        json!({"client": sam, "helper": null, "stops": []}),
    )
    .await
    .ok();
    let (_, file) = csv(&some).bytes("/api/errands").await;
    let file = String::from_utf8(file).unwrap();
    assert!(file.contains("Flowers") && !file.contains(sam), "{file}");
    assert!(!file.contains("Sam"), "{file}");
}

/// A row at a glance names records as the row of a list does, and what is open hears of another name and of no more seeing it.
#[tokio::test]
async fn a_glance_says_what_its_rows_name() {
    let town = Town::open().await;
    let [_, sam] = &town.clients;
    let one = town
        .with("one", &[("errands", None), ("clients", None)])
        .await;
    let account = one.account().await;
    let of = |answer: &Value| answer["glances"]["errands.of"]["value"]["data"][0]["client"].clone();
    let mut open = one.live("/api/glances?names=errands.of").await;
    let first = open.next(SOON).await.unwrap();
    assert_eq!(of(&first), json!({"id": sam, "label": "S1 Sam"}));

    town.app
        .sql::<i32>(
            "UPDATE through.client SET name = 'Samuel' WHERE code = 'S1' RETURNING 1",
            &[],
        )
        .await;
    town.app
        .context()
        .events
        .tell([Topic::of("client", sam.parse::<Uuid>().unwrap())]);
    until(&mut open, |now| of(now)["label"] == "S1 Samuel").await;

    town.app.revoke(&account, "clients").await;
    until(&mut open, |now| of(now).is_null()).await;
}

/// What is open hears at once that what it names is called otherwise, and that whoever looks may see it no more.
#[tokio::test]
async fn what_is_open_follows_what_is_named_and_who_may_see_it() {
    let town = Town::open().await;
    let [_, sam] = &town.clients;
    let one = town
        .with("one", &[("errands", None), ("clients", None)])
        .await;
    let account = one.account().await;
    let mut open = one.live(&town.at()).await;
    let mut list = one.live(&format!("/api/errands?client={sam}")).await;
    let first = open.next(SOON).await.unwrap();
    assert_eq!(first["errand"]["client"]["label"], "S1 Sam");
    assert_eq!(list.next(SOON).await.unwrap()["total"], 1);

    town.app
        .sql::<i32>(
            "UPDATE through.client SET name = 'Samuel' WHERE code = 'S1' RETURNING 1",
            &[],
        )
        .await;
    town.app
        .context()
        .events
        .tell([Topic::of("client", sam.parse::<Uuid>().unwrap())]);
    let then = open.next(SOON).await.unwrap();
    assert_eq!(then["errand"]["client"]["label"], "S1 Samuel");

    town.app.revoke(&account, "clients").await;
    let then = open.next(SOON).await.unwrap();
    assert_eq!(then["errand"]["client"], Value::Null);
    // It is asked for by what he does not see now. Each heard of the other name first.
    until(&mut list, |page| page["total"] == 0).await;
}

async fn until(open: &mut Live, so: impl Fn(&Value) -> bool) {
    while !so(&open.next(SOON).await.unwrap()) {}
}

/// A page of two hundred that names four hundred others out of a hundred thousand is one more trip than one that names none.
#[tokio::test]
async fn all_that_an_answer_names_is_asked_for_in_one_trip() {
    let town = Town::open().await;
    let north: Uuid = town.north.parse().unwrap();
    town.app
        .sql::<i64>(
            "WITH c AS (INSERT INTO through.client SELECT gen_random_uuid(), $1, 'C' || n, 'Client ' || n FROM generate_series(1, 100000) n RETURNING id),
               h AS (INSERT INTO through.helper SELECT gen_random_uuid(), $1, 'Helper ' || n FROM generate_series(1, 1000) n RETURNING id),
               hs AS (SELECT array_agg(id) AS all_of FROM h),
               e AS (INSERT INTO through.errand SELECT gen_random_uuid(), $1, c.id, hs.all_of[1 + (random() * 999)::int], 'Errand', 1 FROM c, hs RETURNING 1)
             SELECT count(*) FROM e",
            &[&north],
        )
        .await;
    town.app
        .owner_connection()
        .await
        .batch_execute("ANALYZE through.client; ANALYZE through.helper; ANALYZE through.errand")
        .await
        .unwrap();
    let at = Some(town.north.as_str());
    let all = town
        .with("all", &[("errands", at), ("clients", at), ("helpers", at)])
        .await;
    let trips = async |path: &str| {
        // Once before: who he is and what the database makes of the statement is known then.
        all.get(path).await.ok();
        let before = town.app.trips();
        let page = all.get(path).await.ok();
        (town.app.trips() - before, page)
    };
    let (one, _) = trips("/api/errands?limit=1").await;
    let began = std::time::Instant::now();
    let (many, page) = trips("/api/errands?limit=200").await;
    let took = began.elapsed();
    let rows = page["data"].as_array().unwrap();
    assert_eq!(rows.len(), 200);
    let named = |row: &Value| {
        let of = |field: &str, begins: &str| {
            let label = row[field]["label"].as_str();
            label.is_some_and(|label| label.contains(begins))
        };
        of("client", "Client ") && of("helper", "Helper ")
    };
    assert!(rows.iter().filter(|row| named(row)).count() >= 199);
    assert_eq!(many, one);
    // Nothing is named: that of the labels is not made.
    let (none, _) = trips(&format!("/api/errands?limit=200&client={}", Uuid::nil())).await;
    assert_eq!(one, none + 1, "one trip for all labels");
    assert!(one <= 4, "{one} trips");
    // By one of a hundred thousand he sees, and by one he does not.
    let client = rows[7]["client"]["id"].as_str().unwrap();
    let (trips, page) = trips(&format!("/api/errands?client={client}")).await;
    assert_eq!(page["total"], 1);
    assert!(trips <= 4, "{trips} trips");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

/// What is wrong is told before anybody asks.
#[tokio::test]
async fn an_answer_that_names_what_has_no_label_does_not_start() {
    #[derive(Clone, Debug, Serialize, Schema, Record)]
    struct Bare {
        id: Id<Bare>,
        name: String,
    }
    impl Resource for Bare {
        const NAME: &'static str = "bare";
        const TABLE: &'static str = "through.team";
        fn visible() -> Rule<Self> {
            anyone()
        }
    }
    #[derive(Serialize, Schema)]
    struct Told {
        bare: Option<Ref<Bare>>,
    }
    async fn none(_: Reader) -> Result<Json<Told>> {
        Ok(Json(Told { bare: None }))
    }
    let app = App::new("bare", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("bare")
                .resource::<Bare>()
                .routes([get("/api/bare", PUBLIC, none)]),
        );
    none_begins([(app, "Bare, which has no label")]).await;
}
