//! What is seen at a glance (`GET /api/glances`): each for who asks, as he may see it; one that fails, is slow or is not for him
//! leaves the others, and the connections of everybody else; and live, only what has changed is worked out again.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use roka::{core::Topic, prelude::*};
use roka_testing::{Client, TestApp, json};

use crate::{none_begins, until};

use crate::views::{DESK, LOOK, NORTH, Remark, SOUTH, Ticket, listing, open, some, ticket};

const COUNT: Permission = Permission::new("tickets.count", "See what the desks have to do");

/// How often each of two was worked out.
#[derive(Default)]
struct Times {
    tickets: AtomicUsize,
    remarks: AtomicUsize,
}

fn holding(times: &Arc<Times>, glances: impl IntoIterator<Item = Glance>) -> App {
    let tickets = Module::new("tickets")
        .resource::<Ticket>()
        .resource::<Remark>()
        .place(DESK)
        .role(Role::new("clerk", "Clerk", &[LOOK]))
        .role(Role::new("counter", "Counter", &[COUNT]))
        .routes([list("/api/tickets", SIGNED_IN, listing())]);
    let glances = glances.into_iter().chain(usual()).chain(counting(times));
    App::new("tickets", "0.1.0")
        .migrations(migrations!("through"))
        .module(glances.fold(tickets, Module::glance))
}

fn usual() -> [Glance; 6] {
    [
        Glance::count("tickets.waiting", SIGNED_IN, listing(), "view=waiting"),
        Glance::count("tickets.late", LOOK, listing(), "view=late"),
        Glance::first("tickets.next", SIGNED_IN, listing(), "view=waiting", 2),
        Glance::new("tickets.desks", COUNT, async |db: Reader| {
            db.require_everywhere(COUNT)?;
            let desks = db
                .unchecked("how many desks have anything to do, for who counts them")
                .count(open())
                .await?;
            Ok(desks)
        }),
        // Its permission is held in places, and it never says over which it asks.
        Glance::new("tickets.forgot", LOOK, async |db: Reader| {
            db.unchecked("nobody is to get it").count(open()).await
        }),
        // Somebody's own, which is not there for anybody else.
        Glance::new("tickets.none", SIGNED_IN, async |db: Reader| {
            let nobodys: Id<Ticket> = uuid::Uuid::nil().into();
            db.find(nobodys).await.map(|ticket| ticket.title)
        }),
    ]
}

fn counting(times: &Arc<Times>) -> [Glance; 2] {
    let (t, r) = (times.clone(), times.clone());
    [
        Glance::new("counted.tickets", SIGNED_IN, move |db: Reader| {
            t.tickets.fetch_add(1, Ordering::Relaxed);
            async move { db.count(anyone::<Ticket>()).await }
        }),
        Glance::new("counted.remarks", SIGNED_IN, move |db: Reader| {
            r.remarks.fetch_add(1, Ordering::Relaxed);
            async move { db.count(anyone::<Remark>()).await }
        }),
    ]
}

/// One that waits in the database for longer than anybody waits for it, one whose SQL is wrong, and one that panics.
fn bad() -> [Glance; 4] {
    [
        // It says nowhere what it read: it would stay as it is for whoever keeps it open.
        Glance::new("bad.untold", SIGNED_IN, async |db: Reader| {
            db.scalar::<i64>("SELECT count(*) FROM through.ticket", &[])
                .await
        }),
        Glance::new("bad.slow", SIGNED_IN, async |db: Reader| {
            let sql = "SELECT pg_try_advisory_xact_lock_shared(4711) AND pg_sleep(20) IS NULL";
            db.scalar::<bool>(sql, &[]).await
        }),
        Glance::new("bad.wrong", SIGNED_IN, async |db: Reader| {
            db.scalar::<i64>("SELECT 1 / 0::bigint", &[]).await
        }),
        Glance::new("bad.panics", SIGNED_IN, async |db: Reader| {
            let none: Option<i64> = db.caller().key.map(|_| 1);
            #[allow(clippy::expect_used, reason = "it is to panic")]
            Ok(none.expect("nobody comes with a key here"))
        }),
    ]
}

async fn seen(who: &Client, names: &str) -> Value {
    let answer = who.get(&format!("/api/glances?names={names}")).await.ok();
    answer["glances"].clone()
}

