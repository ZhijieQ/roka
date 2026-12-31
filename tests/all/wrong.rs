#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{Answer, TestApp, json};

use crate::none_begins;

const HALL: Place = Place::new("hall");
const VIEW: Permission = Permission::new("gadgets.view", "See the gadgets").in_places(&[HALL]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hall {
    id: Id<Hall>,
    within_id: Option<Id<Hall>>,
    name: String,
}
impl Resource for Hall {
    const NAME: &'static str = "hall";
    const TABLE: &'static str = "through.hall";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Gadget {
    id: Id<Gadget>,
    owner_id: Id<Account>,
    hall_id: Id<Hall>,
    name: String,
    free: bool,
}
impl Resource for Gadget {
    const NAME: &'static str = "gadget";
    const TABLE: &'static str = "through.gadget";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Gadget::owner_id.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![HALL.in_column(Gadget::hall_id)]
    }
    fn visible() -> Rule<Self> {
        owned().or(may(VIEW))
    }
    fn operations() -> Vec<Operation<Self>> {
        vec![renaming()]
    }
}
fn renaming() -> Operation<Gadget> {
    Operation::new("rename", owned()).unaddressed()
}

fn with(module: Module) -> App {
    App::new("gadgets", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("gadgets")
                .resource::<Hall>()
                .resource::<Gadget>()
                .place(HALL),
        )
        .module(module)
}

fn said(came: &Answer, why: &str) {
    let cause = came.body["cause"].as_str().unwrap_or_default();
    assert!(
        came.status == 500 && cause.contains(why),
        "{} {}",
        came.status,
        came.body
    );
}

const MOST: Setting<i32> = Setting::new("gadgets.most", "Most gadgets of one person", || 3);

#[tokio::test]
async fn a_setting_nobody_can_set_is_told() {
    async fn most(db: Reader) -> Result<Json<i32>> {
        db.setting(&MOST, None).await.map(Json)
    }
    let routes = || Module::new("told").routes([get("/api/most", SIGNED_IN, most)]);
    let app = TestApp::start(with(routes()), &[]).await;
    let came = app.person("ann").await.get("/api/most").await;
    said(
        &came,
        "the setting gadgets.most is not registered: Module::setting",
    );
    let app = TestApp::start(with(routes().setting(&MOST)), &[]).await;
    let came = app.person("ann").await.get("/api/most").await;
    assert_eq!(came.ok(), json!(3));
}

const WARM_AFTER: Setting<Option<i64>> = Setting::new(
    "gadgets.warm_after_days",
    "Days until a gadget is put aside",
    || None,
)
.least(1);

const COLD_AFTER: Setting<Option<i64>> = Setting::new(
    "gadgets.cold_after_days",
    "Days until a gadget is pressed",
    || None,
)
.least(1)
.for_all();

#[tokio::test]
#[should_panic(expected = "store is pressed, but never put aside first: Module::goes_warm")]
async fn what_is_never_put_aside_cannot_be_pressed() {
    let module = Module::new("told")
        .setting(&COLD_AFTER)
        .cold(roka::core::GoesCold::rows("store", "id", &COLD_AFTER))
        .may_be_pressed("shop.stores", "nobody counts them");
    TestApp::start(shop::app().module(module), &[]).await;
}

#[tokio::test]
#[should_panic(expected = "it is not said why nobody counts by what is old in shop.orders")]
async fn what_is_pressed_says_why_it_may_be() {
    let module = Module::new("told").may_be_pressed("shop.orders", " ");
    TestApp::start(shop::app().module(module), &[]).await;
}

#[tokio::test]
#[should_panic(
    expected = "the setting gadgets.warm_after_days says when records are put aside, everywhere the same: .for_all()"
)]
async fn a_setting_of_when_records_are_put_aside_is_one_for_everything() {
    let module = Module::new("told").setting(&WARM_AFTER).goes_warm(
        shop::orders::Order::placed_at,
        &WARM_AFTER,
        owned,
    );
    TestApp::start(shop::app().module(module), &[]).await;
}

const MADE: &str = "gadgets.made";
async fn tells(tx: Tx) -> Result<()> {
    tx.notify(tx.account()?, Notice::words(MADE, json!({})))
}
fn telling() -> App {
    with(
        Module::new("told")
            .notices(&[MADE])
            .routes([post("/api/told", SIGNED_IN, tells)]),
    )
}

