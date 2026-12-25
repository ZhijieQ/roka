//! Some of a list under a name of their own (`?view=waiting`): what is in it and in which order the system says, whoever asks sees
//! no more by it than he sees anyway, and a page of it is as quick among very many as among few.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeSet, time::Duration};

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

pub(crate) const DESK: Place = Place::new("desk");
pub(crate) const LOOK: Permission =
    Permission::new("tickets.look", "See the tickets of a desk").in_places(&[DESK]);
const COST: Permission =
    Permission::new("tickets.cost", "See what a ticket costs").in_places(&[DESK]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum State {
    Open,
    Done,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Ticket {
    id: Id<Ticket>,
    owner_id: Id<Account>,
    desk_id: uuid::Uuid,
    state: State,
    pub(crate) title: String,
    opened_at: Timestamp,
    pub(crate) due_at: Option<Timestamp>,
    cost: Option<i32>,
}
impl Resource for Ticket {
    const NAME: &'static str = "ticket";
    const TABLE: &'static str = "through.ticket";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Ticket::owner_id.into())
    }
    fn places() -> Vec<PlaceColumn<Self>> {
        vec![DESK.in_column(Ticket::desk_id)]
    }
    fn visible() -> Rule<Self> {
        owned().or(may(LOOK))
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        // Whoever may, and else when it is due, which some never are: of those nobody can say it.
        let shown = Ticket::due_at.is(Timestamp::UNIX_EPOCH);
        vec![hidden(Ticket::cost, may(COST).or(shown))]
    }
}

/// Something said of a ticket to somebody, who is to answer.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Remark {
    id: Id<Remark>,
    ticket_id: Id<Ticket>,
    to_id: Id<Account>,
    answered: bool,
}
impl Resource for Remark {
    const NAME: &'static str = "remark";
    const TABLE: &'static str = "through.remark";
    fn visible() -> Rule<Self> {
        Remark::to_id.is_caller()
    }
}

pub(crate) fn open() -> Rule<Ticket> {
    Ticket::state.is(State::Open)
}
pub(crate) fn listing() -> Listing<Ticket> {
    let asked = Remark::to_id.is_caller().and(Remark::answered.is(false));
    Listing::new()
        .filter(Ticket::desk_id)
        .filter(Ticket::state)
        .sort(Ticket::due_at)
        .exported("tickets", 1000)
        .view("waiting", open(), [Ticket::opened_at.up()])
        .view(
            "late",
            open().and(Ticket::due_at.has_passed()),
            [Ticket::opened_at.up()],
        )
        .view("mine", owned(), [])
        .view("asked", named_by(Remark::ticket_id, asked), [])
}
fn holding(listing: Listing<Ticket>) -> App {
    let tickets = Module::new("tickets")
        .resource::<Ticket>()
        .resource::<Remark>()
        .place(DESK)
        .role(Role::new("clerk", "Clerk", &[LOOK]))
        .role(Role::new("auditor", "Auditor", &[COST]))
        .routes([list("/api/tickets", SIGNED_IN, listing).live()]);
    App::new("tickets", "0.1.0")
        .migrations(migrations!("through"))
        .module(tickets)
}

pub(crate) const NORTH: &str = "00000000-0000-4000-8000-000000000001";
pub(crate) const SOUTH: &str = "00000000-0000-4000-8000-000000000002";

/// Opened so many hours ago, and due so many hours from then on.
pub(crate) async fn ticket(
    app: &TestApp,
    title: &str,
    (whose, desk, state): (&Client, &str, &str),
    (ago, due): (i64, Option<i64>),
) -> String {
    let opened = app.now() - SignedDuration::from_hours(ago);
    let due = due.map(|hours| opened + SignedDuration::from_hours(hours));
    let sql = "INSERT INTO through.ticket (id, owner_id, desk_id, state, title, opened_at, due_at, cost) VALUES (gen_random_uuid(), $1::text::uuid, $2::text::uuid, $3, $4, $5, $6, 7) RETURNING id::text";
    let whose = whose.account().await;
    app.sql::<String>(sql, &[&whose, &desk, &state, &title, &opened, &due])
        .await
        .remove(0)
}

