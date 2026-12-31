#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use roka::{
    permissions::{Given, give_as_caller},
    prelude::*,
};
use roka_testing::{Client, Live, TestApp, json};
use uuid::Uuid;

use crate::{
    nobody::{Halls, PASS, Wish, wishes},
    none_begins,
    reminded::Paper,
};

const SEND: Permission = Permission::new("packages.send", "Send packages");
const AT: &str = "2026-12-02T18:21:00Z";
const SENDER: Role = Role::new("sender", "Sender", &[SEND]);

macro_rules! package {
    ($kind:ident, $name:literal, $table:literal, $rule:expr) => {
        #[derive(Clone, Debug, Serialize, Schema, Record)]
        struct $kind {
            id: Id<$kind>,
            phone: String,
            sent: bool,
            at: Timestamp,
            by_id: Option<Id<Account>>,
        }
        impl Resource for $kind {
            const NAME: &'static str = $name;
            const TABLE: &'static str = $table;
            fn visible() -> Rule<Self> {
                may(SEND).or($kind::by_id.is_caller())
            }
            fn fields_seen() -> Vec<FieldRule<Self>> {
                vec![covered($kind::phone, $rule)]
            }
        }
    };
}
package!(
    Package,
    "package",
    "through.package",
    named_by(Carrier::package_id, Carrier::account_id.is_caller())
);
package!(
    Unsaid,
    "package_unsaid",
    "through.package_unsaid",
    Rule::new(vec![], |asked| {
        let (of, me) = (asked.prefix, asked.me());
        format!(
            "EXISTS (SELECT FROM through.carrier c WHERE c.package_id = {of}id AND c.account_id = {me})"
        )
    })
);
package!(
    AskedAlone,
    "package_asked",
    "through.package_asked",
    Rule::new(vec![], |asked| {
        let Some(me) = asked.caller().account else {
            return "false".to_owned();
        };
        let (of, me) = (asked.prefix, asked.params.add(me));
        format!(
            "EXISTS (SELECT FROM through.carrier c WHERE c.package_id = {of}id AND c.account_id = {me})"
        )
    })
);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Carrier {
    id: Id<Carrier>,
    package_id: Id<Package>,
    account_id: Id<Account>,
}
impl Resource for Carrier {
    const NAME: &'static str = "carrier";
    const TABLE: &'static str = "through.carrier";
    fn visible() -> Rule<Self> {
        nobody()
    }
}
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Stay {
    id: Id<Stay>,
    account_id: Id<Account>,
    zone: String,
}
impl Resource for Stay {
    const NAME: &'static str = "stay";
    const TABLE: &'static str = "through.stay";
    fn visible() -> Rule<Self> {
        Stay::account_id.is_caller()
    }
}

#[derive(Deserialize, Schema)]
struct Brings {
    id: Uuid,
    package: Uuid,
    who: Id<Account>,
}
async fn brings(tx: Tx, Json(it): Json<Brings>) -> Result<()> {
    let new = Carrier {
        id: Id::new(it.id),
        package_id: Id::new(it.package),
        account_id: it.who,
    };
    tx.unchecked("a test").insert(&new).await
}
async fn another_brings(tx: Tx, Json(it): Json<Brings>) -> Result<()> {
    let mut old = tx
        .unchecked("a test")
        .lock(Id::<Carrier>::new(it.id))
        .await?;
    old.account_id = it.who;
    tx.save(&mut old).await
}
#[derive(Deserialize, Schema)]
struct Lives {
    id: Uuid,
    who: Id<Account>,
    zone: String,
}
async fn lives(tx: Tx, Json(it): Json<Lives>) -> Result<()> {
    let new = Stay {
        id: Id::new(it.id),
        account_id: it.who,
        zone: it.zone,
    };
    tx.unchecked("a test").insert(&new).await
}
async fn moves(tx: Tx, Json(it): Json<Lives>) -> Result<()> {
    let mut old = tx.unchecked("a test").lock(Id::<Stay>::new(it.id)).await?;
    old.zone = it.zone;
    tx.save(&mut old).await
}

fn by_what_he_holds() -> Rule<Package> {
    Rule::new(vec![SEND], |asked| match asked.caller().has(SEND) {
        true => format!("NOT {}sent", asked.prefix),
        false => "false".to_owned(),
    })
}

