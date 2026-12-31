#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use roka::{core::Params, notices::Reminders, prelude::*};
use roka_testing::{Client, Live, PASSWORD, TestApp, json};
use uuid::Uuid;

use crate::{
    nobody::{Gift, HALL, Halls, PASS, Wish, gets, passes, wishes},
    stand_in::{day, stands_in},
};

/// What comes with a gift, for some wish or other: nothing of whom it is for is asked of the wish it names.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Ribbon {
    id: Id<Ribbon>,
    gift_id: Id<Gift>,
    wish_id: Id<Wish>,
}
impl Resource for Ribbon {
    const NAME: &'static str = "ribbon";
    const TABLE: &'static str = "through.ribbon";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

/// One is put in, or becomes another.
#[derive(Deserialize, Schema)]
struct Become {
    id: Uuid,
    gone: bool,
    done: bool,
    /// Of a wish the hall, of a gift the wish.
    of: Uuid,
    made_by: Option<Id<Account>>,
    gift: Option<Id<Gift>>,
}

async fn wish(tx: Tx, Json(it): Json<Become>) -> Result<()> {
    let made_by = it.made_by.ok_or_else(Refusal::not_found)?;
    let new = Wish {
        id: Id::new(it.id),
        hall_id: Id::new(it.of),
        made_by,
        passed: it.done,
    };
    match tx.find::<Wish>(new.id).await {
        Err(_) => tx.unchecked("a test").insert(&new).await,
        Ok(_) => {
            let mut old = tx.unchecked("a test").lock(new.id).await?;
            (old.hall_id, old.made_by, old.passed) = (new.hall_id, new.made_by, new.passed);
            tx.save(&mut old).await
        }
    }
}
async fn gift(tx: Tx, Json(it): Json<Become>) -> Result<()> {
    let new = Gift {
        id: Id::new(it.id),
        wish_id: Id::new(it.of),
        got: it.done,
    };
    match tx.find::<Gift>(new.id).await {
        Err(_) => tx.unchecked("a test").insert(&new).await,
        Ok(_) => {
            let mut old = tx.unchecked("a test").lock(new.id).await?;
            (old.wish_id, old.got) = (new.wish_id, new.got);
            match it.gone {
                true => tx.delete(&old).await,
                false => tx.save(&mut old).await,
            }
        }
    }
}

async fn ribbon(tx: Tx, Json(it): Json<Become>) -> Result<()> {
    let new = Ribbon {
        id: Id::new(it.id),
        gift_id: it.gift.ok_or_else(Refusal::not_found)?,
        wish_id: Id::new(it.of),
    };
    match tx.find::<Ribbon>(new.id).await {
        Err(_) => tx.unchecked("a test").insert(&new).await,
        Ok(_) => {
            let mut old = tx.unchecked("a test").lock(new.id).await?;
            (old.gift_id, old.wish_id) = (new.gift_id, new.wish_id);
            match it.gone {
                true => tx.delete(&old).await,
                false => tx.save(&mut old).await,
            }
        }
    }
}

fn either() -> Rule<Wish> {
    any([Wish::passed.is(true), Wish::passed.is(false)])
}
fn comes() -> Rule<Wish> {
    either().and(named_by(Ribbon::wish_id, anyone()))
}
fn minds() -> Rule<Wish> {
    Rule::new(vec![PASS], |asked| {
        let of = asked.prefix;
        let all = asked.everywhere(PASS);
        let there = asked.places(PASS, HALL);
        let made = asked.once(|me| format!("ARRAY(SELECT g.wish_id FROM through.gift g JOIN through.wish w ON w.id = g.wish_id WHERE w.made_by = {me} AND NOT g.got)"));
        let me = asked.me();
        format!("(({all} OR {of}hall_id = ANY ({there})) AND {of}made_by <> {me} OR {of}id = ANY ({made}))")
    })
    .by_rows([("through.gift", "wish_id", "id")])
    .by_rows([("through.wish", "id", "id")])
}
fn has_none(of: &'static str) -> Rule<Wish> {
    Rule::new(vec![], move |asked| {
        format!(
            "NOT EXISTS (SELECT FROM {of} o WHERE o.wish_id = {}id)",
            asked.prefix
        )
    })
}

#[derive(Serialize, Schema)]
struct Theirs {
    kind: String,
    record_id: Uuid,
}
impl Theirs {
    fn of(kind: &str, record_id: Uuid) -> Self {
        let kind = kind.to_owned();
        Self { kind, record_id }
    }
}
#[derive(Record)]
struct One {
    id: Uuid,
}
async fn theirs<T: Resource>(
    db: &Reader,
    kind: &str,
    holds: Rule<T>,
    who: Rule<T>,
) -> Result<Vec<Theirs>> {
    let (mut params, of) = (Params::default(), format!("{}.", T::TABLE));
    let holds = db.says(&holds, &of, &mut params);
    let who = db.falls_to(&who, &of, &mut params)?;
    let sql = format!(
        "SELECT id FROM {} WHERE {{visible:{}}} AND {{rule:holds}} AND {{rule:who}}",
        T::TABLE,
        T::NAME
    );
    let with: Vec<_> = params.refs().collect();
    let rules = [("holds", &holds), ("who", &who)];
    let all: Vec<One> = db.all_ruled(&sql, &rules, &with).await?;
    Ok(all
        .into_iter()
        .map(|one| Theirs::of(kind, one.id))
        .collect())
}
async fn alone(db: Reader) -> Result<Json<Vec<Theirs>>> {
    let mut all = Vec::new();
    let open = || Wish::passed.is(false);
    let bare = || has_none("through.ribbon");
    let empty = || has_none("through.gift");
    for (name, holds, who) in [
        ("wishes.waits", open(), passes()),
        ("changing.comes", comes(), may(PASS)),
        ("changing.minds", open(), minds()),
        ("changing.bare", either().and(bare()), may(PASS)),
        ("changing.empty", open(), may(PASS).and(empty())),
    ] {
        all.extend(theirs(&db, name, holds, who).await?);
    }
    all.extend(theirs(&db, "gifts.waits", Gift::got.is(false), gets()).await?);
    let there = db.shared::<Reminders>()?;
    all.retain(|its| there.0.iter().any(|one| one.name == its.kind));
    all.sort_by_key(|one| (one.kind.clone(), one.record_id));
    Ok(Json(all))
}

fn changing() -> App {
    with(Module::new("changing"))
}
fn unsaid() -> App {
    let lowers = Rule::new(Vec::new(), |_| {
        "pg_catalog.lower('through.parcel_number') <> ''".to_owned()
    });
    let bare = either().and(has_none("through.ribbon")).and(lowers);
    let empty = may(PASS).and(has_none("through.gift"));
    let module = Module::new("changing")
        .reminder(Reminder::new("changing.bare", bare, may(PASS)))
        .reminder(Reminder::new(
            "changing.empty",
            Wish::passed.is(false),
            empty,
        ));
    with(module)
}
fn with(module: Module) -> App {
    let module = module
        .resource::<Ribbon>()
        .goes_with(Ribbon::gift_id)
        .reminder(Reminder::new("changing.comes", comes(), may(PASS)))
        .reminder(Reminder::new(
            "changing.minds",
            Wish::passed.is(false),
            minds(),
        ))
        .routes([
            post("/api/wish", SIGNED_IN, wish),
            post("/api/gift", SIGNED_IN, gift),
            post("/api/ribbon", SIGNED_IN, ribbon),
            get("/api/alone", SIGNED_IN, alone),
        ]);
    wishes().module(module).words(
        r#"{
                "changing.comes": {"en": "Something comes for a wish"},
                "changing.minds": {"en": "A wish is his to mind"},
                "changing.bare": {"en": "A wish comes with nothing"},
                "changing.empty": {"en": "Nothing is got for a wish"}
            }"#,
    )
}

