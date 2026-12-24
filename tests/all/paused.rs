//! What somebody holds does not count for a time, and then does again (`/api/pauses`, `tx.pause`); what he held on some day is told
//! afterwards (`/api/held`); and what was done says by which grant (`tx.by_right`).
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::Arc, time::Duration};

use roka::{
    permissions::{Pause, Permissions},
    prelude::*,
};
use roka_testing::{Client, PASSWORD, TestApp};
use uuid::Uuid;

use crate::stand_in::{
    APPROVE, CHIEF, Claim, EXEMPT, NORTH, OFFICE, SOUTH, approves, away, claim, day, stands_in,
    waiting,
};

const NOTHING: [String; 0] = [];

#[derive(Deserialize, Schema)]
struct Whose {
    account: Id<Account>,
    office: Option<Uuid>,
}

/// A system that has its own reasons: here, whenever it is asked.
async fn hold_back(tx: Tx, Json(input): Json<Whose>) -> Result<Json<Id<Pause>>> {
    let it = match input.office {
        Some(id) => {
            let what = (&CHIEF, OFFICE.at(id).into());
            tx.pause_role(input.account, what, None, "a certificate ran out")
                .await?
        }
        None => tx.pause(input.account, None, "looked into").await?,
    };
    Ok(Json(it.id))
}
async fn let_go(tx: Tx, Path(id): Path<Id<Pause>>) -> Result<()> {
    tx.go_on(id).await
}
/// Gives it as the system does, whatever is there.
async fn gives(tx: Tx, Json(input): Json<Whose>) -> Result<()> {
    let office = OFFICE.at(input.office.unwrap());
    tx.grant(input.account, &CHIEF, office).await
}

/// What takes a permission of one role and one of another.
async fn both_rights(tx: Tx, Path(id): Path<Id<Claim>>) -> Result<Json<Value>> {
    tx.unchanged(&tx.lock(id, may(APPROVE).and(may(EXEMPT))).await?)?;
    let right = tx.by_right(id);
    Ok(Json(json!({"of": right.of, "grants": right.grants})))
}

#[derive(Deserialize, Schema)]
struct Then {
    account: Id<Account>,
    at: Timestamp,
}
/// Whether he could approve in the north at that moment.
async fn could(db: Reader, Query(then): Query<Then>) -> Result<Json<bool>> {
    let all: Arc<Permissions> = db.shared()?;
    let held = all.held_then(&db, then.account, then.at).await?;
    let mut each = held.stands_for().iter().map(|one| &one.held).chain([&held]);
    let north = OFFICE.at(Uuid::parse_str(NORTH).unwrap());
    Ok(Json(
        each.any(|held| held.reach(APPROVE.name).covers(north)),
    ))
}

/// Closes somebody's account, as the system does whose person has gone.
async fn closes(tx: Tx, Json(input): Json<Whose>) -> Result<()> {
    tx.close_account(input.account).await
}

fn app() -> App {
    crate::stand_in::app().module(Module::new("desk").routes([
        post("/api/hold-back", SIGNED_IN, hold_back).refuses(roka::permissions::PAUSING),
        post("/api/let-go/{id}", SIGNED_IN, let_go),
        post("/api/gives", SIGNED_IN, gives),
        post("/api/both/{id}", SIGNED_IN, both_rights),
        get("/api/could", SIGNED_IN, could),
        post("/api/closes", SIGNED_IN, closes),
    ]))
}

pub(crate) async fn grant_of(app: &TestApp, account: &str, role: &str) -> String {
    let at = format!("/api/grants?account={account}");
    let all = app.admin().await.get(&at).await.ok();
    let mut all = all["data"].as_array().unwrap().iter();
    let one = all.find(|one| one["role"] == role).unwrap();
    one["id"].as_str().unwrap().to_owned()
}
/// The roles he held then, and as whom.
async fn held(who: &Client, account: &str, at: Timestamp) -> Vec<String> {
    let all = who
        .get(&format!("/api/held?account={account}&at={at}"))
        .await
        .ok();
    let all = all.as_array().unwrap().iter();
    all.map(|one| {
        let as_whom = if one["as_id"].is_null() {
            ""
        } else {
            " as another"
        };
        format!("{}{as_whom}", one["role"].as_str().unwrap())
    })
    .collect()
}
pub(crate) async fn begins(who: &Client, body: Value) -> String {
    let made = who.post("/api/pauses", body).await.ok();
    made["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn what_is_paused_does_not_count_and_then_does_again() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, _) = away(&app).await;
    let (a, cid) = (ann.account().await, app.person("cid").await);
    app.grant(&a, "chief", Some(("office", SOUTH))).await;
    let (north, south) = (
        claim(&app, &cid, NORTH).await,
        claim(&app, &cid, SOUTH).await,
    );
    let own = claim(&app, &ann, NORTH).await;
    // One grant: what the other gives stays, and whoever stands in for her has as much.
    let grants = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let mut grants = grants["data"].as_array().unwrap().iter();
    let there = grants.find(|one| one["place_id"] == NORTH).unwrap()["id"].clone();
    let one = begins(&boss, json!({"account_id": a, "grant_id": there})).await;
    assert_eq!(waiting(&ann).await, [south.as_str()]);
    assert_eq!(waiting(&ben).await, [south.as_str()]);
    approves(&ann, &north).await.refused(404, "not_found");
    // Then all of it, for another reason: she still signs in, and sees what is her own.
    let why = json!({"account_id": a, "why": "looked into", "until": app.now() + SignedDuration::from_mins(10)});
    let all = begins(&boss, why).await;
    assert_eq!(waiting(&ann).await, NOTHING);
    assert_eq!(waiting(&ben).await, NOTHING);
    ann.get(&format!("/api/claims/{own}")).await.ok();
    app.anyone().signed_in("ann", PASSWORD).await;
    let menu = ann.get("/api/me/permissions").await.ok();
    assert_eq!(menu["permissions"], json!([]));
    let seen = boss.get(&format!("/api/grants?account={a}")).await.ok();
    let seen = seen["data"].as_array().unwrap();
    assert!(seen.iter().all(|one| one["paused"] == true), "{seen:?}");
    // The one ends by hand, the other by its time: what still holds it back does.
    boss.delete(&format!("/api/pauses/{one}")).await.ok();
    boss.delete(&format!("/api/pauses/{one}"))
        .await
        .refused(404, "not_found");
    assert_eq!(waiting(&ann).await, NOTHING);
    app.later(SignedDuration::from_mins(10));
    assert_eq!(waiting(&ann).await.len(), 2);
    let list = async |more: &str| {
        let all = boss
            .get(&format!("/api/pauses?account={a}{more}"))
            .await
            .ok();
        all["data"].as_array().unwrap().len()
    };
    assert_eq!((list("").await, list("&over=true").await), (0, 2));
    drop(all);
    // The grant is the one it was.
    let still = boss.get(&format!("/api/grants?account={a}")).await.ok();
    assert!(
        still["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == there)
    );
}

#[tokio::test]
async fn who_may_pause_what_and_nobody_ends_his_own() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let ann = app.person("ann").await;
    let (ben, dan) = (app.person("ben").await, app.person("dan").await);
    let (a, b, d) = (
        ann.account().await,
        ben.account().await,
        dan.account().await,
    );
    let gives = json!({"name": "giver", "title": "Giver", "permissions": ["permissions.manage_grants", "claims.look", "claims.approve", "claims.file"]});
    boss.post("/api/roles", gives).await.ok();
    app.grant(&a, "giver", Some(("office", NORTH))).await;
    app.grant(&b, "chief", Some(("office", NORTH))).await;
    app.grant(&d, "chief", Some(("office", SOUTH))).await;
    // Hers to give, hers to pause; not what is elsewhere, nor all that somebody holds.
    let north = grant_of(&app, &b, "chief").await;
    let south = grant_of(&app, &d, "chief").await;
    let one = begins(&ann, json!({"account_id": b, "grant_id": north})).await;
    ann.post("/api/pauses", json!({"account_id": d, "grant_id": south}))
        .await
        .refused(404, "not_found");
    ann.post("/api/pauses", json!({"account_id": b}))
        .await
        .refused(403, "not_allowed");
    ben.post("/api/pauses", json!({"account_id": a}))
        .await
        .refused(403, "not_allowed");
    ann.delete(&format!("/api/pauses/{one}")).await.ok();
    // Her own she may lay down, and not take up again.
    let own = grant_of(&app, &a, "giver").await;
    let other = json!({"name": "giver_too", "title": "Giver", "permissions": ["permissions.manage_grants", "claims.look", "claims.approve", "claims.file"]});
    boss.post("/api/roles", other).await.ok();
    app.grant(&a, "giver_too", Some(("office", NORTH))).await;
    let own = begins(&ann, json!({"account_id": a, "grant_id": own})).await;
    let no = ann.delete(&format!("/api/pauses/{own}")).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "not_to_oneself");
    boss.delete(&format!("/api/pauses/{own}")).await.ok();
    // Somebody is left who may do everything.
    let me = boss.account().await;
    boss.post("/api/pauses", json!({"account_id": me}))
        .await
        .refused(422, "last_administrator");
    let past = json!({"account_id": b, "until": app.now()});
    boss.post("/api/pauses", past)
        .await
        .refused(422, "until_has_passed");
}

