//! What a refusal tells besides its code: the same beforehand, of what cannot be done yet, and where it is done all the same; said in
//! the description of the interface, and a mistake of the program where it is not what was said.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::{permissions::InPlaceOf, prelude::*};
use roka_testing::{Client, TestApp};
use uuid::Uuid;

const BRANCH: Place = Place::new("branch");
const TAKE: Permission =
    Permission::new("kitties.take", "Take from the kitties of a branch").in_places(&[BRANCH]);
const TAKE_MUCH: Permission =
    Permission::new("kitties.take_much", "Take much from them").in_places(&[BRANCH]);
const KEEP: Permission =
    Permission::new("kitties.keep", "Keep the kitties of a branch").in_places(&[BRANCH]);
const TAKER: Role = Role::new("taker", "Taker", &[TAKE]);
const BOSS: Role = Role::new("boss", "Boss", &[TAKE, TAKE_MUCH]);
const KEEPER: Role = Role::new("keeper", "Keeper", &[KEEP]);

/// What whoever may not take much takes at most in all.
const LITTLE: i64 = 2;

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Kitty {
    id: Id<Kitty>,
    branch: Uuid,
    shut: bool,
    left_over: Money,
    /// For whoever keeps it, and no other.
    floor: Option<i32>,
}
impl Resource for Kitty {
    const NAME: &'static str = "kitty";
    const TABLE: &'static str = "through.kitty";
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![BRANCH.in_column(Kitty::branch)]
    }
    fn visible() -> Rule<Self> {
        may(TAKE).or(may(KEEP))
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Kitty::floor, may(KEEP))]
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![taking()]
    }
}

/// How often it was taken from.
fn taken(prefix: &str) -> String {
    format!("(SELECT count(*) FROM through.taking WHERE kitty_id = {prefix}id)")
}

fn taking() -> Operation<Kitty> {
    let often = Rule::new(Vec::new(), |asked| {
        let much = asked.reach(TAKE_MUCH);
        if much.everything || !much.places.is_empty() {
            return "true".to_owned();
        }
        format!("{} < {LITTLE}", taken(asked.prefix))
    });
    let above = Rule::new(Vec::new(), |asked| {
        format!("{0}left_over > coalesce({0}floor, 0)", asked.prefix)
    });
    Operation::new("take", may(TAKE))
        .when(Kitty::shut.is(false), "kitty_shut")
        .needs(often, "too_often")
        .tells("times", Told::new::<i64, _>(|asked| [taken(asked.prefix)]))
        .tells(
            "most",
            Told::new::<i64, _>(|_| [format!("{LITTLE}::bigint")]),
        )
        .needs(above, "kitty_empty")
        .tells("left", Kitty::left_over)
        .tells("floor", Kitty::floor)
}

#[derive(Deserialize, Schema)]
struct Take {
    amount: i32,
    /// What is told, for a code that says otherwise.
    amiss: Option<String>,
}

async fn take(tx: Tx, Path(id): Path<Id<Kitty>>, Json(input): Json<Take>) -> Result<Json<Kitty>> {
    let mut kitty = tx.lock(id, taking()).await?;
    let left = kitty.left_over.amount;
    match input.amiss.as_deref() {
        Some("nothing") => return Err(refuse("over_what_is_left")),
        Some("other") => {
            return Err(refuse("over_what_is_left")
                .with("left", left)
                .with("rest", 1));
        }
        Some("unsaid") => return Err(refuse("just_no").with("left", left)),
        _ => {}
    }
    let asked = i64::from(input.amount);
    both(
        check(asked <= left, "over_what_is_left")
            .at_field("amount")
            .with("left", left),
        check(asked % 5 == 0, "not_round").at_field("amount"),
    )?;
    kitty.left_over = Money::new(left - asked, "EUR");
    tx.save(&mut kitty).await?;
    let sql = "INSERT INTO through.taking (kitty_id, amount) VALUES ($1, $2)";
    tx.execute(sql, &[&id, &input.amount]).await?;
    Ok(Json(kitty))
}

/// Is away, and whom he names takes in his place.
async fn away(tx: Tx, Json(by): Json<Id<Account>>) -> Result<()> {
    let who = InPlaceOf {
        by,
        whom: tx.account()?,
    };
    let until = tx.now() + SignedDuration::from_hours(24);
    tx.stand_in(who, &[&BOSS], tx.now(), until).await?;
    Ok(())
}