#[tokio::test]
async fn a_notice_without_words_is_told_where_it_is_sent() {
    let app = TestApp::start(telling(), &[]).await;
    let came = app.person("ann").await.post("/api/told", json!({})).await;
    said(&came, "there is no text of gadgets.made in en: App::words");
    let app = TestApp::start(
        telling().words(r#"{"gadgets.made": {"en": "It is made"}}"#),
        &[],
    )
    .await;
    let ann = app.person("ann").await;
    ann.post("/api/told", json!({})).await.ok();
    app.work().await;
    let told = ann.get("/api/me/notices").await.ok();
    assert!(told.to_string().contains("It is made"), "{told}");
}

#[tokio::test]
async fn a_notice_with_words_in_one_language_only_does_not_start() {
    let app = telling()
        .words(r#"{"gadgets.made": {"en": "It is made"}, "gadgets.other": {"zh": "别的"}}"#);
    none_begins([(
        app,
        "notices of gadgets.made have a text in one language and none in zh: App::words",
    )])
    .await;
}

#[tokio::test]
async fn an_operation_its_kind_does_not_tell_of_is_told() {
    async fn hides(tx: Tx, Path(id): Path<Id<Gadget>>) -> Result<()> {
        let hiding = Operation::new("hide", owned());
        tx.lock::<Gadget>(id, hiding).await.map(drop)
    }
    let module = Module::new("told").routes([post("/api/gadgets/{id}/hide", SIGNED_IN, hides)]);
    let app = TestApp::start(with(module), &[]).await;
    let ann = app.person("ann").await;
    let id = gadget(&app, &ann.account().await).await;
    let came = ann
        .post(&format!("/api/gadgets/{id}/hide"), json!({}))
        .await;
    said(
        &came,
        "a gadget is locked for the operation hide, which is not among those it says can be done with it",
    );
}

#[tokio::test]
async fn an_operation_no_route_does_is_refused_by_check_and_in_production() {
    #[derive(Clone, Debug, Serialize, Schema, Record)]
    struct ShutHall {
        id: Id<ShutHall>,
        name: String,
    }
    impl Resource for ShutHall {
        const NAME: &'static str = "shut_hall";
        const TABLE: &'static str = "through.hall";
        fn visible() -> Rule<Self> {
            anyone()
        }
        fn operations() -> Vec<Operation<Self>> {
            vec![Operation::new("open", anyone())]
        }
    }
    let of = || with(Module::new("told").resource::<ShutHall>());
    let app = TestApp::start(of(), &[]).await;
    let refused = app.program.check(|_| {}).await.unwrap_err().to_string();
    let written = [
        r#"operation("/api/shut_halls/{id}", the function that gives "open", open)"#,
        r#"Operation::new("open", …).unaddressed()"#,
    ];
    assert!(written.iter().all(|one| refused.contains(one)), "{refused}");
    let set = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let app = app.again(of(), &set).await;
    let refused = app.program.serve(async {}).await.unwrap_err();
    assert!(
        refused.to_string().contains(r#""open" done to it"#),
        "{refused}"
    );
}

async fn gadget(app: &TestApp, owner: &str) -> String {
    let sql = "WITH hall AS (INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'h') RETURNING id) INSERT INTO through.gadget SELECT gen_random_uuid(), $1::text::uuid, id, 'one', true FROM hall RETURNING id::text";
    app.sql(sql, &[&owner]).await.remove(0)
}

/// What somebody noted himself, found by nothing.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Note {
    id: Id<Note>,
    gadget_id: Id<Gadget>,
    seen_by: Option<Id<Account>>,
    words: String,
}
impl Resource for Note {
    const NAME: &'static str = "gadget_note";
    const TABLE: &'static str = "through.gadget_note";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Note::seen_by.into())
    }
    fn visible() -> Rule<Self> {
        owned().or(may_anywhere(VIEW))
    }
}

#[tokio::test]
#[should_panic(
    expected = "no index begins with: through.gadget_note.seen_by (the rule of gadget_note)"
)]
async fn what_is_seen_by_whose_it_is_wants_an_index() {
    TestApp::start(with(Module::new("notes").resource::<Note>()), &[]).await;
}