#[tokio::test]
async fn given_anew_it_stays_paused_and_taken_back_it_does_not() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, cid) = (app.person("ann").await, app.person("cid").await);
    let a = ann.account().await;
    let one = claim(&app, &cid, NORTH).await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    let first = grant_of(&app, &a, "chief").await;
    let north = json!({"account": a, "office": NORTH});
    let pause = boss.post("/api/hold-back", north.clone()).await.ok();
    let pause = pause.as_str().unwrap();
    assert_eq!(waiting(&ann).await, NOTHING);
    // Moved about, by hand and by the code: what is held back is held back still, and says what it was.
    let until = json!({"account_id": a, "role": "chief", "scope": "place", "place_kind": "office", "place_id": NORTH, "until": day(&app, 9)});
    boss.post("/api/grants", until).await.ok();
    assert_eq!(waiting(&ann).await, NOTHING);
    boss.post("/api/gives", north.clone()).await.ok();
    assert_eq!(waiting(&ann).await, NOTHING);
    let now = grant_of(&app, &a, "chief").await;
    let was = boss.get(&format!("/api/grants/{first}")).await.ok();
    assert!(now != first && was["ended_at"].is_string(), "{was}");
    // Given by the code as he has it, it is the same one.
    boss.post("/api/gives", north.clone()).await.ok();
    assert_eq!(grant_of(&app, &a, "chief").await, now);
    let go = format!("/api/let-go/{pause}");
    boss.post(&go, json!({})).await.ok();
    boss.post(&go, json!({})).await.ok();
    assert_eq!(waiting(&ann).await, [one.as_str()]);
    // Taken back while it is held back, and given again some day: it counts.
    boss.post("/api/hold-back", north.clone()).await.ok();
    boss.delete(&format!("/api/grants/{now}")).await.ok();
    boss.post("/api/gives", north).await.ok();
    assert_eq!(waiting(&ann).await, [one.as_str()]);
}