fn titles(page: &Value) -> Vec<&str> {
    let all = page["data"].as_array().unwrap().iter();
    all.map(|one| one["title"].as_str().unwrap()).collect()
}
async fn there(who: &Client, asked: &str) -> String {
    let page = who.get(&format!("/api/tickets?{asked}")).await.ok();
    if let Some(total) = page.get("total") {
        assert_eq!(total, titles(&page).len(), "{asked}");
    }
    titles(&page).join(" ")
}

/// Ann has two of her own, Cid sees all of the north, and Ben nothing.
pub(crate) async fn some(app: &TestApp) -> [Client; 3] {
    let (ann, ben, cid) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
    );
    app.grant(&cid.account().await, "clerk", Some(("desk", NORTH)))
        .await;
    ticket(app, "a", (&ann, NORTH, "open"), (9, Some(1))).await;
    ticket(app, "b", (&cid, NORTH, "open"), (30, None)).await;
    ticket(app, "c", (&ann, SOUTH, "open"), (20, Some(50))).await;
    ticket(app, "d", (&cid, NORTH, "done"), (40, Some(1))).await;
    ticket(app, "e", (&cid, NORTH, "open"), (10, Some(3))).await;
    [ann, ben, cid]
}

#[tokio::test]
async fn it_is_what_its_rule_says_of_what_he_sees() {
    let app = TestApp::start(holding(listing()), &[]).await;
    let [ann, ben, cid] = some(&app).await;
    assert_eq!(there(&cid, "view=waiting").await, "b e a");
    assert_eq!(there(&cid, "view=late").await, "e a");
    // Another sees his own by the same name, and is told of no other, by their number neither.
    assert_eq!(there(&ann, "view=waiting").await, "c a");
    assert_eq!(there(&ann, "view=late").await, "a");
    assert_eq!(there(&ben, "view=waiting").await, "");
    // With all else that is asked: narrowed, and in another order where he says one.
    assert_eq!(
        there(&cid, "view=waiting&sort=due_at&state=open").await,
        "a e b"
    );
    assert_eq!(there(&cid, "view=mine&state=done").await, "d");
    assert_eq!(
        there(&ann, &format!("view=waiting&desk_id={SOUTH}")).await,
        "c"
    );
    // Without an order of its own the newest come first, as always.
    let newest = app
        .sql::<String>("SELECT title FROM through.ticket ORDER BY id DESC", &[])
        .await;
    let his: Vec<_> = newest.into_iter().filter(|t| "bde".contains(t)).collect();
    assert_eq!(there(&cid, "view=mine").await, his.join(" "));
    // On and on, one at a time, and the place found in one view is none in another.
    let (mut all, mut next) = (Vec::new(), String::new());
    loop {
        let page = cid
            .get(&format!("/api/tickets?view=waiting&limit=1{next}"))
            .await
            .ok();
        all.extend(titles(&page).into_iter().map(str::to_owned));
        let Some(cursor) = page["next_cursor"].as_str() else {
            break;
        };
        let other = format!("/api/tickets?view=late&limit=1&cursor={cursor}");
        cid.get(&other).await.refused(400, "cursor_invalid");
        next = format!("&cursor={cursor}");
    }
    assert_eq!(all.join(" "), "b e a");
    // As a file.
    let file = cid.copied().with_header("accept", "text/csv");
    let (_, file) = file.bytes("/api/tickets?view=late&columns=title").await;
    assert_eq!(String::from_utf8(file).unwrap().lines().count(), 3);
    let before = app.trips();
    there(&cid, "view=waiting").await;
    assert!(app.trips() - before <= 2, "{}", app.trips() - before);
}

/// What it does not know is refused, and so not taken for all there are.
#[tokio::test]
async fn a_name_it_does_not_have_is_refused() {
    let app = TestApp::start(holding(listing()), &[]).await;
    let cid = &some(&app).await[2];
    for asked in [
        "view=lost",
        "view=",
        "view=waiting,late",
        "view=waiting&view=late",
        "view=!late",
    ] {
        let no = cid.get(&format!("/api/tickets?{asked}")).await;
        no.refused(400, "query_invalid");
        assert_eq!(no.body["faults"][0]["field"], "view", "{asked}");
    }
    let api = app.anyone().get("/api/openapi.json").await.ok();
    let all = &api["paths"]["/api/tickets"]["get"]["parameters"];
    let view = all.as_array().unwrap().iter().find(|p| p["name"] == "view");
    assert_eq!(
        view.unwrap()["schema"]["enum"],
        json!(["waiting", "late", "mine", "asked"])
    );
}