#[tokio::test]
async fn a_letter_without_words_is_told_where_it_is_sent() {
    async fn writes(tx: Tx) -> Result<()> {
        let subject = Text::words("gadgets.letter", json!({}));
        tx.mail(Mail::to_account(tx.account()?, subject, "It is made"))
    }
    let module = Module::new("told").routes([post("/api/written", SIGNED_IN, writes)]);
    let app = TestApp::start(with(module), &[]).await;
    let came = app
        .person("ann")
        .await
        .post("/api/written", json!({}))
        .await;
    said(
        &came,
        "there is no text of gadgets.letter in en: App::words",
    );
}

#[derive(Deserialize, Schema)]
struct Asked {
    #[check(range = 0..=1000)]
    price: Money,
    #[check(range = 1..)]
    least: Option<Money>,
}

#[tokio::test]
async fn a_range_on_money_is_of_its_amount() {
    async fn takes(tx: Tx, Json(asked): Json<Asked>) -> Result<Json<Money>> {
        let _ = tx.account()?;
        Ok(Json(asked.least.unwrap_or(asked.price)))
    }
    let module = Module::new("told").routes([post("/api/prices", SIGNED_IN, takes)]);
    let app = TestApp::start(with(module), &[]).await;
    let ann = app.person("ann").await;
    let money = |amount: i64, currency: &str| json!({"amount": amount, "currency": currency});
    let ask = async |price, least| {
        let came = ann
            .post("/api/prices", json!({"price": price, "least": least}))
            .await;
        let fault = &came.body["faults"][0];
        (came.status, format!("{} {}", fault["field"], fault["code"]))
    };
    let eur = |amount| money(amount, "EUR");
    assert_eq!(ask(eur(1000), Value::Null).await.0, 200);
    assert_eq!(ask(eur(0), eur(1)).await.0, 200);
    for (price, least, why) in [
        (eur(-1), Value::Null, r#""price.amount" "too_small""#),
        (eur(1001), Value::Null, r#""price.amount" "too_large""#),
        (eur(1), eur(0), r#""least.amount" "too_small""#),
        (
            money(1, "ZZZ"),
            Value::Null,
            r#""price.currency" "invalid""#,
        ),
    ] {
        assert_eq!(ask(price, least).await, (422, why.to_owned()));
    }
    let described = ann.get("/api/openapi.json").await.ok();
    let fields = &described["components"]["schemas"]["Asked"]["properties"];
    let price = &fields["price"]["properties"]["amount"];
    assert_eq!(price, &json!({"minimum": 0, "maximum": 1000}), "{fields}");
    let least = &fields["least"]["anyOf"][0]["properties"]["amount"];
    assert_eq!(least, &json!({"minimum": 1}), "{fields}");
}

#[derive(Deserialize, Schema)]
struct Named {
    name: String,
}
async fn renames(
    tx: Tx,
    Path(id): Path<Id<Gadget>>,
    Json(input): Json<Named>,
) -> Result<Json<Gadget>> {
    let mut it = tx.lock(id, renaming()).await?;
    match input.name.as_str() {
        "forgotten" => it.name = input.name,
        "kept" => tx.unchanged(&it)?,
        "said to be kept" => {
            it.name = input.name;
            tx.unchanged(&it)?;
        }
        "gone" => tx.delete(&it).await?,
        _ => {
            it.name = input.name;
            tx.save(&mut it).await?;
        }
    }
    Ok(Json(it))
}

#[tokio::test]
async fn what_is_locked_is_saved_or_said_to_be_as_it_was() {
    let routes = [post("/api/gadgets/{id}/rename", SIGNED_IN, renames)];
    let app = TestApp::start(with(Module::new("told").routes(routes)), &[]).await;
    let ann = app.person("ann").await;
    let id = gadget(&app, &ann.account().await).await;
    let ask = async |name: &str| {
        ann.post(&format!("/api/gadgets/{id}/rename"), json!({"name": name}))
            .await
    };
    said(
        &ask("forgotten").await,
        "is locked and neither saved nor deleted: what was changed of it is lost",
    );
    said(
        &ask("said to be kept").await,
        "is said to be unchanged and is another: tx.save",
    );
    let name = async || {
        app.sql::<String>("SELECT name FROM through.gadget", &[])
            .await
    };
    assert_eq!(name().await, ["one"]);
    ask("kept").await.ok();
    ask("other").await.ok();
    assert_eq!(name().await, ["other"]);
    ask("gone").await.ok();
    assert!(name().await.is_empty());
}

#[tokio::test]
async fn in_production_nobody_is_stopped_by_a_mistake() {
    let module = Module::new("told").role(MAKER).routes([
        post("/api/gadgets/{id}/rename", SIGNED_IN, renames),
        post("/api/gadgets", SIGNED_IN, makes),
    ]);
    let set = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let app = TestApp::start(with(module), &set).await;
    let ann = app.person("ann").await;
    let id = gadget(&app, &ann.account().await).await;
    let rename = format!("/api/gadgets/{id}/rename");
    ann.post(&rename, json!({"name": "forgotten"})).await.ok();
    let names = "SELECT name FROM through.gadget ORDER BY id";
    assert_eq!(app.sql::<String>(names, &[]).await, ["one"]);
    let hall: Vec<String> = app.sql("SELECT id::text FROM through.hall", &[]).await;
    let unasked = json!({"hall_id": hall[0], "how": "forgotten"});
    ann.post("/api/gadgets", unasked).await.ok();
}

const MAKE: Permission = Permission::new("gadgets.make", "Make gadgets").in_places(&[HALL]);
const MAKER: Role = Role::new("maker", "Makes gadgets", &[MAKE, VIEW]);

#[derive(Deserialize, Schema)]
struct New {
    hall_id: Id<Hall>,
    how: String,
}
async fn makes(tx: Tx, Json(input): Json<New>) -> Result<Json<Id<Gadget>>> {
    let owner_id = match input.how.as_str() {
        "his" => tx.account()?,
        _ => tx
            .scalar("SELECT gen_random_uuid()", &[])
            .await
            .map(Id::new)?,
    };
    let it = Gadget {
        id: tx.new_id(),
        owner_id,
        hall_id: input.hall_id,
        name: input.how,
        free: true,
    };
    match it.name.as_str() {
        "asked" => {
            tx.require(MAKE, HALL.at(it.hall_id))?;
            tx.insert(&it).await?;
        }
        "asked elsewhere" => {
            tx.require(MAKE, HALL.at(it.hall_id))?;
            let hall_id = tx
                .unchecked("any other")
                .find(Hall::name.is("other"))
                .await?;
            let hall_id = Hall::id_of(&hall_id);
            tx.insert(&Gadget {
                hall_id,
                ..it.clone()
            })
            .await?;
        }
        "said" => tx.unchecked("anybody may").insert(&it).await?,
        _ => tx.insert(&it).await?,
    }
    Ok(Json(it.id))
}
impl Hall {
    const fn id_of(it: &Self) -> Id<Self> {
        it.id
    }
}

#[tokio::test]
async fn what_is_made_in_a_place_nobody_was_asked_about_is_told() {
    let module = Module::new("told")
        .role(MAKER)
        .routes([post("/api/gadgets", SIGNED_IN, makes)]);
    let app = TestApp::start(with(module), &[]).await;
    let halls: Vec<String> = app.sql("INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'one'), (gen_random_uuid(), NULL, 'other') RETURNING id::text", &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    app.grant(&bob.account().await, "maker", Some(("hall", &halls[0])))
        .await;
    let ask = async |who: &roka_testing::Client, how: &str| {
        who.post("/api/gadgets", json!({"hall_id": halls[0], "how": how}))
            .await
    };
    let why = "a gadget is made in a hall without its having been asked whether the caller may make one there";
    said(&ask(&ann, "forgotten").await, why);
    said(&ask(&bob, "forgotten").await, why);
    said(&ask(&bob, "asked elsewhere").await, why);
    ask(&ann, "asked").await.refused(403, "not_allowed");
    ask(&bob, "asked").await.ok();
    ask(&ann, "his").await.ok();
    ask(&ann, "said").await.ok();
    let made: Vec<String> = app
        .sql("SELECT name FROM through.gadget ORDER BY id", &[])
        .await;
    assert_eq!(made, ["asked", "his", "said"]);
}

#[derive(Serialize, Schema, Record)]
struct Many {
    many: i64,
}
const COUNT: &str = "SELECT count(*) FROM through.gadget";

#[tokio::test]
async fn a_live_answer_says_what_it_hangs_on() {
    async fn reads(db: Reader) -> Result<Json<Many>> {
        let many = db.unchecked("for the test").scalar(COUNT, &[]).await?;
        Ok(Json(Many { many }))
    }
    async fn says_another(db: Reader) -> Result<Json<Many>> {
        db.watch("gadgets");
        reads(db).await
    }
    async fn says_nothing(db: Reader) -> Result<Json<Many>> {
        let many = db.scalar("SELECT count(*) FROM through.tick", &[]).await?;
        Ok(Json(Many { many }))
    }
    async fn opens(db: Reader, Path(id): Path<Id<Gadget>>) -> Result<Json<Many>> {
        db.find(id).await?;
        reads(db).await
    }
    async fn says_one(db: Reader) -> Result<Json<Many>> {
        db.watch(format!("{}/{}", Gadget::NAME, uuid::Uuid::nil()));
        reads(db).await
    }
    async fn makes_one(tx: Tx) -> Result<()> {
        let of = tx.unchecked("for the test");
        let mut one: Gadget = of.one("SELECT * FROM through.gadget LIMIT 1", &[]).await?;
        one.id = tx.new_id();
        of.insert(&one).await
    }
    async fn makes(tx: Tx) -> Result<()> {
        let sql = "INSERT INTO through.gadget SELECT gen_random_uuid(), owner_id, hall_id, 'one more', true FROM through.gadget";
        tx.unchecked("for the test").execute(sql, &[]).await?;
        tx.changed(Gadget::NAME);
        Ok(())
    }
    async fn says_its_own(db: Reader) -> Result<Json<Many>> {
        db.watch("ticks");
        says_nothing(db).await
    }
    let module = Module::new("told").topics(&["ticks"]).routes([
        get("/api/many/it", SIGNED_IN, reads).live(),
        get("/api/many/one", SIGNED_IN, says_one).live(),
        get("/api/many/beside/{id}", SIGNED_IN, opens).live(),
        post("/api/many/makes", SIGNED_IN, makes),
        post("/api/many/makes_one", SIGNED_IN, makes_one),
        get("/api/many/another", SIGNED_IN, says_another).live(),
        get("/api/many/nothing", SIGNED_IN, says_nothing).live(),
        get("/api/many/own", SIGNED_IN, says_its_own).live(),
    ]);
    let app = TestApp::start(with(module), &[]).await;
    let ann = app.person("ann").await;
    for (name, why) in [
        (
            "another",
            "a live answer watches gadgets, which is the name of nothing",
        ),
        ("nothing", "watches nothing"),
    ] {
        let mut page = ann.live(&format!("/api/many/{name}")).await;
        let end = page.end(std::time::Duration::from_secs(5)).await.unwrap();
        let cause = end["cause"].as_str().unwrap_or_default();
        assert!(cause.contains(why), "{end}");
        said(&ann.get(&format!("/api/many/{name}")).await, why);
    }
    let long = std::time::Duration::from_secs(5);
    let mut pages = Vec::new();
    let mine = gadget(&app, &ann.account().await).await;
    for (name, many) in [
        ("it", 1),
        (&format!("beside/{mine}"), 1),
        ("one", 1),
        ("own", 0),
    ] {
        let mut page = ann.live(&format!("/api/many/{name}")).await;
        let first = page.next(long).await;
        assert_eq!(first, Some(json!({"many": many})), "{name}");
        pages.push(page);
    }
    ann.post("/api/many/makes_one", json!({})).await.ok();
    for page in &mut pages[..2] {
        assert_eq!(page.next(long).await, Some(json!({"many": 2})));
    }
    let short = std::time::Duration::from_millis(500);
    assert_eq!(pages[2].next(short).await, None);
    ann.post("/api/many/makes", json!({})).await.ok();
    for page in &mut pages[..3] {
        assert_eq!(page.next(long).await, Some(json!({"many": 4})));
    }
}

#[tokio::test]
async fn every_address_that_is_read_is_asked_by_who_may_all_and_by_who_may_in_one_place() {
    #[derive(Deserialize, Schema)]
    struct In {
        hall_id: Id<Hall>,
    }
    #[derive(Deserialize, Schema)]
    struct Called {
        name: String,
    }
    async fn opens(db: Reader, Path(id): Path<Id<Gadget>>) -> Result<Json<Gadget>> {
        Ok(Json(db.find(id).await?))
    }
    async fn in_hall(db: Reader, Query(of): Query<In>) -> Result<Json<Hall>> {
        Ok(Json(db.find(of.hall_id).await?))
    }
    async fn called(db: Reader, Query(of): Query<Called>) -> Result<Json<Hall>> {
        Ok(Json(db.find(Hall::name.is(of.name)).await?))
    }
    async fn tagged(db: Reader, Path(tag): Path<String>) -> Result<Json<Hall>> {
        Ok(Json(db.find(Hall::name.is(tag)).await?))
    }
    async fn each_has(db: Reader) -> Result<Json<Vec<Many>>> {
        let sql = "SELECT 12 / count(*) AS many FROM through.gadget g WHERE {visible:gadget g}";
        Ok(Json(db.all_visible(sql, &[]).await?))
    }
    async fn says_nothing(db: Reader) -> Result<Json<Many>> {
        let many = db.scalar("SELECT count(*) FROM through.tick", &[]).await?;
        Ok(Json(Many { many }))
    }
    let module = Module::new("told").routes([
        list("/api/gadgets", SIGNED_IN, Listing::<Gadget>::new()),
        get("/api/gadgets/{id}", SIGNED_IN, opens),
        get("/api/gadgets/in", SIGNED_IN, in_hall),
        get("/api/gadgets/called", SIGNED_IN, called),
        get("/api/gadgets/each", SIGNED_IN, each_has),
        get("/api/tags/{tag}", SIGNED_IN, tagged),
        get("/api/ticks", SIGNED_IN, says_nothing).live(),
    ]);
    let app = TestApp::start(with(module), &[]).await;
    let (ann, bob) = (app.person("ann").await, app.person("bob").await);
    gadget(&app, &bob.account().await).await;
    let sql =
        "INSERT INTO through.hall VALUES (gen_random_uuid(), NULL, 'other') RETURNING id::text";
    let other: Vec<String> = app.sql(sql, &[]).await;
    let given = ["/api/gadgets/called?name=other", "/api/gone"];
    let found = app.reads(&ann, ("hall", &other[0]), &given).await;
    let broke = |who: &str, at: &str| {
        let of_him = found
            .broken
            .iter()
            .find(|one| one.contains(who) && one.contains(at));
        of_him.cloned().unwrap_or_default()
    };
    assert!(
        broke("in one hall", "/each").contains("division by zero"),
        "{found}"
    );
    for who in ["the administrator", "in one hall"] {
        assert!(broke(who, "/ticks").contains("watches nothing"), "{found}");
    }
    assert_eq!(found.broken.len(), 3, "{found}");
    assert_eq!(found.not_told, [""; 0]);
    assert_eq!(found.no_record, ["GET /api/tags/{tag}"]);
    assert_eq!(found.for_nothing, ["/api/gone"]);
}

#[tokio::test]
async fn a_change_of_nothing_there_is_is_told() {
    async fn tells(tx: Tx) -> Result<()> {
        tx.changed("gadgets");
        Ok(())
    }
    let module = Module::new("told").routes([post("/api/tells", SIGNED_IN, tells)]);
    let app = TestApp::start(with(module), &[]).await;
    let came = app.person("ann").await.post("/api/tells", json!({})).await;
    said(
        &came,
        "it is told that gadgets, which is the name of nothing",
    );
}

#[tokio::test]
async fn a_visit_is_not_sent_live() {
    async fn looks(_: Visit) -> Result<()> {
        Ok(())
    }
    let route = get("/api/looks", SIGNED_IN, looks).live();
    none_begins([(
        with(Module::new("told").routes([route])),
        "what is sent live takes a Reader",
    )])
    .await;
}

struct Frees;
impl Deadline for Frees {
    type Of = Gadget;
    const NAME: &'static str = "gadgets.free";
    const OVER: &'static [&'static str] = &["gadget"];
    async fn reached(tx: Tx, mut it: Gadget) -> Result<()> {
        if it.name == "hall" {
            let mut hall: Hall = tx.lock(it.hall_id, anyone()).await?;
            hall.name = "closed".to_owned();
            tx.save(&mut hall).await?;
        } else {
            let mut others: Vec<Gadget> = tx.lock_all(besides(&it), anyone()).await?;
            others.iter_mut().for_each(|one| one.free = false);
            tx.save_all(&mut others).await?;
        }
        it.free = true;
        tx.save(&mut it).await
    }
}
struct FreesFound;
impl Deadline for FreesFound {
    type Of = Gadget;
    const NAME: &'static str = "gadgets.free_found";
    const FINDS: &'static [&'static str] = &["gadget"];
    async fn reached(tx: Tx, it: Gadget) -> Result<()> {
        Frees::reached(tx, it).await
    }
}
fn besides(it: &Gadget) -> Rule<Gadget> {
    not(Gadget::id.is(it.id)).and(Gadget::owner_id.is(it.owner_id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Others {
    Unsaid,
    Some,
    Given,
    Found,
}

async fn starts(tx: Tx, Path(id): Path<Id<Gadget>>, Json(others): Json<Others>) -> Result<()> {
    let it: Gadget = tx.lock(id, owned()).await?;
    tx.unchanged(&it)?;
    let minute = Length::Time(SignedDuration::from_mins(1));
    if others == Others::Found {
        let found = tx.deadline::<FreesFound>(id);
        return found.start(minute).await.map(drop);
    }
    let mut frees = tx.deadline::<Frees>(id);
    if others != Others::Unsaid {
        let all = tx.find_all(besides(&it)).await?;
        for one in all.iter().skip(usize::from(others == Others::Some)) {
            frees = frees.also(About::of(one.id));
        }
    }
    frees.start(minute).await.map(drop)
}

#[tokio::test]
async fn a_deadline_says_what_it_changes_besides() {
    let unsaid = "changes a hall, which it does not say it is over";
    let which = "and was started without saying so";
    let module = Module::new("frees")
        .deadline::<Frees>()
        .deadline::<FreesFound>()
        .routes([post("/api/gadgets/{id}/frees", SIGNED_IN, starts)]);
    let app = TestApp::start(with(module), &[]).await;
    let all = [
        ("hall", Others::Given, Some(unsaid)),
        ("hall", Others::Found, Some(unsaid)),
        ("one", Others::Unsaid, Some(which)),
        ("one", Others::Some, Some(which)),
        ("one", Others::Given, None),
        ("one", Others::Found, None),
    ];
    for (nth, (name, others, wrong)) in all.into_iter().enumerate() {
        let ann = app.person(&format!("ann{nth}")).await;
        let whose = ann.account().await;
        let one = gadget(&app, &whose).await;
        for _ in 0..2 {
            gadget(&app, &whose).await;
        }
        let named = "UPDATE through.gadget SET free = id <> $1::text::uuid, name = $2 WHERE owner_id = $3::text::uuid RETURNING 1";
        app.sql::<i32>(named, &[&one, &name, &whose]).await;
        let starts = format!("/api/gadgets/{one}/frees");
        ann.post(&starts, json!(others)).await.ok();
        app.later(SignedDuration::from_mins(1));
        app.work().await;
        let free = "SELECT free FROM through.gadget WHERE id = $1::text::uuid";
        let free: Vec<bool> = app.sql(free, &[&one]).await;
        let why = "DELETE FROM roka_tasks.task RETURNING coalesce(failed, '')";
        let told = app.sql::<String>(why, &[]).await.join(" ");
        assert_eq!(free, [wrong.is_none()], "{told}");
        assert!(told.contains(wrong.unwrap_or_default()), "{told}");
    }
}

const GREET: roka::Command = roka::Command {
    usage: "greet <whom>",
    about: "says hello",
    run: |_, _| Box::pin(async { Ok(()) }),
};
const SERVE_TOO: roka::Command = roka::Command {
    usage: "serve twice",
    ..GREET
};
const AT: EnvSetting = EnvSetting::new("GADGETS_AT", "Where they are").optional();

#[tokio::test]
async fn what_two_modules_both_bring_does_not_start() {
    let two = |needs: fn(App) -> App| {
        App::new("two", "0.1.0")
            .module(Module::new("one").with_app(needs))
            .module(Module::new("other").with_app(needs))
    };
    none_begins([
        (
            two(|app| app.command(GREET)),
            "two commands are called greet",
        ),
        (
            App::new("own", "0.1.0").command(SERVE_TOO),
            "two commands are called serve",
        ),
        (
            two(|app| app.setting(AT)),
            "two parts of the system bring the setting GADGETS_AT",
        ),
        (
            two(|app| app.words(r#"{"gadgets.made": {"en": "It is made"}}"#)),
            "two parts of the system say gadgets.made in en",
        ),
    ])
    .await;
}