#[tokio::test]
async fn what_he_held_on_some_day_is_told_afterwards() {
    let app = TestApp::start(app(), &[("APP_REGISTRATION", "open")]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, _) = away(&app).await;
    let (a, b) = (ann.account().await, ben.account().await);
    let minute = SignedDuration::from_mins(1);
    let step = || {
        let at = app.now();
        app.later(minute);
        at
    };
    let both = step();
    let paused = begins(&boss, json!({"account_id": a})).await;
    let while_paused = step();
    boss.delete(&format!("/api/pauses/{paused}")).await.ok();
    let after = step();
    boss.post(&format!("/api/accounts/{a}/disable"), json!({}))
        .await
        .ok();
    let while_shut = step();
    boss.post(&format!("/api/accounts/{a}/enable"), json!({}))
        .await
        .ok();
    let role = |permissions: Value| json!({"title": "Chief", "permissions": permissions, "disabled": false});
    let less = role(json!(["claims.look"]));
    boss.put("/api/roles/chief", less).await.ok();
    let with_less = step();
    let grant = grant_of(&app, &a, "chief").await;
    boss.delete(&format!("/api/grants/{grant}")).await.ok();
    let gone = app.now();
    // As it was, whatever has become of it since.
    for (at, hers, his) in [
        (both, vec!["chief"], vec!["chief as another"]),
        (while_paused, vec![], vec![]),
        (after, vec!["chief"], vec!["chief as another"]),
        (while_shut, vec![], vec![]),
        (with_less, vec!["chief"], vec!["chief as another"]),
        (gone, vec![], vec![]),
        (both - minute, vec![], vec![]),
    ] {
        assert_eq!(held(&boss, &a, at).await, hers, "{at}");
        assert_eq!(held(&boss, &b, at).await, his, "{at}");
    }
    let then = |at: Timestamp| format!("/api/held?account={a}&at={at}");
    let could = async |at| boss.get(&then(at)).await.ok()[0]["permissions"].clone();
    assert_eq!(could(after).await.as_array().unwrap().len(), 3);
    assert_eq!(could(with_less).await, json!(["claims.look"]));
    for (who, at, yes) in [
        (&a, both, true),
        (&b, both, true),
        (&a, while_paused, false),
        (&b, with_less, false),
    ] {
        let asked = format!("/api/could?account={who}&at={at}");
        assert_eq!(boss.get(&asked).await.ok(), json!(yes), "{at}");
    }
    // Everybody may ask it of himself; of others, who gives roles, and only there.
    assert_eq!(held(&ben, &b, both).await, ["chief as another"]);
    ben.get(&then(both)).await.refused(403, "not_allowed");
    let dan = app.person("dan").await;
    let gives =
        json!({"name": "giver", "title": "Giver", "permissions": ["permissions.manage_grants"]});
    boss.post("/api/roles", gives).await.ok();
    app.grant(&dan.account().await, "giver", Some(("office", SOUTH)))
        .await;
    assert_eq!(held(&dan, &a, both).await, NOTHING);
    boss.get(&then(day(&app, 1)))
        .await
        .refused(422, "at_is_to_come");
    // It goes when the audit of that time does: the round asks it of a time half a year ago, which the database's clock says.
    let forget = Permissions::forget_before(app.context(), app.now() + minute);
    forget.await.unwrap();
    assert_eq!(held(&boss, &a, both).await, NOTHING);
    let left = "SELECT count(*) FROM roka_permissions.grant WHERE ended_at IS NOT NULL";
    assert_eq!(app.sql::<i64>(left, &[]).await, [0]);
}

#[tokio::test]
async fn what_was_done_says_by_which_grant() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let (a, b) = (ann.account().await, ben.account().await);
    let cid = app.person("cid").await;
    let through = async |claim: &str| {
        let sql = "SELECT approved_through::text FROM through.claim WHERE id::text = $1";
        let kept = app.sql::<String>(sql, &[&claim]).await.remove(0);
        let sql =
            "SELECT grants::text FROM roka.audit WHERE record_id::text = $1 AND op = 'update'";
        assert_eq!(app.sql::<String>(sql, &[&claim]).await, [kept.as_str()]);
        kept.trim_matches(['{', '}']).to_owned()
    };
    // Hers, and the same where somebody does it for her.
    let hers = grant_of(&app, &a, "chief").await;
    for who in [&ann, &ben] {
        let one = claim(&app, &cid, NORTH).await;
        approves(who, &one).await.ok();
        assert_eq!(through(&one).await, hers);
    }
    // Of several the tightest, whichever was given first: in the office before everywhere.
    app.grant(&b, "chief", None).await;
    let everywhere = grant_of(&app, &b, "chief").await;
    app.grant(&b, "chief", Some(("office", SOUTH))).await;
    let south = grant_of(&app, &b, "chief").await;
    let (one, two) = (
        claim(&app, &cid, SOUTH).await,
        claim(&app, &cid, NORTH).await,
    );
    approves(&ben, &one).await.ok();
    approves(&ben, &two).await.ok();
    assert_eq!(through(&one).await, south);
    assert_eq!(through(&two).await, everywhere);
    // What two grants give only together is by both.
    app.grant(&a, "auditor", None).await;
    let auditor = grant_of(&app, &a, "auditor").await;
    let three = claim(&app, &cid, NORTH).await;
    let by = ann
        .post(&format!("/api/both/{three}"), json!({}))
        .await
        .ok();
    assert_eq!(by, json!({"of": null, "grants": [hers, auditor]}));
    // By no grant: it was shared with him.
    let dan = app.person("dan").await;
    let share = json!({"account_id": dan.account().await, "kind": "claim", "record_id": three, "permissions": ["claims.look", "claims.approve"]});
    app.admin().await.post("/api/shares", share).await.ok();
    approves(&dan, &three).await.ok();
    assert_eq!(through(&three).await, "");
    // The audit says it, and what it names is found when it is over too.
    let boss = app.admin().await;
    boss.delete(&format!("/api/grants/{hers}")).await.ok();
    let found = boss.get(&format!("/api/audit?account={a}")).await.ok();
    let mut found = found["data"].as_array().unwrap().iter();
    assert!(found.any(|line| line["by"]["grants"][0]["id"] == json!(hers)));
    let was = boss.get(&format!("/api/grants/{hers}")).await.ok();
    assert_eq!(
        (&was["role"], &was["place_id"]),
        (&json!("chief"), &json!(NORTH))
    );
    assert!(was["ended_at"].is_string());
}

/// What is paused goes from what is open at once, and comes back when it ends by its time.
#[tokio::test]
async fn what_is_open_hears_of_a_pause() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, _, _) = away(&app).await;
    let (a, cid) = (ann.account().await, app.person("cid").await);
    claim(&app, &cid, NORTH).await;
    let soon = Duration::from_secs(5);
    let mut open = ann.live("/api/claims").await;
    let how_many = |said: Option<Value>| said.unwrap()["data"].as_array().unwrap().len();
    assert_eq!(how_many(open.next(soon).await), 1);
    let second = SignedDuration::from_secs(1);
    let short = json!({"account_id": a, "until": app.now() + second * 2});
    begins(&boss, short).await;
    assert_eq!(how_many(open.next(soon).await), 0);
    // The clock of a test stands; what is open wakes by itself all the same.
    app.later(second * 2);
    assert_eq!(how_many(open.next(soon).await), 1);
}