#[tokio::test]
async fn each_is_for_who_asks_as_he_may_see_it() {
    let app = TestApp::start(holding(&Arc::default(), []), &[]).await;
    let [ann, ben, cid] = some(&app).await;
    let all = "tickets.waiting,tickets.late,tickets.next,tickets.desks,tickets.forgot,tickets.none,tickets.lost";
    let hers = seen(&ann, all).await;
    let no = |code: &str| json!({"value": null, "code": code});
    assert_eq!(
        hers["tickets.waiting"],
        json!({"value": {"total": 2, "total_is_capped": false}, "code": null})
    );
    // What she may not see says that, and nothing of what there is; and it is not taken for one that failed, nor for one there is none of.
    assert_eq!(hers["tickets.late"], no("not_allowed"));
    assert_eq!(hers["tickets.desks"], no("not_allowed"));
    assert_eq!(hers["tickets.none"], no("not_allowed"));
    assert_eq!(hers["tickets.lost"], no("unknown"));
    let his = seen(&cid, all).await;
    assert_eq!(his["tickets.waiting"]["value"]["total"], 3);
    assert_eq!(his["tickets.late"]["value"]["total"], 2);
    assert_eq!(his["tickets.desks"], no("not_allowed"));
    assert_eq!(his["tickets.forgot"], no("not_allowed"));
    let next = &his["tickets.next"]["value"];
    let titles: Vec<_> = next["data"].as_array().unwrap().iter().collect();
    assert_eq!(
        (&titles[0]["title"], &titles[1]["title"]),
        (&json!("b"), &json!("e"))
    );
    assert_eq!((next["more"].clone(), titles.len()), (json!(true), 2));
    // What is hidden of a row is hidden here too.
    assert!(!next.to_string().contains("\"cost\":7"), "{next}");
    // The list one goes on to has as many.
    let list = cid.get("/api/tickets?view=waiting").await.ok();
    assert_eq!(list["total"], his["tickets.waiting"]["value"]["total"]);
    assert_eq!(
        seen(&ben, all).await["tickets.waiting"]["value"]["total"],
        0
    );
    app.grant(&ben.account().await, "counter", None).await;
    assert_eq!(seen(&ben, all).await["tickets.desks"]["value"], 4);

    for wrong in [
        "",
        "?names=",
        "?names=,",
        "?name=tickets.late",
        "?names=tickets.late&view=late",
    ] {
        let no = ann.get(&format!("/api/glances{wrong}")).await;
        assert!([400, 422].contains(&no.status), "{wrong}: {}", no.status);
    }
    let many: Vec<_> = (0..51).map(|n| format!("tickets.n{n}")).collect();
    let many = format!("/api/glances?names={}", many.join(","));
    ann.get(&many).await.refused(400, "query_invalid");
    app.anyone()
        .get("/api/glances?names=tickets.waiting")
        .await
        .refused(401, "not_signed_in");
}

/// Each asks the database once, and nothing is asked for one that is not for him.
#[tokio::test]
async fn as_many_trips_as_there_are_glances() {
    let app = TestApp::start(holding(&Arc::default(), []), &[]).await;
    let [ann, _, cid] = some(&app).await;
    let trips = async |who: &Client, names: &str| {
        app.hears(&app).await;
        seen(who, names).await;
        let before = app.trips();
        seen(who, names).await;
        app.trips() - before
    };
    let one = trips(&cid, "tickets.waiting").await;
    let three = trips(&cid, "tickets.waiting,tickets.late,tickets.next").await;
    assert_eq!(three, one + 2);
    assert!(one <= 2, "{one}");
    assert_eq!(
        trips(&ann, "tickets.waiting,tickets.late,tickets.lost").await,
        one
    );
}