fn stays() -> Rule<Stay> {
    let stays = Rule::new(vec![], |asked| {
        format!("{}account_id IS NOT NULL", asked.prefix)
    });
    stays.looks_up(Stay::TABLE, "account_id")
}

fn packages() -> App {
    let module = Module::new("packages")
        .role(SENDER)
        .resource::<Package>()
        .resource::<Unsaid>()
        .resource::<AskedAlone>()
        .resource::<Carrier>()
        .resource::<Stay>()
        .zone_by("SELECT zone FROM through.stay WHERE account_id = $1")
        .reminder(
            Reminder::new("packages.said", Package::sent.is(false), may(SEND))
                .with(|one| json!({"phone": one.phone, "at": Text::moment(one.at)})),
        )
        .reminder(
            Reminder::new("packages.timed", stays(), may(SEND))
                .with(|_| json!({"phone": "", "at": Text::moment(AT.parse().unwrap())})),
        )
        .reminder(
            Reminder::new("packages.unsaid", Unsaid::sent.is(false), may(SEND))
                .with(|one| json!({"phone": one.phone, "at": ""})),
        )
        .reminder(
            Reminder::new("packages.alone", AskedAlone::sent.is(false), may(SEND))
                .with(|one| json!({"phone": one.phone, "at": ""})),
        )
        .reminder(
            Reminder::new("packages.held", Package::sent.is(false), by_what_he_holds())
                .with(|_| json!({"phone": "", "at": ""})),
        )
        .routes([
            post("/api/brings", SIGNED_IN, brings),
            post("/api/another", SIGNED_IN, another_brings),
            post("/api/lives", SIGNED_IN, lives),
            post("/api/moves", SIGNED_IN, moves),
        ]);
    App::new("packages", "0.1.0")
        .migrations(migrations!("through"))
        .words(
            r#"{
                "packages.said": {"en": "said {phone} {at}", "zh": "said：{phone} {at}"},
                "packages.timed": {"en": "timed {phone} {at}", "zh": "timed：{phone} {at}"},
                "packages.unsaid": {"en": "unsaid {phone} {at}", "zh": "unsaid：{phone} {at}"},
                "packages.alone": {"en": "alone {phone} {at}", "zh": "alone：{phone} {at}"},
                "packages.held": {"en": "held {phone} {at}", "zh": "held：{phone} {at}"}
            }"#,
        )
        .module(module)
}

struct Post {
    app: TestApp,
    ann: Client,
    hers: String,
    package: Uuid,
}
impl Post {
    async fn opens() -> Self {
        let app = TestApp::start(packages(), &[]).await;
        let ann = app.person("ann").await;
        let hers = ann.account().await;
        app.grant(&hers, "sender", None).await;
        let package = roka_values::made(app.now());
        for table in ["package", "package_unsaid", "package_asked"] {
            let sql = format!(
                "INSERT INTO through.{table} VALUES ($1, '0171', false, '{AT}', NULL) RETURNING 1"
            );
            app.sql::<i32>(&sql, &[&package]).await;
        }
        Self {
            app,
            ann,
            hers,
            package,
        }
    }
    async fn does(&self, at: &str, what: Value) {
        let boss = self.app.admin().await;
        boss.post(at, what).await.ok();
    }
}

async fn says(open: &mut Live, sort: &str, is: impl Fn(&str) -> bool) -> String {
    let mut last = String::new();
    while let Some(next) = open.next(Duration::from_secs(5)).await {
        let all = next["data"].as_array().unwrap().clone();
        let its = all.iter().map(|one| one["text"].as_str().unwrap());
        last = its
            .into_iter()
            .find(|text| text.starts_with(sort))
            .unwrap_or_default()
            .to_owned();
        if is(&last) {
            return last;
        }
    }
    panic!("{sort}: the last was {last:?}");
}