struct Looks {
    name: &'static str,
    who: Client,
    open: Live,
    last: Value,
}
fn shown(list: &Value) -> Vec<(String, String)> {
    let word = |one: &Value, field: &str| one[field].as_str().unwrap().to_owned();
    let all = list["data"].as_array().unwrap().iter();
    let mut all: Vec<_> = all
        .map(|one| (word(one, "kind"), word(one, "record_id")))
        .collect();
    all.sort();
    all
}
impl Looks {
    async fn begins(name: &'static str, who: Client) -> Self {
        let mut open = who.live("/api/me/reminders").await;
        let last = open.next(Duration::from_secs(20)).await.unwrap();
        Self {
            name,
            who,
            open,
            last,
        }
    }
    async fn follows(&mut self, after: &str) {
        let now = shown(&json!({"data": self.who.get("/api/alone").await.ok()}));
        let anew = shown(&self.who.get("/api/me/reminders").await.ok());
        assert_eq!(anew, now, "{} after {after}", self.name);
        while shown(&self.last) != now {
            let next = self.open.next(Duration::from_secs(6)).await;
            self.last = next.unwrap_or_else(|| {
                let had = shown(&self.last);
                panic!("{} after {after}: open {had:?}, asked {now:?}", self.name)
            });
        }
    }
}