#[tokio::test]
async fn one_that_fails_or_is_slow_leaves_the_others() {
    let app = TestApp::start(holding(&Arc::default(), bad()), &[]).await;
    let [ann, _, cid] = some(&app).await;
    let all = "bad.slow,bad.wrong,bad.panics,bad.untold,tickets.waiting,tickets.late";
    let begun = Instant::now();
    let his = seen(&cid, all).await;
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(his["bad.slow"]["code"], "took_too_long");
    assert_eq!(his["bad.wrong"], json!({"value": null, "code": "failed"}));
    assert_eq!(his["bad.panics"]["code"], "failed");
    assert_eq!(his["bad.untold"]["code"], "failed");
    assert_eq!(his["tickets.waiting"]["value"]["total"], 3);
    assert_eq!(his["tickets.late"]["value"]["total"], 2);
    // Many have the slow one open: it has not the connections of all others, nor the places of the other glances.
    let mut slow = tokio::task::JoinSet::new();
    for _ in 0..30 {
        let cid = cid.copied();
        slow.spawn(async move { seen(&cid, "bad.slow").await["bad.slow"]["code"].clone() });
    }
    // The owner of the database sees the locks of all, but not what another role is asking.
    let going = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND objid = 4711 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
    until::holds("a slow one that is asked", async || {
        app.sql::<i64>(going, &[]).await != [0]
    })
    .await;
    let (mut answered, mut ended) = (0, None);
    while ended.is_none() {
        ann.get("/api/tickets").await.ok();
        assert_eq!(
            seen(&ann, "tickets.waiting").await["tickets.waiting"]["code"],
            json!(null)
        );
        answered += 1;
        ended = slow.try_join_next();
    }
    assert!(answered > 1, "they wait for the slow ones");
    while let Some(code) = ended {
        assert_eq!(code.unwrap(), "took_too_long");
        ended = slow.join_next().await;
    }
    // What nobody waits for any more is not gone on with in the database either.
    until::holds("the end of what nobody waits for", async || {
        app.sql::<i64>(going, &[]).await == [0]
    })
    .await;
}

/// Of what is open only that is worked out again which hangs on what has changed.
#[tokio::test]
async fn what_is_open_does_again_only_what_has_changed() {
    let times = Arc::new(Times::default());
    let app = TestApp::start(holding(&times, bad()), &[]).await;
    let [ann, _, cid] = some(&app).await;
    app.hears(&app).await;
    let done = || {
        let of = |one: &AtomicUsize| one.load(Ordering::Relaxed);
        (of(&times.tickets), of(&times.remarks))
    };
    let soon = Duration::from_secs(5);
    let names = "counted.tickets,counted.remarks,tickets.waiting,tickets.late,bad.wrong";
    let mut open = cid.live(&format!("/api/glances?names={names}")).await;
    let first = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(first["counted.tickets"]["value"], 4);
    assert_eq!(first["bad.wrong"]["code"], "failed");
    assert_eq!(done(), (1, 1));
    let tell = |what: &str| {
        app.context()
            .events
            .tell(BTreeSet::from([Topic::new(what)]))
    };
    for n in 1..=2 {
        ticket(&app, "new", (&cid, NORTH, "open"), (1, None)).await;
        tell("ticket");
        let next = open.next(soon).await.unwrap()["glances"].clone();
        assert_eq!(next["counted.tickets"]["value"], 4 + n);
        assert_eq!(next["tickets.waiting"]["value"]["total"], 3 + n);
        // The whole is sent, with what stayed as it was.
        assert_eq!(next["counted.remarks"], first["counted.remarks"]);
        assert_eq!(next["bad.wrong"], first["bad.wrong"]);
        assert_eq!(done(), (1 + usize::try_from(n).unwrap(), 1));
    }
    let remark = "INSERT INTO through.remark SELECT gen_random_uuid(), id, $1::text::uuid, false FROM through.ticket WHERE title = 'a' RETURNING 1";
    app.sql::<i32>(remark, &[&cid.account().await]).await;
    tell("remark");
    let next = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(next["counted.remarks"]["value"], 1);
    assert_eq!(done(), (3, 2));

    // A right that is taken away while he looks: all is another, and nothing he had by it stays.
    let boss = app.admin().await;
    let at = format!("/api/grants?account={}", cid.account().await);
    let held = boss.get(&at).await.ok();
    let grant = held["data"][0]["id"].as_str().unwrap();
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    let next = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(
        next["tickets.late"],
        json!({"value": null, "code": "not_allowed"})
    );
    // His own, without what is of the desk alone.
    assert_eq!(next["tickets.waiting"]["value"]["total"], 4);
    assert_eq!(done(), (4, 3));
    // And one that is given, in the place it is given for.
    let mut hers = ann
        .live("/api/glances?names=tickets.waiting,tickets.late")
        .await;
    let first = hers.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(first["tickets.waiting"]["value"]["total"], 2);
    app.grant(&ann.account().await, "clerk", Some(("desk", SOUTH)))
        .await;
    let next = hers.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(next["tickets.late"]["value"]["total"], 1);
}