/// At once: nothing is done by what is paused already, two who give the same leave one, and another instance has it so.
#[tokio::test]
async fn at_once_and_on_another_instance() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, _) = away(&app).await;
    let (a, cid) = (ann.account().await, app.person("cid").await);
    stands_in(&ann, &ben, &["chief"], json!({"until": day(&app, 2)})).await;
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (ann, one) = (ann.copied(), claim(&app, &cid, NORTH).await);
        all.spawn(async move { approves(&ann, &one).await.status });
    }
    begins(&boss, json!({"account_id": a})).await;
    let each = all.join_all().await;
    assert!(each.iter().all(|s| [200, 404].contains(s)), "{each:?}");
    let sql = "SELECT count(*) FROM through.claim WHERE state = 'approved'";
    let done = each.iter().filter(|s| **s == 200).count();
    assert_eq!(
        app.sql::<i64>(sql, &[]).await,
        [i64::try_from(done).unwrap()]
    );
    let other = app.again(self::app(), &[]).await;
    let there = other.anyone().signed_in("ann", PASSWORD).await;
    assert_eq!(waiting(&there).await, NOTHING);
    let mut gives = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let (boss, until) = (boss.copied(), day(&app, 3));
        let body = json!({"account_id": a, "role": "chief", "scope": "place", "place_kind": "office", "place_id": SOUTH, "until": until});
        gives.spawn(async move { boss.post("/api/grants", body).await.status });
    }
    let each = gives.join_all().await;
    assert!(each.iter().all(|status| *status == 201), "{each:?}");
    let sql = "SELECT count(*) FROM roka_permissions.grant WHERE account_id::text = $1 AND place_id::text = $2 AND ended_at IS NULL";
    assert_eq!(app.sql::<i64>(sql, &[&a, &SOUTH]).await, [1]);
}

/// The last administrator who counts is not held back, and one who was held back for a time is one again when that is over.
#[tokio::test]
async fn an_administrator_is_always_left() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.account().await;
    let ann = app.person("ann").await;
    let a = ann.account().await;
    let desk = app.person("cid").await;
    let hold = async |whom: &str| {
        let whose = json!({"account": whom, "office": null});
        desk.post("/api/hold-back", whose).await
    };
    hold(&boss).await.refused(422, "last_administrator");
    app.grant(&a, "administrator", None).await;
    // Ann holds the other back for a while: then she is the last.
    let until = app.now() + SignedDuration::from_mins(5);
    let while_away = json!({"account_id": boss, "until": until});
    ann.post("/api/pauses", while_away).await.ok();
    hold(&a).await.refused(422, "last_administrator");
    app.later(SignedDuration::from_mins(6));
    hold(&a).await.ok();
    hold(&boss).await.refused(422, "last_administrator");
}

/// What it costs to know what somebody holds, among a hundred thousand accounts that each hold three grants and had two more. By hand,
/// alone on the machine: `cargo nextest run --release -p roka-tests --run-ignored only --no-capture -E "test(paused::)"`.
#[tokio::test]
#[ignore = "a measurement, run by hand"]
#[allow(clippy::print_stdout, reason = "a measurement says what it measured")]
async fn what_he_holds_among_a_hundred_thousand() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let boss = app.admin().await.copied();
    let took = async |name: &str| {
        let (a, now) = (ann.account().await, app.now());
        for (who, at) in [
            (&ann, "/api/me/permissions".to_owned()),
            (&ben, "/api/me/permissions".to_owned()),
            (&boss, format!("/api/held?account={a}&at={now}")),
        ] {
            let mut took = Vec::new();
            for _ in 0..100 {
                let begun = std::time::Instant::now();
                who.get(&at).await.ok();
                took.push(begun.elapsed());
            }
            took.sort();
            println!("{name} {at}: p50 {:?}, p90 {:?}", took[50], took[90]);
        }
        let mut took = Vec::new();
        for _ in 0..100 {
            let one = claim(&app, &boss, NORTH).await;
            let begun = std::time::Instant::now();
            approves(&ann, &one).await.ok();
            took.push(begun.elapsed());
        }
        took.sort();
        println!("{name} approve: p50 {:?}, p90 {:?}", took[50], took[90]);
    };
    took("alone,").await;
    let fill = "INSERT INTO roka_accounts.account (id, kind, state, created_at) SELECT gen_random_uuid(), 'person', 'active', now() FROM generate_series(1, 100000);
         INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at, ended_at)
           SELECT gen_random_uuid(), a.id, 'chief', 'place', 'office', gen_random_uuid(), now() - interval '9 days', CASE WHEN n > 3 THEN now() - interval '1 day' END FROM roka_accounts.account a, generate_series(1, 5) n;
         INSERT INTO roka_permissions.pause (id, account_id, why, begun_at) SELECT gen_random_uuid(), id, '', now() FROM roka_accounts.account WHERE random() < 0.02;
         ANALYZE roka_accounts.account, roka_permissions.grant, roka_permissions.pause;";
    app.owner_connection()
        .await
        .batch_execute(fill)
        .await
        .unwrap();
    app.sql::<i64>("WITH gone AS (DELETE FROM roka_permissions.pause WHERE account_id::text = ANY ($1) RETURNING 1) SELECT count(*) FROM gone", &[&vec![ann.account().await, ben.account().await, boss.account().await]]).await;
    took("among many,").await;
    let more = "INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at)
           SELECT gen_random_uuid(), account_id, role, scope, place_kind, gen_random_uuid(), now() FROM roka_permissions.grant, generate_series(1, 30) WHERE account_id::text = $1 AND ended_at IS NULL RETURNING 1::bigint";
    app.sql::<i64>(more, &[&ann.account().await]).await;
    took("she with thirty more,").await;
}

pub(crate) async fn role(boss: &Client, name: &str, permissions: &[&str]) {
    let new = json!({"name": name, "title": name, "permissions": permissions});
    boss.post("/api/roles", new).await.ok();
}
fn helper(permissions: &[&str], disabled: bool) -> Value {
    json!({"title": "helper", "permissions": permissions, "disabled": disabled})
}

#[tokio::test]
async fn nobody_puts_into_a_role_what_is_not_his_own_for_good() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let (a, b) = (ann.account().await, ben.account().await);
    let head = ["permissions.manage_roles", "claims.look", "claims.approve"];
    role(&boss, "head", &head).await;
    role(&boss, "helper", &["claims.look"]).await;
    app.grant(&a, "head", None).await;
    app.grant(&b, "helper", None).await;
    stands_in(&ann, &ben, &["head"], json!({"until": day(&app, 1)})).await;
    // What he may do for her he does not put into a role that he has himself, nor into a new one.
    let refused = |answer: roka_testing::Answer, why: &str| {
        answer.refused(403, "not_allowed");
        assert_eq!(answer.body["reason"], why, "{}", answer.body);
    };
    let more = helper(&["claims.look", "claims.approve"], false);
    let put = ben.put("/api/roles/helper", more.clone()).await;
    refused(put, "not_yours_to_give");
    let new = json!({"name": "another", "title": "another", "permissions": ["claims.approve"]});
    refused(ben.post("/api/roles", new).await, "not_yours_to_give");
    // Who has it himself does, and one that was out of use comes back with all that is in it, so all of it has to be his.
    ann.put("/api/roles/helper", more).await.ok();
    let with_other = ["claims.look", "claims.exempt"];
    let out = helper(&with_other, true);
    boss.put("/api/roles/helper", out).await.ok();
    let back = ann.put("/api/roles/helper", helper(&with_other, false));
    refused(back.await, "not_yours_to_give");
    // Who has it till a day has nothing to put where it stays.
    let until =
        json!({"account_id": b, "role": "head", "scope": "everything", "until": day(&app, 1)});
    boss.post("/api/grants", until).await.ok();
    let new = json!({"name": "another", "title": "another", "permissions": ["claims.approve"]});
    refused(ben.post("/api/roles", new).await, "longer_than_his");
}