struct Dice(u64);
impl Dice {
    fn of<T: Clone>(&mut self, all: &[T]) -> T {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let most = u64::try_from(all.len()).unwrap();
        all[usize::try_from((self.0 >> 33) % most).unwrap()].clone()
    }
}

#[tokio::test]
async fn what_is_open_is_what_he_is_answered_whatever_was_changed() {
    walks(changing, 160).await;
}
#[tokio::test]
async fn what_does_not_say_how_it_is_found_is_there_too() {
    walks(unsaid, 90).await;
}

async fn walks(system: fn() -> App, steps: usize) {
    let halls = Halls::of(system()).await;
    let app = &halls.app;
    let other = app.again(system(), &[]).await;
    let names = ["ann", "bob", "cid", "dan", "eve", "fay", "gus"];
    let mut people = Vec::new();
    for name in names {
        people.push(app.person(name).await);
    }
    let mut ids = Vec::new();
    for who in &people {
        ids.push(who.account().await);
    }
    fn at(hall: &str) -> Option<(&str, &str)> {
        Some(("hall", hall))
    }
    app.grant(&ids[0], "head", at(&halls.house)).await;
    app.grant(&ids[1], "head", at(&halls.floor)).await;
    app.grant(&ids[1], "keeper", at(&halls.other)).await;
    app.grant(&ids[2], "deputy", None).await;
    app.grant(&ids[3], "keeper", None).await;
    stands_in(
        &people[0],
        &people[4],
        &["head"],
        json!({"until": day(app, 2)}),
    )
    .await;
    let mut all = Vec::new();
    for (nth, name) in names.into_iter().enumerate() {
        let from: &TestApp = if nth % 2 == 0 { app } else { &other };
        let who = from.anyone().signed_in(name, PASSWORD).await;
        all.push(Looks::begins(name, who).await);
    }
    let boss = app.admin().await;
    all.push(Looks::begins("the administrator", boss.copied()).await);

    let mut dice = Dice(27);
    let some = |n: usize| {
        (0..n)
            .map(|_| roka_values::made(app.now()))
            .collect::<Vec<_>>()
    };
    let (wishes, gifts, ribbons) = (some(5), some(4), some(3));
    let places = [&halls.house, &halls.floor, &halls.other];
    for step in 0..steps {
        let made = step < wishes.len() + gifts.len();
        let of = match step {
            _ if step < wishes.len() => wishes[step],
            _ => dice.of(&wishes),
        };
        let gift = match step.checked_sub(wishes.len()) {
            Some(nth) if made => gifts[nth],
            _ => dice.of(&gifts),
        };
        let (done, gone) = (
            dice.of(&[false, false, true]),
            !made && dice.of(&[false, true]),
        );
        let kind = match step {
            _ if step < wishes.len() => "wish",
            _ if made => "gift",
            _ => dice.of(&["wish", "gift", "ribbon", "ribbon", "ribbon"]),
        };
        let what = match kind {
            "wish" => {
                json!({"id": of, "done": done, "gone": false, "of": dice.of(&places), "made_by": dice.of(&ids)})
            }
            "gift" => json!({"id": gift, "done": done, "gone": gone, "of": of}),
            _ => {
                json!({"id": dice.of(&ribbons), "done": false, "gone": gone, "of": of, "gift": gift})
            }
        };
        let answer = boss.post(&format!("/api/{kind}"), what.clone()).await;
        assert!(
            [204, 409, 422].contains(&answer.status),
            "{what}: {}",
            answer.status
        );
        if step == 12 {
            let share = json!({"account_id": ids[5], "kind": "wish", "record_id": wishes[0], "permissions": ["wishes.pass"]});
            boss.post("/api/shares", share).await.ok();
        }
        if step == 18 {
            app.grant(&ids[6], "deputy", None).await;
            app.revoke(&ids[3], "keeper").await;
            other.hears(app).await;
            for one in &mut all {
                *one = Looks::begins(one.name, one.who.copied()).await;
            }
        }
        if step + 1 < steps && dice.of(&[true, true, false]) {
            continue;
        }
        other.hears(app).await;
        if dice.of(&[true, false, false]) {
            let nth = step % all.len();
            let one = &mut all[nth];
            *one = Looks::begins(one.name, one.who.copied()).await;
        }
        for one in &mut all {
            one.follows(&format!("step {step}, {kind} {what}")).await;
        }
    }
}