async fn is_covered_once_another_brings_it(sort: &str) {
    let post = Post::opens().await;
    let bob = post.app.person("bob").await.account().await;
    let id = roka_values::made(post.app.now());
    let by = |who: &str| json!({"id": id, "package": post.package, "who": who});
    post.does("/api/brings", by(&post.hers)).await;
    let mut open = post.ann.live("/api/me/reminders").await;
    says(&mut open, sort, |text| text.contains("0171")).await;
    post.does("/api/another", by(&bob)).await;
    says(&mut open, sort, |text| !text.contains("0171")).await;
    post.does("/api/another", by(&post.hers)).await;
    says(&mut open, sort, |text| text.contains("0171")).await;
}
#[tokio::test]
async fn a_covered_field_is_covered_in_what_is_open_as_soon_as_it_is() {
    is_covered_once_another_brings_it("said").await;
}
#[tokio::test]
async fn so_it_is_where_its_rule_does_not_say_what_it_hangs_on() {
    is_covered_once_another_brings_it("unsaid").await;
}
#[tokio::test]
async fn so_it_is_where_its_rule_asks_of_the_caller_alone() {
    is_covered_once_another_brings_it("alone").await;
}

#[tokio::test]
async fn what_is_said_is_said_anew_once_his_clock_or_his_language_is_another() {
    let post = Post::opens().await;
    let mut open = post.ann.live("/api/me/reminders").await;
    says(&mut open, "said", |text| text.contains("6:21")).await;
    let zone = |zone: &str| json!({"time_zone": zone});
    post.ann
        .put("/api/me/time-zone", zone("Asia/Tokyo"))
        .await
        .ok();
    says(&mut open, "said", |text| text.contains("3:21")).await;
    let id = roka_values::made(post.app.now());
    let lives = |zone: &str| json!({"id": id, "who": post.hers, "zone": zone});
    post.does("/api/lives", lives("America/New_York")).await;
    says(&mut open, "said", |text| text.contains("1:21")).await;
    post.does("/api/moves", lives("Europe/Berlin")).await;
    says(&mut open, "said", |text| text.contains("7:21")).await;
    let language = json!({"language": "zh"});
    post.ann.put("/api/me/language", language).await.ok();
    says(&mut open, "said", |text| text.contains("said：")).await;
}

#[tokio::test]
async fn a_condition_that_looks_at_the_caller_is_asked_of_each_alone() {
    let post = Post::opens().await;
    let mut open = post.ann.live("/api/me/reminders").await;
    says(&mut open, "held", |text| !text.is_empty()).await;
}

#[tokio::test]
async fn whoever_looks_as_another_has_it_covered_as_soon() {
    let post = Post::opens().await;
    let bob = post.app.person("bob").await.account().await;
    let id = roka_values::made(post.app.now());
    let by = |who: &str| json!({"id": id, "package": post.package, "who": who});
    post.does("/api/brings", by(&post.hers)).await;
    let mut hers = post.ann.live("/api/me/reminders").await;
    says(&mut hers, "said", |text| text.contains("0171")).await;
    let look = post.app.person("eve").await;
    let looker = look.account().await;
    post.app.grant(&looker, "administrator", None).await;
    let confirm = json!({"password": roka_testing::PASSWORD});
    look.post("/api/auth/confirm", confirm).await.ok();
    let why = json!({"why": "a test"});
    let at = format!("/api/accounts/{}/look", post.hers);
    look.post(&at, why).await.ok();
    let mut open = look.live("/api/me/reminders").await;
    let whole = async |open: &mut Live, are: bool| {
        let mut last = Value::Null;
        while let Some(next) = open.next(Duration::from_secs(5)).await {
            last = next;
            let all = last["data"].as_array().unwrap();
            let is_whole = |sort: &str| {
                let its = all.iter().find(|one| one["kind"] == sort).unwrap();
                its["text"].as_str().unwrap().contains("0171")
            };
            let each = ["packages.said", "packages.unsaid", "packages.alone"];
            if each.into_iter().all(|sort| is_whole(sort) == are) {
                return;
            }
        }
        panic!("not each as it is now, whole ({are}): {last}");
    };
    whole(&mut open, true).await;
    post.does("/api/another", by(&bob)).await;
    whole(&mut open, false).await;
}