/// What comes into it, what goes, by another kind too, and a right that is taken away: whoever has it open sees it at once.
#[tokio::test]
async fn what_is_open_follows() {
    let app = TestApp::start(holding(listing()), &[]).await;
    let [_, ben, cid] = some(&app).await;
    let soon = Duration::from_secs(5);
    let mut open = cid.live("/api/tickets?view=waiting").await;
    assert_eq!(titles(&open.next(soon).await.unwrap()), ["b", "e", "a"]);
    let mut asked = cid.live("/api/tickets?view=asked").await;
    assert!(titles(&asked.next(soon).await.unwrap()).is_empty());
    let sql = "INSERT INTO through.remark SELECT gen_random_uuid(), id, $1::text::uuid, false FROM through.ticket WHERE title IN ('a', 'c') RETURNING 1";
    app.sql::<i32>(sql, &[&cid.account().await]).await;
    let told = BTreeSet::from([roka::core::Topic::new("remark")]);
    app.context().events.tell(told);
    // Of what he is asked about he sees that of his desk alone.
    assert_eq!(titles(&asked.next(soon).await.unwrap()), ["a"]);
    let boss = app.admin().await;
    let at = format!("/api/grants?account={}", cid.account().await);
    let held = boss.get(&at).await.ok();
    let grant = held["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    assert_eq!(titles(&open.next(soon).await.unwrap()), ["b", "e"]);
    assert!(titles(&asked.next(soon).await.unwrap()).is_empty());
    assert_eq!(there(&ben, "view=asked").await, "");
}

/// Oldest first of those that wait, an index in that order alone would go through all that are done.
#[tokio::test]
#[should_panic(
    expected = "through.ticket (state, due_at, id) (GET /api/tickets, for the view soon)"
)]
async fn without_an_index_that_finds_it_in_its_order_it_does_not_start() {
    let listing = Listing::new().view("soon", open(), [Ticket::due_at.up()]);
    TestApp::start(holding(listing), &[]).await;
}
#[tokio::test]
#[should_panic(expected = "one of through.ticket.title (GET /api/tickets, for the view named)")]
async fn without_any_index_on_what_it_looks_at_it_does_not_start() {
    let named = Ticket::title.is_one_of(["a", "b"].map(str::to_owned));
    let listing = Listing::new().view("named", named, []);
    TestApp::start(holding(listing), &[]).await;
}
#[test]
#[should_panic(expected = "does not say what its SQL looks at")]
fn one_whose_sql_does_not_say_what_it_looks_at_is_none() {
    let _ = Listing::<Ticket>::new().view("odd", Rule::new(Vec::new(), |_| "1 = 1".to_owned()), []);
}
/// A field that only some see is empty to all others, by whatever they ask for it: narrowed, in an order, leafed through or in a view.
#[tokio::test]
async fn by_a_field_not_everybody_sees_each_finds_what_he_sees() {
    let dear = open().and(Ticket::cost.more_than(5));
    let listing = listing().filter(Ticket::cost).sort(Ticket::cost).view(
        "dear",
        dear,
        [Ticket::opened_at.up()],
    );
    let app = TestApp::start(holding(listing), &[]).await;
    let [ann, _, cid] = some(&app).await;
    let cost = "UPDATE through.ticket SET cost = n FROM (VALUES ('a', 3), ('b', 8), ('c', 9), ('d', 4)) v (t, n) WHERE title = t RETURNING 1";
    app.sql::<i32>(cost, &[]).await;
    // `e` costs seven, as it was put in. Cid sees what those of the north cost, and one of his own in the south he sees without that.
    app.grant(&cid.account().await, "auditor", Some(("desk", NORTH)))
        .await;
    ticket(&app, "f", (&cid, SOUTH, "open"), (1, None)).await;
    // One of Ann's that is never due, and costs something as the others do.
    ticket(&app, "g", (&ann, SOUTH, "open"), (1, None)).await;

    assert_eq!(there(&cid, "cost=7").await, "e");
    assert_eq!(there(&cid, "cost=7,8&sort=cost").await, "e b");
    assert_eq!(there(&cid, "cost=4..7&sort=-cost").await, "e d");
    assert_eq!(there(&cid, "cost=").await, "f");
    assert_eq!(there(&cid, "cost=!&sort=cost").await, "a d e b");
    assert_eq!(there(&cid, "cost=!7&sort=cost").await, "a d b f");
    assert_eq!(there(&cid, "view=dear").await, "b e");
    // Ann sees two and what neither costs: whatever she tries, she learns nothing of it.
    assert_eq!(there(&ann, "cost=3").await, "");
    assert_eq!(there(&ann, "cost=1..100").await, "");
    assert_eq!(there(&ann, "cost=!").await, "");
    assert_eq!(there(&ann, "view=dear").await, "");
    let one_way = there(&ann, "sort=cost").await;
    let by_id = there(&ann, "cost=").await;
    assert_eq!(by_id.len(), "g c a".len(), "each looks as if it had none");
    let back: String = by_id.chars().rev().collect();
    assert_eq!(one_way, back, "without it they stand by their ids");

    // One at a time from either end, over the place where he sees it no more.
    for (asked, all) in [("sort=cost", "a d e b f"), ("sort=-cost", "f b e d a")] {
        assert_eq!(there(&cid, asked).await, all);
        let (mut found, mut next) = (Vec::new(), String::new());
        loop {
            let at = format!("/api/tickets?{asked}&limit=1{next}");
            let page = cid.get(&at).await.ok();
            found.extend(titles(&page).into_iter().map(str::to_owned));
            let Some(cursor) = page["next_cursor"].as_str() else {
                break;
            };
            next = format!("&cursor={cursor}");
        }
        assert_eq!(found.join(" "), all, "{asked}");
    }
}