#[tokio::test]
async fn who_will_hold_more_is_not_got_hold_of_before() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let desk = app.person("desk").await;
    role(&boss, "front_desk", &["accounts.manage"]).await;
    app.grant(&desk.account().await, "front_desk", None).await;
    role(&boss, "resting", &["claims.approve"]).await;
    let resting = json!({"title": "resting", "permissions": ["claims.approve"], "disabled": true});
    let mut accounts = Vec::new();
    for name in [
        "paused",
        "to_come",
        "out_of_use",
        "stands_in",
        "gone",
        "none",
    ] {
        accounts.push(app.person(name).await.account().await);
    }
    let [paused, to_come, out_of_use, by, gone, none] = &accounts[..] else {
        unreachable!()
    };
    app.grant(paused, "administrator", None).await;
    begins(&boss, json!({"account_id": paused, "until": day(&app, 1)})).await;
    let later = json!({"account_id": to_come, "role": "administrator", "scope": "everything", "begins_at": day(&app, 1)});
    boss.post("/api/grants", later).await.ok();
    app.grant(out_of_use, "resting", None).await;
    boss.put("/api/roles/resting", resting).await.ok();
    let ann = app.person("ann").await;
    app.grant(&ann.account().await, "chief", None).await;
    let next_week = json!({"for_id": ann.account().await, "by_id": by, "roles": ["chief"], "begins_at": day(&app, 7), "until": day(&app, 8)});
    ann.post("/api/stand-ins", next_week).await.ok();
    // What was taken from him, he will not have.
    app.grant(gone, "chief", None).await;
    let was = grant_of(&app, gone, "chief").await;
    boss.delete(&format!("/api/grants/{was}")).await.ok();
    for (account, refused) in [
        (paused, true),
        (to_come, true),
        (out_of_use, true),
        (by, true),
        (gone, false),
        (none, false),
    ] {
        for (what, body) in [("link", json!({"in_hand": true})), ("disable", json!({}))] {
            let at = format!("/api/accounts/{account}/{what}");
            let answer = desk.post(&at, body).await;
            if refused {
                answer.refused(403, "not_allowed");
                assert_eq!(answer.body["reason"], "holds_more", "{at}");
            } else {
                answer.ok();
            }
        }
    }
}

#[tokio::test]
async fn nobody_ends_his_own_pause_by_another_right() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    let (a, b) = (ann.account().await, ben.account().await);
    let gives = [
        "permissions.manage_grants",
        "claims.look",
        "claims.approve",
        "claims.file",
    ];
    role(&boss, "giver", &gives).await;
    for (account, role) in [(&a, "giver"), (&a, "chief"), (&b, "chief")] {
        app.grant(account, role, None).await;
    }
    let until = json!({"until": day(&app, 1)});
    stands_in(&ann, &ben, &["giver"], until).await;
    // Neither his own nor hers, by what he may do as she.
    let grant = grant_of(&app, &a, "chief").await;
    let mut hers = String::new();
    for account in [&b, &a] {
        let grant = grant_of(&app, account, "chief").await;
        hers = begins(&boss, json!({"account_id": account, "grant_id": grant})).await;
        let over = ben.delete(&format!("/api/pauses/{hers}")).await;
        over.refused(403, "not_allowed");
    }
    // Nor she by what else she has: to give it up and take it again.
    let over = ann.delete(&format!("/api/pauses/{hers}")).await;
    over.refused(403, "not_allowed");
    ann.delete(&format!("/api/grants/{grant}")).await;
    let again = json!({"account_id": a, "role": "chief", "scope": "everything"});
    ann.post("/api/grants", again)
        .await
        .refused(403, "not_allowed");
    assert!(
        !held(&boss, &a, app.now())
            .await
            .contains(&"chief".to_owned())
    );
}

#[tokio::test]
async fn of_two_administrators_who_pause_each_other_at_once_one_is_left() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let ann = app.person("ann").await;
    let (a, b) = (ann.account().await, boss.account().await);
    app.grant(&a, "administrator", None).await;
    for _ in 0..3 {
        tokio::join!(
            boss.post("/api/pauses", json!({"account_id": a})),
            ann.post("/api/pauses", json!({"account_id": b})),
        );
        let left = "SELECT count(*) FROM roka_permissions.held(now() + interval '10 years') WHERE role = 'administrator'";
        assert_eq!(app.sql::<i64>(left, &[]).await, [1]);
        let anew = "WITH p AS (UPDATE roka_permissions.pause SET ended_at = begun_at RETURNING 1) SELECT count(*) FROM p";
        app.sql::<i64>(anew, &[]).await;
    }
}

/// What is given for later does not take the place of what he has now, though that is paused.
#[tokio::test]
async fn what_is_paused_is_not_replaced_by_what_is_to_begin() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let a = app.person("ann").await.account().await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    let later = json!({"account_id": a, "role": "chief", "scope": "place", "place_kind": "office", "place_id": NORTH, "begins_at": day(&app, 30)});
    let again = boss.post("/api/grants", later.clone()).await;
    again.refused(422, "held_already");
    let pause = begins(&boss, json!({"account_id": a})).await;
    let paused = boss.post("/api/grants", later).await;
    paused.refused(422, "held_already");
    let over = format!("/api/pauses/{pause}");
    boss.delete(&over).await.ok();
    assert_eq!(held(&boss, &a, app.now()).await, ["chief"]);
}

/// The system holds back a role he has not been given: whoever may give it lets it go on, before it is given and after.
#[tokio::test]
async fn a_role_paused_before_it_was_given_goes_on_as_it_is_given() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, cid) = (app.person("ann").await, app.person("cid").await);
    let a = ann.account().await;
    let whose = json!({"account": a, "office": NORTH});
    let pause = async || {
        let id = cid.post("/api/hold-back", whose.clone()).await.ok();
        format!("/api/pauses/{}", id.as_str().unwrap())
    };
    let one = pause().await;
    cid.delete(&one).await.refused(403, "not_allowed");
    boss.delete(&one).await.ok();
    let two = pause().await;
    app.grant(&a, "chief", Some(("office", NORTH))).await;
    assert_eq!(held(&boss, &a, app.now()).await, NOTHING);
    boss.delete(&two).await.ok();
    assert_eq!(held(&boss, &a, app.now()).await, ["chief"]);
}