#[tokio::test]
async fn what_it_was_found_by_is_gone_and_so_is_it() {
    let halls = Halls::of(changing()).await;
    let boss = halls.app.admin().await;
    let ann = halls.app.person("ann").await;
    let hers = ann.account().await;
    halls
        .app
        .grant(&hers, "head", Some(("hall", &halls.house)))
        .await;
    let ids: Vec<Uuid> = (0..4).map(|_| roka_values::made(halls.app.now())).collect();
    let (wish, gift) = (ids[0], ids[1]);
    let put = async |kind: &str, what: Value| {
        let mut all = json!({"done": true, "gone": false});
        all.as_object_mut()
            .unwrap()
            .extend(what.as_object().unwrap().clone());
        boss.post(&format!("/api/{kind}"), all).await.ok();
    };
    put(
        "wish",
        json!({"id": wish, "of": halls.house, "made_by": hers}),
    )
    .await;
    put("gift", json!({"id": gift, "of": wish})).await;
    let mut open = Looks::begins("ann", ann).await;
    let mut has = async |n: usize| {
        let comes = |list: &Value| {
            let all = shown(list).into_iter();
            all.filter(|(kind, _)| kind == "changing.comes").count()
        };
        while comes(&open.last) != n {
            open.last = open.open.next(Duration::from_secs(3)).await.unwrap();
        }
    };
    has(0).await;
    let ribbon = |id: Uuid| json!({"id": id, "of": wish, "gift": gift});
    put("ribbon", ribbon(ids[2])).await;
    has(1).await;
    let mut gone = ribbon(ids[2]);
    gone["gone"] = json!(true);
    put("ribbon", gone).await;
    has(0).await;
    put("ribbon", ribbon(ids[3])).await;
    has(1).await;
    put("gift", json!({"id": gift, "of": wish, "gone": true})).await;
    has(0).await;
}

#[tokio::test]
async fn whom_it_does_not_concern_is_not_asked_for() {
    let halls = Halls::of(changing()).await;
    let (app, boss) = (&halls.app, halls.app.admin().await);
    let mut open = Vec::new();
    let mut costs = Vec::new();
    for name in ["ann", "bob", "cid", "dan"] {
        let who = app.person(name).await;
        app.grant(&who.account().await, "head", Some(("hall", &halls.floor)))
            .await;
        open.push((who.account().await, Looks::begins(name, who).await));
        let all = json!({"id": roka_values::made(app.now()), "done": false, "gone": false, "of": halls.other, "made_by": open[0].0});
        boss.post("/api/wish", all.clone()).await.ok();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let before = app.trips();
        boss.post("/api/wish", all).await.ok();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        costs.push(app.trips() - before);
    }
    assert!(costs[3] <= costs[1] + 1, "{costs:?}");
}

#[tokio::test]
async fn how_each_is_looked_at_again_is_told() {
    let app = TestApp::start(unsaid(), &[]).await;
    let all = app.program.chosen().await.unwrap();
    for (name, again, looks_at, unsaid) in [
        ("wishes.waits", "changed", json!(["wish"]), json!([])),
        (
            "changing.comes",
            "changed",
            json!(["ribbon", "wish"]),
            json!([]),
        ),
        (
            "changing.bare",
            "turned",
            json!(["pg_catalog.lower()", "ribbon", "wish"]),
            json!(["ribbon"]),
        ),
        (
            "changing.empty",
            "whole",
            json!(["gift", "wish"]),
            json!(["gift"]),
        ),
    ] {
        let mut all = all.as_array().unwrap().iter();
        let one = all.find(|one| one["name"] == name).unwrap();
        assert_eq!(one["again"], format!("reminders.{again}"), "{one}");
        assert_eq!((&one["looks_at"], &one["unsaid"]), (&looks_at, &unsaid));
    }
}

/// Another look at the rows of ribbons, of which nothing is ever told.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Bow {
    id: Id<Ribbon>,
}
impl Resource for Bow {
    const NAME: &'static str = "bow";
    const TABLE: &'static str = "through.ribbon";
    const SHOWN_ONLY: bool = true;
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[tokio::test]
async fn of_two_kinds_in_one_table_the_one_that_is_written_is_heard() {
    for _ in 0..6 {
        let looks = Module::new("bows").resource::<Bow>();
        let app = TestApp::start(unsaid().module(looks), &[]).await;
        let all = app.program.chosen().await.unwrap();
        let mut all = all.as_array().unwrap().iter();
        let bare = all.find(|one| one["name"] == "changing.bare").unwrap();
        assert_eq!(bare["again"], "reminders.turned", "{bare}");
        assert_eq!(bare["unsaid"], json!(["ribbon"]));
    }
}