/// One that is another by the clock alone is worked out again then, and the others are not.
#[tokio::test]
async fn one_that_holds_until_a_moment_is_another_from_then_on() {
    let times = Arc::new(Times::default());
    let ends = Arc::new(std::sync::OnceLock::<Timestamp>::new());
    let its = ends.clone();
    let clock = Glance::new("counted.clock", SIGNED_IN, move |db: Reader| {
        let ends = its.get().copied();
        async move {
            let ends = ends.unwrap();
            db.watch("ticket");
            let over = db.now() >= ends;
            if !over {
                db.holds_until(ends);
            }
            Ok(over)
        }
    });
    let app = TestApp::start(holding(&times, [clock]), &[]).await;
    let [_, _, cid] = some(&app).await;
    app.hears(&app).await;
    ends.set(app.now() + SignedDuration::from_secs(3)).unwrap();
    let names = "counted.clock,counted.remarks";
    let mut open = cid.live(&format!("/api/glances?names={names}")).await;
    let soon = Duration::from_secs(8);
    let first = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(first["counted.clock"]["value"], false);
    app.later(SignedDuration::from_secs(3));
    let next = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(next["counted.clock"]["value"], true);
    assert_eq!(times.remarks.load(Ordering::Relaxed), 1);
}

/// One session can look as another from one moment to the next: nothing the one was answered is given to the other.
#[tokio::test]
async fn what_is_open_keeps_nothing_for_another() {
    let app = TestApp::start(holding(&Arc::default(), []), &[]).await;
    let [ann, ..] = some(&app).await;
    let (boss, ann) = (app.admin().await, ann.account().await);
    let soon = Duration::from_secs(5);
    let mut open = boss
        .live("/api/glances?names=tickets.waiting,counted.remarks")
        .await;
    let first = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(first["tickets.waiting"]["value"]["total"], 4);
    let look = format!("/api/accounts/{ann}/look");
    boss.post(&look, json!({"why": "to see"})).await.ok();
    let remark = "INSERT INTO through.remark SELECT gen_random_uuid(), id, $1::text::uuid, false FROM through.ticket WHERE title = 'a' RETURNING 1";
    app.sql::<i32>(remark, &[&ann]).await;
    app.context()
        .events
        .tell([Topic::new("remark")].into_iter().collect::<BTreeSet<_>>());
    let next = open.next(soon).await.unwrap()["glances"].clone();
    assert_eq!(next["counted.remarks"]["value"], 1);
    assert_eq!(next["tickets.waiting"]["value"]["total"], 2);
}

/// Whoever writes a page has each by its name with what is in it.
#[tokio::test]
async fn the_client_knows_each_by_its_name() {
    let app = holding(&Arc::default(), []);
    let program = roka::Program::described(app).await.unwrap();
    let client = program.client().unwrap();
    let (_, said) = client.split_once("'GET /api/glances'").unwrap();
    let (_, said) = said.split_once("\"tickets.waiting\"?: {").unwrap();
    let said: String = said.chars().take(600).collect();
    assert!(said.contains("total: number"), "{said}");
    assert!(
        said.contains("\"not_allowed\" | \"took_too_long\""),
        "{said}"
    );
    let its = program.client_of("tickets", "@app/*/api", "@app/kit/api");
    let its = its.unwrap().unwrap();
    assert!(
        its.contains("interface $glances {\n") && its.contains("\"tickets.late\"?: {"),
        "{its}"
    );
    assert!(
        its.contains("  interface Glances extends $glances {}"),
        "{its}"
    );
    let rokas = program.client_of_roka().unwrap();
    assert!(rokas.contains("glances: Glances;") && rokas.contains("export interface Glances {"));
    assert!(!rokas.contains("tickets."));
    let parts = program.parts().unwrap();
    let late = json!({"name": "tickets.late", "access": "tickets.look"});
    assert!(parts["glances"].as_array().unwrap().contains(&late));
}

#[tokio::test]
async fn two_of_one_name_do_not_start() {
    let twice = Glance::count("tickets.late", LOOK, listing(), "view=late");
    none_begins([(
        holding(&Arc::default(), [twice]),
        "the glance tickets.late is there twice",
    )])
    .await;
}
#[tokio::test]
#[should_panic(
    expected = "through.ticket (state, due_at, id) (the glance tickets.soon, for the view soon)"
)]
async fn one_by_a_list_without_its_index_does_not_start() {
    let listing = Listing::new().view("soon", open(), [Ticket::due_at.up()]);
    let soon = Glance::count("tickets.soon", SIGNED_IN, listing, "view=soon");
    TestApp::start(holding(&Arc::default(), [soon]), &[]).await;
}
#[test]
#[should_panic(expected = "asks the list of ticket for what it does not give")]
fn one_that_asks_for_a_view_there_is_none_of_is_none() {
    let _ = Glance::count("tickets.lost", SIGNED_IN, listing(), "view=lost");
}