#[tokio::test]
async fn who_closed_his_account_held_nothing_after() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    for disabled in [false, true] {
        let who = app.person(if disabled { "dan" } else { "ann" }).await;
        let id = who.account().await;
        app.grant(&id, "chief", Some(("office", NORTH))).await;
        app.later(SignedDuration::from_mins(1));
        let before = app.now();
        app.later(SignedDuration::from_mins(1));
        if disabled {
            let at = format!("/api/accounts/{id}/disable");
            boss.post(&at, json!({})).await.ok();
            app.later(SignedDuration::from_mins(1));
            let closes = json!({"account": id});
            boss.post("/api/closes", closes).await.ok();
        } else {
            who.post("/api/me/close", json!({})).await.ok();
        }
        app.later(SignedDuration::from_mins(5));
        assert_eq!(held(&boss, &id, app.now()).await, NOTHING);
        assert_eq!(held(&boss, &id, before).await, ["chief"]);
    }
}

/// An account is let in again: what is open of who stands in for him says so.
#[tokio::test]
async fn what_is_open_hears_that_an_account_is_let_in_again() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, _) = away(&app).await;
    let (a, cid) = (ann.account().await, app.person("cid").await);
    claim(&app, &cid, NORTH).await;
    let soon = Duration::from_secs(8);
    let mut open = ben.live("/api/claims").await;
    let how_many = |said: Option<Value>| said.map(|it| it["data"].as_array().unwrap().len());
    assert_eq!(how_many(open.next(soon).await), Some(1));
    for (does, sees) in [("disable", 0), ("enable", 1)] {
        let at = format!("/api/accounts/{a}/{does}");
        boss.post(&at, json!({})).await.ok();
        assert_eq!(how_many(open.next(soon).await), Some(sees), "{does}");
    }
}

/// Of a million grants nine tenths are over, and hers and her pauses by the thousand: what asks who holds what reads few of them.
#[tokio::test]
#[ignore = "a measurement, run by hand"]
#[allow(clippy::print_stdout, reason = "a measurement says what it measured")]
async fn how_it_is_looked_up_among_a_million() {
    let app = TestApp::start(app(), &[]).await;
    let (ann, ben, _) = away(&app).await;
    let (a, b) = (ann.account().await, ben.account().await);
    let now = app.now();
    let fill = format!("INSERT INTO roka_accounts.account (id, kind, state, created_at) SELECT gen_random_uuid(), 'person', 'active', now() FROM generate_series(1, 100000);
         INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at, ended_at)
           SELECT gen_random_uuid(), a.id, 'chief', 'place', 'office', gen_random_uuid(), '2027-01-01Z', CASE WHEN n > 8 THEN timestamptz '2027-01-02Z' END FROM roka_accounts.account a, generate_series(1, 10) n;
         INSERT INTO roka_permissions.pause (id, account_id, why, begun_at) SELECT gen_random_uuid(), id, '', '2027-01-01Z' FROM roka_accounts.account WHERE random() < 0.02 AND id NOT IN (SELECT by_id FROM roka_permissions.stand_in UNION SELECT for_id FROM roka_permissions.stand_in);
         INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_at, ended_at) SELECT gen_random_uuid(), '{a}', 'chief', 'place', 'office', gen_random_uuid(), '2027-01-01Z', timestamptz '2027-01-02Z' FROM generate_series(1, 5000);
         INSERT INTO roka_permissions.pause (id, account_id, why, begun_at, ended_at) SELECT gen_random_uuid(), '{a}', '', '2027-01-01Z', '2027-01-02Z' FROM generate_series(1, 5000);
         ANALYZE roka_accounts.account, roka_permissions.grant, roka_permissions.pause, roka_permissions.stand_in;");
    let owner = app.owner_connection().await;
    owner.batch_execute(&fill).await.unwrap();
    let everywhere = "SELECT ARRAY(SELECT a.id FROM roka_accounts.account a WHERE a.state = 'active' AND a.kind = 'person' AND a.id IN (SELECT h.account_id FROM roka_permissions.held($2) h JOIN roka_permissions.role r ON r.name = h.role WHERE h.scope = 'everything' AND (r.everything OR $1 = ANY (r.permissions)) AND r.disabled_at IS NULL) ORDER BY a.id)";
    for plan in ["force_custom_plan", "force_generic_plan"] {
        let asks = format!(
            "SET plan_cache_mode = {plan}; DEALLOCATE ALL; PREPARE held (timestamptz, uuid) AS SELECT * FROM roka_permissions.held($1) WHERE account_id = $2; PREPARE held_then (uuid, timestamptz) AS SELECT * FROM roka_permissions.held_then($1, $2); PREPARE everywhere (text, timestamptz) AS {everywhere}"
        );
        owner.batch_execute(&asks).await.unwrap();
        for (name, sql) in [
            ("her own", format!("held('{now}', '{a}')")),
            ("he for her", format!("held('{now}', '{b}')")),
            ("he then", format!("held_then('{b}', '{now}')")),
            (
                "who over everything",
                format!("everywhere('claims.approve', '{now}')"),
            ),
        ] {
            println!("--- {plan}: {name}");
            let sql = format!("EXPLAIN (ANALYZE, BUFFERS, COSTS OFF) EXECUTE {sql}");
            for row in owner.query(&sql, &[]).await.unwrap() {
                println!("{}", row.get::<_, String>(0));
            }
        }
    }
}

