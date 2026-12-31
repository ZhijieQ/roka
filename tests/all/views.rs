#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeSet, time::Duration};

use roka::prelude::*;
use roka_testing::{Client, TestApp, json};

use crate::none_begins_with_a_database;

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
    assert_eq!(there(&ann, "view=waiting").await, "c a");
    assert_eq!(there(&ann, "view=late").await, "a");
    assert_eq!(there(&ben, "view=waiting").await, "");
    assert_eq!(
        there(&cid, "view=waiting&sort=due_at&state=open").await,
        "a e b"
    );
    assert_eq!(there(&cid, "view=mine&state=done").await, "d");
    assert_eq!(
        there(&ann, &format!("view=waiting&desk_id={SOUTH}")).await,
        "c"
    );
    let newest = app
        .sql::<String>("SELECT title FROM through.ticket ORDER BY id DESC", &[])
        .await;
    let his: Vec<_> = newest.into_iter().filter(|t| "bde".contains(t)).collect();
    assert_eq!(there(&cid, "view=mine").await, his.join(" "));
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
    let file = cid.copied().with_header("accept", "text/csv");
    let (_, file) = file.bytes("/api/tickets?view=late&columns=title").await;
    assert_eq!(String::from_utf8(file).unwrap().lines().count(), 3);
    let before = app.trips();
    there(&cid, "view=waiting").await;
    assert!(app.trips() - before <= 2, "{}", app.trips() - before);
}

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

#[tokio::test]
async fn without_an_index_that_finds_it_it_does_not_start() {
    let soon = Listing::new().view("soon", open(), [Ticket::due_at.up()]);
    let named = Ticket::title.is_one_of(["a", "b"].map(str::to_owned));
    let named = Listing::new().view("named", named, []);
    none_begins_with_a_database([
        (
            holding(soon),
            "through.ticket (state, due_at, id) (GET /api/tickets, for the view soon)",
        ),
        (
            holding(named),
            "one of through.ticket.title (GET /api/tickets, for the view named)",
        ),
    ])
    .await;
}

#[tokio::test]
async fn an_index_of_what_is_not_empty_finds_and_does_not_order() {
    let of_those = |also: &str| {
        format!(
            "DROP INDEX through.ticket_cost; CREATE INDEX ON through.ticket (cost) WHERE cost IS NOT NULL{also}"
        )
    };
    for (listing, also, wanting) in [
        (Listing::new().filter(Ticket::cost), "", false),
        (Listing::new().filter(Ticket::cost), " AND cost > 5", true),
        (Listing::new().sort(Ticket::cost), "", true),
    ] {
        let app = TestApp::start(holding(listing), &[]).await;
        let owner = app.owner_connection().await;
        owner.batch_execute(&of_those(also)).await.unwrap();
        let said = app.program.check_tables().await;
        let said = said.map_or_else(|why| format!("{why:#}"), |_| String::new());
        assert_eq!(said.contains("through.ticket.cost"), wanting, "{said}");
    }
}

#[tokio::test]
async fn nearly_all_needs_no_index_and_is_told_where_it_is_few() {
    let most = |rule: Rule<Ticket>, by| Listing::new().view_of_most("there", rule, [by]);
    let begun = || Ticket::opened_at.has_passed();
    none_begins_with_a_database([(
        holding(most(begun(), Ticket::opened_at.up())),
        "through.ticket.opened_at (GET /api/tickets)",
    )])
    .await;
    let app = TestApp::start(holding(most(begun(), Ticket::due_at.up())), &[]).await;
    let ben = app.person("ben").await;
    let sql = "INSERT INTO through.ticket (id, owner_id, desk_id, state, title, opened_at) SELECT gen_random_uuid(), $1::text::uuid, $2::text::uuid, 'open', 'a', now() - n * interval '1 day' FROM generate_series(1, 20000) n RETURNING 1";
    app.sql::<i32>(sql, &[&ben.account().await, &NORTH]).await;
    let owner = app.owner_connection().await;
    owner.batch_execute("ANALYZE through.ticket").await.unwrap();
    assert_eq!(app.program.check_tables().await.unwrap(), [""; 0]);
    let turned = "UPDATE through.ticket SET opened_at = opened_at + interval '19900 days'; ANALYZE through.ticket";
    owner.batch_execute(turned).await.unwrap();
    let told = app.program.check_tables().await.unwrap().join("\n");
    assert!(
        told.contains("the view there is said to be nearly all of through.ticket, and is about "),
        "{told}"
    );
}

#[test]
#[should_panic(expected = "does not say what its SQL looks at")]
fn one_whose_sql_does_not_say_what_it_looks_at_is_none() {
    let _ = Listing::<Ticket>::new().view("odd", Rule::new(Vec::new(), |_| "1 = 1".to_owned()), []);
}
#[tokio::test]
async fn by_a_field_not_everybody_sees_each_finds_what_he_sees() {
    let dear = open().and(Ticket::cost.more_than(5));
    let listing = listing()
        .filter(Ticket::cost)
        .sort(Ticket::cost)
        .sort_by([Ticket::state.up(), Ticket::cost.up()])
        .view("dear", dear, [Ticket::opened_at.up()]);
    let app = TestApp::start(holding(listing), &[]).await;
    let [ann, _, cid] = some(&app).await;
    let cost = "UPDATE through.ticket SET cost = n FROM (VALUES ('a', 3), ('b', 8), ('c', 9), ('d', 4)) v (t, n) WHERE title = t RETURNING 1";
    app.sql::<i32>(cost, &[]).await;
    app.grant(&cid.account().await, "auditor", Some(("desk", NORTH)))
        .await;
    ticket(&app, "f", (&cid, SOUTH, "open"), (1, None)).await;
    ticket(&app, "g", (&ann, SOUTH, "open"), (1, None)).await;

    assert_eq!(there(&cid, "cost=7").await, "e");
    assert_eq!(there(&cid, "cost=7,8&sort=cost").await, "e b");
    assert_eq!(there(&cid, "cost=4..7&sort=-cost").await, "e d");
    assert_eq!(there(&cid, "cost=").await, "f");
    assert_eq!(there(&cid, "cost=!&sort=cost").await, "a d e b");
    assert_eq!(there(&cid, "cost=!7&sort=cost").await, "a d b f");
    assert_eq!(there(&cid, "view=dear").await, "b e");
    assert_eq!(there(&ann, "cost=3").await, "");
    assert_eq!(there(&ann, "cost=1..100").await, "");
    assert_eq!(there(&ann, "cost=!").await, "");
    assert_eq!(there(&ann, "view=dear").await, "");
    let one_way = there(&ann, "sort=cost").await;
    let by_id = there(&ann, "cost=").await;
    assert_eq!(by_id.len(), "g c a".len(), "each looks as if it had none");
    let back: String = by_id.chars().rev().collect();
    assert_eq!(one_way, back, "without it they stand by their ids");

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

    let by_both = "/api/tickets?sort=state,cost&limit=50";
    let all = cid.get(by_both).await.ok();
    let part = cid.get(&format!("{by_both}&around=open")).await.ok();
    assert_eq!(titles(&part), titles(&all));
    let done = titles(&all).len() - there(&cid, "state=open").await.split(' ').count();
    assert_eq!(part["at"], done);
}