#[tokio::test]
async fn all_he_has_is_told_by_one_clock() {
    let post = Post::opens().await;
    let id = roka_values::made(post.app.now());
    let lives = json!({"id": id, "who": post.hers, "zone": "America/New_York"});
    post.does("/api/lives", lives).await;
    let mut open = post.ann.live("/api/me/reminders").await;
    let clocks = async |open: &mut Live, at: &str| {
        let mut last = Value::Null;
        while let Some(next) = open.next(Duration::from_secs(5)).await {
            last = next;
            let all = last["data"].as_array().unwrap();
            let text = |sort: &str| all.iter().find(|one| one["kind"] == sort);
            let is_at = |sort| text(sort).unwrap()["text"].as_str().unwrap().contains(at);
            if is_at("packages.said") && is_at("packages.timed") {
                return;
            }
        }
        panic!("not all by one clock: {last}");
    };
    clocks(&mut open, "1:21").await;
    let moves = "UPDATE through.stay SET zone = 'Europe/Berlin' WHERE account_id = $1 RETURNING 1";
    let hers: Uuid = post.hers.parse().unwrap();
    post.app.sql::<i32>(moves, &[&hers]).await;
    let by =
        json!({"id": roka_values::made(post.app.now()), "package": post.package, "who": post.hers});
    post.does("/api/brings", by).await;
    clocks(&mut open, "7:21").await;
}

static BY_THE_CALLER: AtomicBool = AtomicBool::new(false);
fn sometimes_by_what_he_holds() -> Rule<Package> {
    Rule::new(vec![SEND], |asked| {
        let of = asked.prefix;
        match BY_THE_CALLER.load(Ordering::Acquire) && !asked.caller().has(SEND) {
            true => "false".to_owned(),
            false => format!("NOT {of}sent"),
        }
    })
}
#[tokio::test]
async fn so_it_is_where_a_condition_looks_at_the_caller_only_at_times() {
    let own = Reminder::new(
        "own.wants",
        Package::sent.is(false),
        sometimes_by_what_he_holds(),
    );
    let app = packages()
        .module(Module::new("own").reminder(own))
        .words(r#"{"own.wants": {"en": "A package is wanted", "zh": "有包裹等着"}}"#);
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    app.grant(&ann.account().await, "sender", None).await;
    let new = async || {
        let sql = "INSERT INTO through.package VALUES (gen_random_uuid(), '', false, now(), NULL) RETURNING 1";
        app.sql::<i32>(sql, &[]).await;
    };
    new().await;
    assert_eq!(count(&ann, "own.wants").await, 1);
    BY_THE_CALLER.store(true, Ordering::Release);
    new().await;
    assert_eq!(count(&ann, "own.wants").await, 2);
}

async fn count(who: &Client, sort: &str) -> usize {
    let all = who.get("/api/me/reminders").await.ok();
    let all = all["data"].as_array().unwrap().iter();
    all.filter(|one| one["kind"] == sort).count()
}

const OPEN: Permission = Permission::new("wishes.open", "");
fn passes_with_a_key() -> Rule<Wish> {
    may(PASS).and(may_anywhere(OPEN))
}
async fn asked_alone(db: Reader) -> Result<Json<usize>> {
    let all = db.find_all(passes_with_a_key()).await?;
    Ok(Json(all.len()))
}

#[tokio::test]
async fn what_was_shared_is_held_nowhere_else_whoever_asks() {
    let paper = Arc::new(Paper::default());
    let own = Module::new("asked").routes([get("/api/wanted", SIGNED_IN, asked_alone)]);
    let app = wants(passes_with_a_key()).module(own);
    let halls = Halls::of(app.channel(paper.clone())).await;
    let app = &halls.app;
    let ann = app.person("ann").await;
    let hers: Uuid = ann.account().await.parse().unwrap();
    let hall: Uuid = halls.floor.parse().unwrap();
    let wish = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, gen_random_uuid()) RETURNING id";
    let wish = app.sql::<Uuid>(wish, &[&hall]).await.remove(0);
    let share = "INSERT INTO roka.share (account_id, kind, record_id, permissions, given_at) VALUES ($1, 'wish', $2, '{wishes.pass,wishes.open}', now()) RETURNING 1";
    app.sql::<i32>(share, &[&hers, &wish]).await;
    let chosen = json!({"chosen": [{"kind": "own.wants", "channel": "paper"}]});
    ann.put("/api/me/notices/choices", chosen).await.ok();
    let ways = async || {
        app.later(jiff::SignedDuration::from_mins(1));
        app.rounds().await;
        app.work().await;
        let outside = std::mem::take(&mut *paper.0.lock().unwrap()).len();
        let alone = ann.get("/api/wanted").await.ok();
        (alone, count(&ann, "own.wants").await, outside)
    };
    assert_eq!(ways().await, (json!(0), 0, 0), "alone, together, outside");
    let there = Some(("hall", halls.other.as_str()));
    app.grant(&hers.to_string(), "keeper", there).await;
    let second = halls.other.parse::<Uuid>().unwrap();
    let wish = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, gen_random_uuid()) RETURNING id";
    let wish = app.sql::<Uuid>(wish, &[&second]).await.remove(0);
    app.sql::<i32>(share, &[&hers, &wish]).await;
    assert_eq!(ways().await, (json!(2), 2, 1));
}
#[tokio::test]
async fn one_that_was_shared_shows_no_other() {
    let halls = Halls::of(wishes()).await;
    let app = &halls.app;
    let ann = app.person("ann").await;
    let hers: Uuid = ann.account().await.parse().unwrap();
    let hall: Uuid = halls.floor.parse().unwrap();
    let wish = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, gen_random_uuid()) RETURNING id";
    let one = app.sql::<Uuid>(wish, &[&hall]).await.remove(0);
    app.sql::<Uuid>(wish, &[&hall]).await;
    let share = json!({"account_id": hers, "kind": "wish", "record_id": one, "permissions": ["wishes.pass_instead", "wishes.pass"]});
    app.admin().await.post("/api/shares", share).await.ok();
    let all = ann.get("/api/wishes").await.ok();
    assert_eq!(all["data"].as_array().unwrap().len(), 1, "{all}");
}