/// Who holds something till a day gets hold of nobody who holds it for longer: he would have it by that account after the day.
#[tokio::test]
async fn who_holds_it_till_a_day_does_not_get_hold_of_who_holds_it_longer() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    role(&boss, "desk", &["accounts.manage", "claims.approve"]).await;
    let given = async |to: &str, role: &str, from: Option<i64>, until: Option<i64>| {
        let begins = from.map(|n| day(&app, n));
        let until = until.map(|n| day(&app, n));
        let it = json!({"account_id": to, "role": role, "scope": "everything", "begins_at": begins, "until": until});
        boss.post("/api/grants", it).await.ok();
    };
    let desk = app.person("desk").await;
    let own = desk.account().await;
    given(&own, "desk", None, Some(5)).await;
    role(&boss, "approver", &["claims.approve"]).await;
    // Another has it for good, and what the desk gets by him it has only as he does.
    let ann = app.person("ann").await;
    given(&ann.account().await, "approver", None, None).await;
    let link = async |whom: &str| {
        let at = format!("/api/accounts/{whom}/link");
        desk.post(&at, json!({"in_hand": true})).await
    };
    for (name, from, until, may) in [
        ("shorter", None, Some(4), true),
        ("as_long", None, Some(5), true),
        ("longer", None, Some(6), false),
        ("for_good", None, None, false),
        ("later", Some(2), Some(6), false),
        ("nothing", None, None, true),
    ] {
        let whom = app.person(name).await.account().await;
        if name != "nothing" {
            given(&whom, "approver", from, until).await;
        }
        let answer = link(&whom).await;
        if may {
            answer.ok();
        } else {
            answer.refused(403, "not_allowed");
            assert_eq!(answer.body["reason"], "longer_than_his", "{name}");
        }
    }
    // Nor of one who has it by standing in for somebody: that ends with the shorter of the two.
    for (name, until, may) in [("stands_in", 4, true), ("stands_in_longer", 6, false)] {
        let by = app.person(name).await;
        let when = json!({"until": day(&app, until)});
        stands_in(&ann, &by, &["approver"], when).await;
        assert_eq!(link(&by.account().await).await.status == 200, may, "{name}");
    }
    // With it for good as well by another role, he may; and his own account is nobody else's.
    given(&own, "approver", None, None).await;
    let whom = app.person("again").await.account().await;
    given(&whom, "approver", None, None).await;
    link(&whom).await.ok();
    given(&own, "chief", Some(3), None).await;
    link(&own).await.ok();
}

/// Who may do something till tomorrow shares the record till then: with himself or another, he makes nothing of it for good.
#[tokio::test]
async fn what_is_his_till_a_day_is_not_shared_beyond_it() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ben, cid, dan) = (
        app.person("ben").await,
        app.person("cid").await,
        app.person("dan").await,
    );
    let (b, d) = (ben.account().await, dan.account().await);
    let may = ["records.share", "claims.look", "claims.approve"];
    role(&boss, "sharer", &may).await;
    let grant = |until: Option<Timestamp>| json!({"account_id": b, "role": "sharer", "scope": "everything", "until": until});
    let give = async |until| boss.post("/api/grants", grant(until)).await.ok();
    give(Some(day(&app, 1))).await;
    let one = claim(&app, &cid, NORTH).await;
    let share = async |by: &Client, to: &str, until: Option<Timestamp>, what: &[&str]| {
        let it = json!({"account_id": to, "kind": "claim", "record_id": one, "permissions": what, "until": until});
        by.post("/api/shares", it).await
    };
    let both = ["claims.look", "claims.approve"];
    for (to, until) in [(&b, None), (&d, None), (&d, Some(day(&app, 2)))] {
        let no = share(&ben, to, until, &both).await;
        no.refused(403, "not_allowed");
        assert_eq!(no.body["reason"], "longer_than_his");
    }
    share(&ben, &d, Some(day(&app, 1)), &both).await.ok();
    // Nor beyond what was shared with him: dan has the right to share for good, and the claim only till tomorrow.
    role(&boss, "hands_on", &["records.share"]).await;
    app.grant(&d, "hands_on", None).await;
    let no = share(&dan, &b, None, &["claims.look"]).await;
    assert_eq!(no.body["reason"], "longer_than_his");
    share(&dan, &b, Some(day(&app, 1)), &["claims.look"])
        .await
        .ok();
    // Whose it is shows it to whom he likes, for as long as he likes.
    share(&cid, &d, None, &["claims.look"]).await.ok();
    // What he has for good he shares for good.
    give(None).await;
    share(&ben, &d, None, &both).await.ok();
    give(Some(day(&app, 1))).await;
    app.later(SignedDuration::from_hours(25));
    let ben = app.anyone().signed_in("ben", PASSWORD).await;
    approves(&ben, &one).await.refused(404, "not_found");
}

/// What somebody holds for longer than he who may give it is not his to have count again: nor all of it, by which another is stood in for.
#[tokio::test]
async fn who_gives_till_a_day_ends_no_pause_of_what_lasts_longer() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let gives = ["permissions.manage_grants", "claims.look", "claims.approve"];
    role(&boss, "giver", &gives).await;
    role(&boss, "approver", &["claims.approve"]).await;
    let given = async |to: &str, role: &str, until: Option<i64>| {
        let until = until.map(|n| day(&app, n));
        let it = json!({"account_id": to, "role": role, "scope": "everything", "until": until});
        boss.post("/api/grants", it).await.ok()["id"].clone()
    };
    let desk = app.person("desk").await;
    given(&desk.account().await, "giver", Some(5)).await;
    for (name, until, may) in [
        ("shorter", Some(4), true),
        ("as_long", Some(5), true),
        ("longer", Some(6), false),
        ("for_good", None, false),
    ] {
        let whom = app.person(name).await.account().await;
        let grant = given(&whom, "approver", until).await;
        for what in [
            json!({"account_id": whom, "grant_id": grant}),
            json!({"account_id": whom}),
        ] {
            let pause = begins(&boss, what).await;
            let ended = desk.delete(&format!("/api/pauses/{pause}")).await;
            if may {
                ended.ok();
            } else {
                ended.refused(403, "not_allowed");
                assert_eq!(ended.body["reason"], "longer_than_his", "{name}");
                boss.delete(&format!("/api/pauses/{pause}")).await.ok();
            }
        }
    }
    // He holds nothing himself, but stands in for the chief, who holds more than the desk.
    let (ann, ben) = (app.person("ann").await, app.person("ben").await);
    app.grant(&ann.account().await, "chief", None).await;
    stands_in(&ann, &ben, &["chief"], json!({"until": day(&app, 1)})).await;
    let pause = begins(&boss, json!({"account_id": ben.account().await})).await;
    let no = desk.delete(&format!("/api/pauses/{pause}")).await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "holds_more");
}