fn kitties() -> Module {
    Module::new("kitties")
        .resource::<Kitty>()
        .place(BRANCH)
        .role(TAKER)
        .role(BOSS)
        .role(KEEPER)
        .routes([
            get(
                "/api/kitties/{id}",
                SIGNED_IN,
                async |db: Reader, Path(id): Path<Id<Kitty>>| db.open(id).await.map(Json),
            )
            .live(),
            post("/api/kitties/{id}/take", SIGNED_IN, take)
                .refuses(&["not_round"])
                .refuses(&[Code::new("over_what_is_left").tells::<i64>("left")]),
            post("/api/away", SIGNED_IN, away).refuses(roka::permissions::STANDING),
        ])
}

struct Town {
    app: TestApp,
    kitty: String,
    branch: String,
}

impl Town {
    async fn open(left: i64, floor: Option<i32>) -> Self {
        let app = App::new("kitties", "0.1.0").migrations(migrations!("through"));
        let app = TestApp::start(app.module(kitties()), &[]).await;
        let (kitty, branch) = (Uuid::new_v4(), Uuid::new_v4());
        app.sql::<i32>(
            "INSERT INTO through.kitty VALUES ($1, $2, false, $3, 'EUR', $4) RETURNING 1",
            &[&kitty, &branch, &left, &floor],
        )
        .await;
        Self {
            app,
            kitty: kitty.to_string(),
            branch: branch.to_string(),
        }
    }
    async fn with(&self, name: &str, roles: &[&str]) -> Client {
        let one = self.app.person(name).await;
        let account = one.account().await;
        for role in roles {
            let at = Some(("branch", self.branch.as_str()));
            self.app.grant(&account, role, at).await;
        }
        one
    }
    fn at(&self) -> String {
        format!("/api/kitties/{}", self.kitty)
    }
    async fn can(&self, by: &Client) -> Value {
        by.get(&self.at()).await.ok()["can"].clone()
    }
    async fn takes(&self, by: &Client, amount: i32) -> roka_testing::Answer {
        let to = format!("{}/take", self.at());
        by.post(&to, json!({"amount": amount})).await
    }
}

#[tokio::test]
async fn what_is_told_beforehand_is_what_is_told_where_it_is_done_all_the_same() {
    let town = Town::open(100, Some(20)).await;
    let ann = town.with("ann", &["taker"]).await;
    let kay = town.with("kay", &["taker", "keeper"]).await;
    assert_eq!(town.can(&ann).await, json!([{"name": "take"}]));

    // What the handler finds: told with the code, and at the field beside another.
    let no = town.takes(&ann, 200).await;
    no.refused(422, "over_what_is_left");
    assert_eq!(no.body["values"], json!({"left": 100}));
    assert!(no.body["faults"][0].get("values").is_none(), "{}", no.body);

    let no = town.takes(&ann, 201).await;
    no.refused(422, "input_invalid");
    assert_eq!(
        no.body["faults"],
        json!([
            {"field": "amount", "code": "over_what_is_left", "values": {"left": 100}},
            {"field": "amount", "code": "not_round"}
        ])
    );

    town.takes(&ann, 80).await.ok();
    // At its floor: which one it is, only whoever keeps it learns.
    let left = json!({"amount": 20, "currency": "EUR"});
    let of = |floor: Value| json!({"left": left, "floor": floor});
    for (who, floor) in [(&ann, Value::Null), (&kay, json!(20))] {
        let can = town.can(who).await;
        let values = of(floor);
        assert_eq!(
            can,
            json!([{"name": "take", "code": "kitty_empty", "values": values}])
        );
        let no = town.takes(who, 5).await;
        no.refused(422, "kitty_empty");
        assert_eq!(no.body["values"], values);
    }
    // Sent again with its key it is the same answer.
    let to = format!("{}/take", town.at());
    let first = ann.post_with_key(&to, json!({"amount": 5}), "one").await;
    let again = ann.post_with_key(&to, json!({"amount": 5}), "one").await;
    assert_eq!(first.body["values"], again.body["values"]);
    assert_eq!(again.body["values"], of(Value::Null));

    // One that is not there to be done is not told of, whatever it would tell.
    let shut = "UPDATE through.kitty SET shut = true RETURNING 1";
    town.app.sql::<i32>(shut, &[]).await;
    assert_eq!(town.can(&ann).await, json!([]));
    let no = town.takes(&ann, 5).await;
    no.refused(422, "kitty_shut");
    assert!(no.body.get("values").is_none(), "{}", no.body);
}