fn wants(who: Rule<Wish>) -> App {
    let one = Reminder::new("own.wants", Wish::passed.is(false), who);
    let own = Module::new("own").reminder(one);
    wishes()
        .module(own)
        .words(r#"{"own.wants": {"en": "A wish is wanted"}}"#)
}

#[tokio::test]
async fn what_is_his_by_name_does_not_fall_to_the_administrator() {
    let own = Module::new("own").reminder(Reminder::new(
        "own.wants",
        Package::sent.is(false),
        may(SEND).or(Package::by_id.is_caller()),
    ));
    let app = packages()
        .module(own)
        .words(r#"{"own.wants": {"en": "A package is wanted", "zh": "有包裹等着"}}"#);
    let app = TestApp::start(app, &[]).await;
    let (admin, bob) = (app.admin().await, app.person("bob").await);
    let his = bob.account().await;
    let sql =
        "INSERT INTO through.package VALUES (gen_random_uuid(), '', false, now(), $1) RETURNING 1";
    for by in [Some(his.parse::<Uuid>().unwrap()), None] {
        app.sql::<i32>(sql, &[&by]).await;
    }
    let wanted = async |who: &Client| count(who, "own.wants").await;
    assert_eq!((wanted(&bob).await, wanted(admin).await), (1, 1));
    admin
        .post(&format!("/api/accounts/{his}/disable"), json!({}))
        .await
        .ok();
    assert_eq!(wanted(admin).await, 2);
}
#[tokio::test]
async fn whether_nobody_else_may_is_not_asked_of_what_only_he_who_is_named_may_by_a_right() {
    let said = "the reminder own.wants: it is for whoever holds a permission and is the one who is named besides";
    let he = || {
        Rule::new(vec![], |asked| {
            let (of, me) = (asked.prefix, asked.me());
            format!("{of}made_by = {me}")
        })
    };
    none_begins([
        (wants(may(PASS).and(Wish::made_by.is_caller())), said),
        (wants(may(PASS).and(he())), said),
        (wants(may_anywhere(PASS).and(any([owned(), he()]))), said),
        (wants(may(PASS).and(any([owned(), may(OPEN)]))), said),
        (
            wants(may(PASS).and(any([owned(), Wish::passed.is(true)]))),
            said,
        ),
        (wants(may(PASS).or(owned()).and(may(OPEN))), said),
    ])
    .await;
}

/// Whoever is there holds one and is named in it.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Kept {
    id: Id<Kept>,
    sent: bool,
    by_id: Option<Id<Account>>,
}
impl Resource for Kept {
    const NAME: &'static str = "kept";
    const TABLE: &'static str = "through.package";
    fn visible() -> Rule<Self> {
        may(SEND).and(Kept::by_id.is_caller())
    }
}
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Strap {
    id: Id<Strap>,
    kept_id: Id<Kept>,
    torn: bool,
}
impl Resource for Strap {
    const NAME: &'static str = "strap";
    const TABLE: &'static str = "through.strap";
    fn visible() -> Rule<Self> {
        along(Strap::kept_id)
    }
}
#[tokio::test]
async fn how_he_sees_what_it_hangs_on_does_not_count_beside_whose_it_is() {
    let torn = |who: Rule<Strap>| {
        let one = Reminder::new("own.wants", Strap::torn.is(true), who);
        let own = Module::new("own").role(SENDER).reminder(one);
        App::new("packages", "0.1.0")
            .module(own.resource::<Kept>().resource::<Strap>())
            .words(r#"{"own.wants": {"en": "A strap is torn"}}"#)
    };
    let of = |who: Rule<Kept>| torn(along_only(Strap::kept_id, who));
    for app in [
        of(Kept::by_id.is_caller()),
        of(may(SEND)),
        of(may(SEND).or(Kept::by_id.is_caller())),
    ] {
        let begins = async { roka::Program::described(app).await.map(drop) };
        assert_eq!(crate::common::said_of(begins).await, "");
    }
    let said = "whoever holds a permission and is the one who is named besides";
    none_begins([
        (torn(along(Strap::kept_id)), said),
        (of(Kept::sent.is(true)), said),
        (of(may(SEND).and(Kept::by_id.is_caller())), said),
    ])
    .await;
}

#[derive(Deserialize, Schema)]
struct Gives {
    asks: bool,
    whom: Vec<Id<Account>>,
    what: Given,
}
async fn nobodys(tx: &Tx) -> Result<usize> {
    Ok(tx.find_all(nobody_holds::<Wish>(PASS, [])).await?.len())
}
async fn gives(tx: Tx, Json(it): Json<Gives>) -> Result<Json<Vec<usize>>> {
    let mut all = Vec::new();
    if it.asks {
        all.push(nobodys(&tx).await?);
    }
    for one in &it.whom {
        give_as_caller(&tx, *one, &it.what).await?;
    }
    if it.asks {
        all.push(nobodys(&tx).await?);
    }
    Ok(Json(all))
}

#[tokio::test]
async fn who_holds_what_is_read_again_only_where_it_is_asked_again() {
    let own = Module::new("asked").routes([post("/api/gives", SIGNED_IN, gives)]);
    let halls = Halls::of(wishes().module(own)).await;
    let app = &halls.app;
    let hall: Uuid = halls.floor.parse().unwrap();
    let wish = "INSERT INTO through.wish (id, hall_id, made_by) VALUES (gen_random_uuid(), $1, gen_random_uuid()) RETURNING 1";
    app.sql::<i32>(wish, &[&hall]).await;
    let mut whom = Vec::new();
    for nth in 0..20 {
        whom.push(app.person(&format!("p{nth}")).await.account().await);
    }
    let boss = app.admin().await;
    let costs = async |asks: bool, role: &str| {
        let before = app.trips();
        let what = json!({"role": role, "scope": "everything"});
        let of = json!({"asks": asks, "whom": whom, "what": what});
        let came = boss.post("/api/gives", of).await.ok();
        (app.trips() - before, came)
    };
    let (alone, none) = costs(false, "keeper").await;
    let (asked, both) = costs(true, "head").await;
    println!("20 are given a role in {alone} trips, and {asked} where it was asked who holds what");
    assert_eq!((none, both), (json!([]), json!([1, 0])));
    assert!(asked < alone + 10, "{alone} and {asked}");
}

#[tokio::test]
async fn how_each_is_worked_is_told_with_what_it_was_chosen_by() {
    let app = TestApp::start(packages(), &[]).await;
    let all = app.program.chosen().await.unwrap();
    let of = |name: &str| {
        let mut all = all.as_array().unwrap().iter();
        all.find(|one| one["name"] == name).unwrap().clone()
    };
    let said = json!({
        "name": "packages.said",
        "record": "package",
        "asks": "reminders.together",
        "again": "reminders.changed",
        "by_its_row": true,
        "looks_at": ["package"],
        "unsaid": [],
        "over_it": ["packages.send"],
        "elsewhere": [],
        "timed": false,
        "covered": ["phone"],
    });
    assert_eq!(of("packages.said"), said);
    let held = of("packages.held");
    let (asks, again) = (&held["asks"], &held["again"]);
    assert_eq!(*asks, "reminders.alone");
    assert!(again.is_null() && held["by_its_row"] == false, "{held}");
    assert_eq!(held["over_it"], said["over_it"]);
}