/// By hand, alone on the machine: `cargo nextest run --release -p roka-tests --run-ignored only --no-capture -E "test(views::)"`.
#[tokio::test]
#[ignore = "a measurement, run by hand"]
#[allow(clippy::print_stdout, reason = "a measurement says what it measured")]
async fn a_page_among_a_hundred_thousand() {
    let app = TestApp::start(holding(listing()), &[]).await;
    let [ann, _, cid] = some(&app).await;
    many(&app).await;
    app.grant(&ann.account().await, "clerk", None).await;
    for (name, who) in [("ann, who sees all", &ann), ("cid, of one desk", &cid)] {
        for asked in [
            "view=waiting",
            "view=waiting&limit=50",
            "view=late",
            "view=mine",
            "view=asked",
            "limit=50",
        ] {
            let mut took = Vec::new();
            for _ in 0..40 {
                let begun = std::time::Instant::now();
                who.get(&format!("/api/tickets?{asked}")).await.ok();
                took.push(begun.elapsed());
            }
            took.sort();
            println!(
                "{name} {asked}: p50 {:?}, p90 {:?}, max {:?}",
                took[20], took[36], took[39]
            );
        }
    }
}

/// A hundred thousand, done but for one in fifty, the open ones the newest.
pub(crate) async fn many(app: &TestApp) {
    let fill = format!(
        "INSERT INTO through.ticket SELECT gen_random_uuid(), gen_random_uuid(), CASE WHEN n % 20 = 0 THEN '{NORTH}'::uuid ELSE gen_random_uuid() END,
           CASE WHEN n % 50 = 0 THEN 'open' ELSE 'done' END, 'n', now() - n * interval '1 minute' + CASE WHEN n % 50 = 0 THEN interval '1 year' ELSE interval '0' END, now() + n * interval '1 minute' - interval '1 day', 1
           FROM generate_series(1, 100000) n;
         ANALYZE through.ticket, through.remark;"
    );
    let owner = app.owner_connection().await;
    owner.batch_execute(&fill).await.unwrap();
}