#[tokio::test]
async fn by_the_rights_of_several_each_says_why_not() {
    let town = Town::open(20, Some(20)).await;
    let ann = town.with("ann", &["taker"]).await;
    let bob = town.with("bob", &["boss"]).await;
    let me = ann.account().await;
    let takings = "INSERT INTO through.taking (kitty_id, amount) SELECT $1::text::uuid, 1 FROM generate_series(1, 2) RETURNING 1";
    town.app.sql::<i32>(takings, &[&town.kitty]).await;
    let often = json!({"code": "too_often", "values": {"times": 2, "most": 2}});
    let mut own = often.clone();
    own["name"] = json!("take");
    assert_eq!(town.can(&ann).await, json!([own]));

    bob.post("/api/away", json!(me)).await.ok();
    // By the right of the boss he comes further: that is why, and beside it why not by his own.
    let values = json!({"left": {"amount": 20, "currency": "EUR"}, "floor": null});
    let whole =
        json!([{"name": "take", "code": "kitty_empty", "values": values, "others": [often]}]);
    assert_eq!(town.can(&ann).await, whole);
    let no = town.takes(&ann, 5).await;
    no.refused(422, "kitty_empty");
    assert_eq!(no.body["values"], values);
    assert_eq!(no.body["others"], json!([often]));

    // Where one lets him, nothing is said of the other.
    let fill = "UPDATE through.kitty SET left_over = 50 RETURNING 1";
    town.app.sql::<i32>(fill, &[]).await;
    assert_eq!(town.can(&ann).await, json!([{"name": "take"}]));
    town.takes(&ann, 5).await.ok();
}

/// While he looks, what he may do is taken from him: nothing is told of it any more.
#[tokio::test]
async fn what_is_told_goes_with_the_right() {
    let town = Town::open(20, Some(20)).await;
    let kay = town.with("kay", &["taker", "keeper"]).await;
    let mut live = kay.live(&town.at()).await;
    let soon = Duration::from_secs(5);
    let first = live.next(soon).await.unwrap();
    assert_eq!(first["can"][0]["values"]["floor"], json!(20));
    let account = kay.account().await;
    town.app.revoke(&account, "keeper").await;
    let then = live.next(soon).await.unwrap();
    assert_eq!(then["can"][0]["values"]["floor"], Value::Null);
    assert_eq!(then["floor"], Value::Null);
    town.app.revoke(&account, "taker").await;
    let end = live.end(soon).await.unwrap();
    assert_eq!(end["code"], "not_found");
}

#[tokio::test]
async fn what_was_not_said_is_a_mistake_of_the_program() {
    let town = Town::open(100, None).await;
    let ann = town.with("ann", &["taker"]).await;
    let to = format!("{}/take", town.at());
    for amiss in ["nothing", "other", "unsaid"] {
        let no = ann.post(&to, json!({"amount": 1, "amiss": amiss})).await;
        assert_eq!(no.status, 500, "{amiss}: {}", no.body);
        assert!(!no.body.to_string().contains("\"left\":100"), "{}", no.body);
    }
}

#[tokio::test]
async fn telling_costs_no_trip() {
    let town = Town::open(20, Some(20)).await;
    let ann = town.with("ann", &["taker"]).await;
    let mut costs = Vec::new();
    for left in [20_i64, 50] {
        let sets = "UPDATE through.kitty SET left_over = $1 RETURNING 1";
        town.app.sql::<i32>(sets, &[&left]).await;
        town.can(&ann).await;
        town.app.hears(&town.app).await;
        let before = town.app.trips();
        let told = town.can(&ann).await[0].get("values").is_some();
        costs.push((told, town.app.trips() - before));
    }
    let as_many = costs[1].1;
    assert_eq!(costs, [(true, as_many), (false, as_many)]);
    assert!(as_many <= 2, "{as_many}");
}

#[tokio::test]
async fn the_description_says_what_is_told_with_each_code() {
    let app = App::new("kitties", "0.1.0").migrations(migrations!("through"));
    let program = roka::Program::described(app.module(kitties()))
        .await
        .unwrap();
    let client = program.client().unwrap();
    let take = client.split("'POST /api/kitties/{id}/take': {").nth(1);
    let take = take.unwrap().split("\n  };").next().unwrap();
    for has in [
        "refuses: \"kitty_empty\" | \"kitty_shut\" | \"not_round\" | \"over_what_is_left\" | \"too_often\";",
        "over_what_is_left: {\n        left: number;",
        "kitty_empty: {\n        floor: number | null;\n        left: Money;",
    ] {
        assert!(take.contains(has), "{has} is not in {take}");
    }
}