/// Every way on from standing in: for another, for a key, to look, for a link, a hook, a share, a pause.
#[tokio::test]
async fn nothing_goes_on_from_standing_in() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let (ann, ben, cid) = (
        app.person("ann").await,
        app.person("ben").await,
        app.person("cid").await,
    );
    let (a, b, c) = (
        ann.account().await,
        ben.account().await,
        cid.account().await,
    );
    let all = [
        "permissions.manage_roles",
        "permissions.manage_grants",
        "accounts.manage",
        "accounts.look_as",
        "records.share",
        "hooks.manage",
        "claims.look",
        "claims.approve",
        "claims.file",
    ];
    role(&boss, "head", &all).await;
    app.grant(&a, "head", None).await;
    app.grant(&c, "chief", None).await;
    let (program, robot) = app.program("robot").await;
    let robot = robot.to_string();
    app.grant(&robot, "chief", None).await;
    let one = claim(&app, &cid, NORTH).await;
    stands_in(&ann, &ben, &["head"], json!({"until": day(&app, 1)})).await;
    let mut wrong = Vec::new();
    let next = json!(day(&app, 1));
    for (at, body) in [
        (
            "/api/stand-ins".to_owned(),
            json!({"for_id": a, "by_id": c, "roles": ["head"], "until": next}),
        ),
        (
            "/api/stand-ins".to_owned(),
            json!({"for_id": c, "by_id": b, "roles": ["chief"], "until": next}),
        ),
        (
            "/api/stand-ins".to_owned(),
            json!({"by_id": c, "roles": ["head"], "until": next}),
        ),
        (format!("/api/accounts/{a}/link"), json!({"in_hand": true})),
        (format!("/api/accounts/{c}/link"), json!({"in_hand": true})),
        (format!("/api/accounts/{c}/look"), json!({"why": "to see"})),
        (
            format!("/api/accounts/{robot}/keys"),
            json!({"name": "mine", "until": next}),
        ),
        (
            "/api/hooks".to_owned(),
            json!({"url": "https://example.com/x", "kinds": ["claim"], "account_id": c}),
        ),
        (
            "/api/shares".to_owned(),
            json!({"account_id": b, "kind": "claim", "record_id": one, "permissions": ["claims.look", "claims.approve"]}),
        ),
        (
            "/api/grants".to_owned(),
            json!({"account_id": c, "role": "head", "scope": "everything"}),
        ),
        (
            "/api/roles".to_owned(),
            json!({"name": "empty", "title": "Empty", "permissions": []}),
        ),
        ("/api/pauses".to_owned(), json!({"account_id": c})),
    ] {
        let it = ben.post(&at, body).await;
        if it.status < 300 {
            wrong.push(at);
        }
    }
    drop(program);
    assert_eq!(wrong, Vec::<String>::new());
}

/// A role in which there is a permission the program has no more is taken out of use, and in use again; it can be taken out of the role,
/// and is not put into another.
#[tokio::test]
async fn a_role_with_what_is_no_more_comes_back() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    role(&boss, "helper", &["claims.look"]).await;
    let old = "WITH r AS (UPDATE roka_permissions.role SET permissions = permissions || ARRAY['claims.stamp'] WHERE name = 'helper' RETURNING 1) SELECT count(*) FROM r";
    app.sql::<i64>(old, &[]).await;
    let seen = async || {
        let roles = boss.get("/api/roles").await.ok();
        let mut roles = roles.as_array().unwrap().iter();
        roles.find(|r| r["name"] == "helper").unwrap()["permissions"].clone()
    };
    let all = seen().await;
    assert_eq!(all, json!(["claims.look", "claims.stamp"]));
    let said = |what: &Value, disabled: bool| json!({"title": "helper", "permissions": what, "disabled": disabled});
    let put = async |body| boss.put("/api/roles/helper", body).await;
    put(said(&all, true)).await.ok();
    put(said(&all, false)).await.ok();
    assert_eq!(seen().await, all);
    put(said(&json!(["claims.look"]), false)).await.ok();
    assert_eq!(seen().await, json!(["claims.look"]));
    put(said(&all, false))
        .await
        .refused(422, "permission_unknown");
}

/// A link given out by hand while somebody held nothing does not open his account once he holds more than who gave it.
#[tokio::test]
async fn a_link_from_before_is_not_a_way_to_what_came_after() {
    let app = TestApp::start(app(), &[]).await;
    let boss = app.admin().await.copied();
    let desk = app.person("desk").await;
    let own = desk.account().await;
    role(&boss, "front_desk", &["accounts.manage", "claims.approve"]).await;
    role(&boss, "approver", &["claims.approve"]).await;
    let given = async |to: &str, role: &str, until: Option<i64>| {
        let until = until.map(|n| day(&app, n));
        let it = json!({"account_id": to, "role": role, "scope": "everything", "until": until});
        boss.post("/api/grants", it).await.ok();
    };
    given(&own, "front_desk", Some(3)).await;
    let link = async |by: &Client, whom: &str| {
        let at = format!("/api/accounts/{whom}/link");
        let link = by.post(&at, json!({"in_hand": true})).await.ok();
        let link = link["link"].as_str().unwrap().rsplit_once('#').unwrap().1;
        link.to_owned()
    };
    let opens = async |secret: &str| {
        let whose = app
            .anyone()
            .post("/api/auth/link", json!({"secret": secret}))
            .await;
        let body = json!({"secret": secret, "password": "another long password"});
        let set = app.anyone().post("/api/auth/recover/complete", body).await;
        assert_eq!(whose.status < 300, set.status < 300);
        if set.status >= 300 {
            whose.refused(422, "link_outgrown");
            set.refused(422, "link_outgrown");
        }
        set.status < 300
    };
    for (name, role, until, may) in [
        ("less", "approver", Some(3), true),
        ("longer", "approver", Some(4), false),
        ("more", "administrator", None, false),
    ] {
        let whom = app.person(name).await.account().await;
        let secret = link(&desk, &whom).await;
        given(&whom, role, until).await;
        assert_eq!(opens(&secret).await, may, "{name}");
        // Whoever holds as much gives another; and may give him his role after the link, as is usual.
        let anew = link(&boss, &whom).await;
        given(&whom, "administrator", None).await;
        assert!(opens(&anew).await, "{name}");
    }
    // The one who gave it holds less by now, or nothing at all: his account is shut.
    let whom = app.person("ann").await.account().await;
    given(&whom, "approver", Some(1)).await;
    let secret = link(&desk, &whom).await;
    let was = grant_of(&app, &own, "front_desk").await;
    boss.delete(&format!("/api/grants/{was}")).await.ok();
    assert!(!opens(&secret).await);
    given(&own, "front_desk", None).await;
    boss.post(&format!("/api/accounts/{own}/disable"), json!({}))
        .await
        .ok();
    assert!(!opens(&secret).await);
    boss.post(&format!("/api/accounts/{own}/enable"), json!({}))
        .await
        .ok();
    assert!(opens(&secret).await);
}
