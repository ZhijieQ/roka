//! Numbers: from a sequence that may skip (`tx.sequence_number`), and without gaps per segment (`tx.gapless_number`); and the
//! parts of a record put anew with it (`tx.replace_parts`), in its audit.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Consignment {
    id: Id<Consignment>,
    name: String,
}

impl Resource for Consignment {
    const NAME: &'static str = "consignment";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Parcel {
    id: Id<Parcel>,
    consignment_id: Id<Consignment>,
    depot_id: Id<Parcel>,
}

impl Part for Parcel {
    const TABLE: &'static str = "through.parcel";
    const OF: &'static str = "consignment_id";
    const ORDER_BY: &'static str = "id";
    type Of = Consignment;
}

/// A record about somebody: its labels speak of him, and their codes are secret.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Owned {
    id: Id<Owned>,
    account_id: Id<Account>,
    number: Option<i64>,
}

impl Resource for Owned {
    const NAME: &'static str = "owned";
    const TABLE: &'static str = "through.owned";
    fn subject() -> Option<OwnerColumn<Self>> {
        Some(Owned::account_id.into())
    }
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Label {
    owned_id: Id<Owned>,
    #[record(personal)]
    text: String,
    #[record(secret)]
    code: String,
    /// Written, never shown as it is: a value told apart only by what is written.
    #[serde(skip)]
    note: String,
}

impl Part for Label {
    const TABLE: &'static str = "through.label";
    const OF: &'static str = "owned_id";
    const ORDER_BY: &'static str = "text";
    type Of = Owned;
}

/// One of his own, with one label.
async fn own(tx: Tx) -> Result<Created<Owned>> {
    let it = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&it).await?;
    let first = Label {
        owned_id: it.id,
        text: "first".to_owned(),
        code: "c1".to_owned(),
        note: String::new(),
    };
    tx.replace_parts(it.id, &[first]).await?;
    Ok(Created(it))
}

/// The same, three at most.
async fn own_few(tx: Tx) -> Result<Created<Owned>> {
    let me = tx.account()?;
    tx.one_at_a_time(&format!("owned of {me}")).await?;
    check(tx.count(Owned::account_id.is(me)).await? < 3, "too_many")?;
    own(tx).await
}

#[derive(Deserialize, Schema)]
struct Texts {
    texts: Vec<String>,
    note: Option<String>,
}

/// Its labels, these now.
async fn relabel(tx: Tx, Path(id): Path<Id<Owned>>, Json(input): Json<Texts>) -> Result<()> {
    let it: Owned = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    let rows: Vec<Label> = input
        .texts
        .iter()
        .cloned()
        .map(|text| Label {
            owned_id: it.id,
            text,
            code: "c2".to_owned(),
            note: input.note.clone().unwrap_or_default(),
        })
        .collect();
    tx.replace_parts(it.id, &rows).await
}

#[derive(Deserialize, Schema)]
struct Other {
    other: Id<Owned>,
}

/// A label that says it belongs to another that is there.
async fn stray(tx: Tx, Path(id): Path<Id<Owned>>, Json(input): Json<Other>) -> Result<()> {
    let it: Owned = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    let row = Label {
        owned_id: input.other,
        text: "stray".to_owned(),
        code: "c3".to_owned(),
        note: String::new(),
    };
    tx.replace_parts(it.id, &[row]).await
}

/// Speaks of somebody, in a part of a record that says of nobody whom it is about: whose it would be cannot be told.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Spoken {
    consignment_id: Id<Consignment>,
    #[record(personal)]
    text: String,
}

impl Part for Spoken {
    const TABLE: &'static str = "through.label";
    const OF: &'static str = "consignment_id";
    const ORDER_BY: &'static str = "text";
    type Of = Consignment;
}

#[tokio::test]
#[should_panic(expected = "through.label has personal fields")]
async fn personal_fields_in_parts_of_a_record_about_nobody_do_not_start() {
    let app = App::new("numbered", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("spoken")
                .resource::<Consignment>()
                .part::<Spoken>(),
        );
    TestApp::start(app, &[]).await;
}

#[derive(Deserialize, Schema)]
struct Fails {
    fails: bool,
}

/// Takes the next number of the sequence; fails after it, when asked to.
async fn number(tx: Tx, Json(input): Json<Fails>) -> Result<Json<i64>> {
    let n = tx.sequence_number("through.parcel_number").await?;
    check(!input.fails, "asked_to_fail")?;
    Ok(Json(n))
}

#[derive(Deserialize, Schema)]
struct Numbered {
    segment: String,
    fails: bool,
}

/// Makes one, numbered without gaps in the segment with the commit; fails after it, when asked to.
async fn numbered(tx: Tx, Json(input): Json<Numbered>) -> Result<Created<Owned>> {
    let it = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&it).await?;
    tx.gapless_number(it.id, Owned::number, "owned.number", input.segment)?;
    check(!input.fails, "asked_to_fail")?;
    Ok(Created(it))
}

/// Numbers one that was there before, and says at once by what; fails after it, or hangs, when asked to.
async fn number_now(
    tx: Tx,
    Path(id): Path<Id<Owned>>,
    Json(input): Json<NumberNow>,
) -> Result<Json<i64>> {
    let mut it: Owned = tx.lock(id, anyone()).await?;
    let n = tx.gapless_number_now("owned.number", input.segment).await?;
    it.number = Some(n);
    tx.save(&mut it).await?;
    if input.then == "hang" {
        std::future::pending::<()>().await;
    }
    check(input.then != "fail", "asked_to_fail")?;
    Ok(Json(n))
}

#[derive(Deserialize, Schema)]
struct NumberNow {
    segment: String,
    then: String,
}

/// Makes one that is numbered with the commit, after one that was numbered at once.
async fn both_ways(tx: Tx, Path(id): Path<Id<Owned>>) -> Result<Json<i64>> {
    let mut it: Owned = tx.lock(id, anyone()).await?;
    let made = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&made).await?;
    tx.gapless_number(made.id, Owned::number, "owned.number", "both")?;
    let n = tx.gapless_number_now("owned.number", "both").await?;
    it.number = Some(n);
    tx.save(&mut it).await?;
    Ok(Json(n))
}

/// The same, of one this transaction did not make.
async fn renumber(tx: Tx, Path(id): Path<Id<Owned>>) -> Result<()> {
    let it: Owned = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    tx.gapless_number(it.id, Owned::number, "owned.number", "")
}

/// Made, numbered, and taken away again in one transaction: no number is used.
async fn made_and_gone(tx: Tx) -> Result<()> {
    let it = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&it).await?;
    tx.gapless_number(it.id, Owned::number, "owned.number", "gone")?;
    tx.delete(&it).await
}

/// Made, numbered, and wiped by a statement of its own behind Roka's back: the commit fails, nothing is kept.
async fn made_and_wiped(tx: Tx) -> Result<()> {
    let it = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&it).await?;
    tx.gapless_number(it.id, Owned::number, "owned.number", "wiped")?;
    tx.unchecked("a test wipes what it made")
        .execute("DELETE FROM through.owned WHERE id = $1", &[&it.id])
        .await?;
    Ok(())
}

/// Numbered twice in one transaction: a mistake of the code.
async fn twice(tx: Tx) -> Result<()> {
    let it = Owned {
        id: tx.new_id(),
        account_id: tx.account()?,
        number: None,
    };
    tx.insert(&it).await?;
    tx.gapless_number(it.id, Owned::number, "owned.number", "twice")?;
    tx.gapless_number(it.id, Owned::number, "owned.number", "twice")
}

#[derive(Deserialize, Schema)]
struct Depots {
    depots: Vec<Id<Parcel>>,
}

/// Puts one parcel in each depot named, in place of those it had.
async fn repack(tx: Tx, Path(id): Path<Id<Consignment>>, Json(input): Json<Depots>) -> Result<()> {
    let it: Consignment = tx.lock(id, anyone()).await?;
    tx.unchanged(&it)?;
    let rows: Vec<Parcel> = input
        .depots
        .into_iter()
        .map(|depot_id| Parcel {
            id: tx.new_id(),
            consignment_id: it.id,
            depot_id,
        })
        .collect();
    tx.replace_parts(it.id, &rows).await
}

/// The same, without locking it first.
async fn repack_unlocked(tx: Tx, Path(id): Path<Id<Consignment>>) -> Result<()> {
    tx.replace_parts::<Parcel>(id, &[]).await
}

#[derive(Deserialize, Schema)]
struct More {
    how: String,
}

/// One label more: with its lock, without it, or past both as rows of any table.
async fn one_more(tx: Tx, Path(id): Path<Id<Owned>>, Json(input): Json<More>) -> Result<()> {
    let row = [Label {
        owned_id: id,
        text: "more".to_owned(),
        code: "c4".to_owned(),
        note: String::new(),
    }];
    match input.how.as_str() {
        "rows" => tx.insert_rows("through.label", &row).await,
        "unlocked" => tx.insert_parts(&row).await,
        _ => {
            tx.unchanged(&tx.lock::<Owned>(id, anyone()).await?)?;
            tx.insert_parts(&row).await
        }
    }
}

fn parcels() -> App {
    App::new("numbered", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("parcels")
                .resource::<Consignment>()
                .part::<Parcel>()
                .resource::<Owned>()
                .part::<Label>()
                .routes([
                    post("/api/owned", SIGNED_IN, own),
                    post("/api/owned/few", SIGNED_IN, own_few).refuses(&["too_many"]),
                    post("/api/owned/numbered", SIGNED_IN, numbered).refuses(&["asked_to_fail"]),
                    post("/api/owned/{id}/renumber", SIGNED_IN, renumber),
                    post("/api/owned/{id}/number-now", SIGNED_IN, number_now)
                        .refuses(&["asked_to_fail"]),
                    post("/api/owned/{id}/both-ways", SIGNED_IN, both_ways),
                    post("/api/owned/made-and-gone", SIGNED_IN, made_and_gone),
                    post("/api/owned/twice", SIGNED_IN, twice),
                    post("/api/owned/made-and-wiped", SIGNED_IN, made_and_wiped),
                    post("/api/owned/{id}/labels", SIGNED_IN, relabel),
                    post("/api/owned/{id}/stray", SIGNED_IN, stray),
                    post("/api/owned/{id}/more", SIGNED_IN, one_more),
                    post("/api/number", SIGNED_IN, number).refuses(&["asked_to_fail"]),
                    post("/api/consignments/{id}/repack", SIGNED_IN, repack),
                    post(
                        "/api/consignments/{id}/repack-unlocked",
                        SIGNED_IN,
                        repack_unlocked,
                    ),
                ]),
        )
}

#[tokio::test]
async fn a_sequence_number_never_waits_and_one_not_kept_is_gone() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    assert_eq!(
        ann.post("/api/number", json!({"fails": false})).await.ok(),
        json!(1)
    );
    ann.post("/api/number", json!({"fails": true}))
        .await
        .refused(422, "asked_to_fail");
    assert_eq!(
        ann.post("/api/number", json!({"fails": false})).await.ok(),
        json!(3)
    );
}

#[tokio::test]
async fn gapless_numbers_run_on_per_segment_and_one_not_kept_comes_again() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let make = |segment: &'static str, fails: bool| {
        let ann = &ann;
        async move {
            ann.post(
                "/api/owned/numbered",
                json!({"segment": segment, "fails": fails}),
            )
            .await
        }
    };
    let numbers = || async {
        app.sql::<i64>(
            "SELECT number FROM through.owned WHERE number IS NOT NULL ORDER BY id",
            &[],
        )
        .await
    };
    make("2026", false).await.ok();
    make("2026", true).await.refused(422, "asked_to_fail");
    let second = make("2026", false).await.ok();
    make("2027", false).await.ok();
    assert_eq!(numbers().await, [1, 2, 1]);
    // made before the commit, the number is not in what was answered
    assert_eq!(second["number"], json!(null));
    // a system that counted it itself goes on after its own last
    app.owner_connection()
        .await
        .batch_execute("SELECT roka.numbering_start('owned.number', '2026', 40)")
        .await
        .unwrap();
    make("2026", false).await.ok();
    assert_eq!(numbers().await, [1, 2, 1, 41]);
    // only of a record this transaction made: else it would change unseen in the audit
    let id = second["id"].as_str().unwrap();
    assert_eq!(
        ann.post(&format!("/api/owned/{id}/renumber"), json!({}))
            .await
            .status,
        500
    );
}

#[tokio::test]
async fn a_gapless_number_of_one_taken_away_is_never_used_and_one_asked_twice_is_a_mistake() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    ann.post("/api/owned/made-and-gone", json!({})).await.ok();
    let used = "SELECT coalesce(max(last), 0) FROM roka.numbering WHERE name = 'owned.number' AND segment = $1";
    assert_eq!(app.sql::<i64>(used, &[&"gone"]).await, [0]);
    assert_eq!(ann.post("/api/owned/twice", json!({})).await.status, 500);
    assert_eq!(app.sql::<i64>(used, &[&"twice"]).await, [0]);
    // a record gone behind Roka's back fails the commit itself: no number is used, nothing is kept
    assert_eq!(
        ann.post("/api/owned/made-and-wiped", json!({}))
            .await
            .status,
        500
    );
    assert_eq!(app.sql::<i64>(used, &[&"wiped"]).await, [0]);
}

#[tokio::test]
async fn gapless_numbers_taken_at_once_are_each_one_and_none_is_skipped() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let ann = ann.clone();
        all.spawn(async move {
            ann.post(
                "/api/owned/numbered",
                json!({"segment": "busy", "fails": false}),
            )
            .await
            .status
        });
    }
    let statuses = all.join_all().await;
    assert!(statuses.iter().all(|s| *s == 201), "{statuses:?}");
    let numbers: Vec<i64> = app
        .sql(
            "SELECT number FROM through.owned WHERE number IS NOT NULL ORDER BY number",
            &[],
        )
        .await;
    assert_eq!(numbers, (1..=20).collect::<Vec<i64>>());
}

#[tokio::test]
async fn what_is_counted_before_one_is_added_holds_when_many_come_at_once() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let ann = ann.clone();
        all.spawn(async move { ann.post("/api/owned/few", json!({})).await.status });
    }
    let mut statuses = all.join_all().await;
    statuses.sort_unstable();
    assert_eq!(statuses[..3], [201; 3]);
    assert_eq!(statuses[3..], [422; 9]);
    let ben = app.person("ben").await;
    ben.post("/api/owned/few", json!({})).await.ok();
}

#[tokio::test]
async fn the_parts_of_a_locked_record_are_put_anew_and_the_audit_says_what_they_were() {
    let app = TestApp::start(parcels(), &[]).await;
    let (c, d1, d2) = (
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
        uuid::Uuid::new_v4(),
    );
    let db = app.owner_connection().await;
    db.execute("INSERT INTO through.consignment VALUES ($1, 'c')", &[&c])
        .await
        .unwrap();
    db.execute(
        "INSERT INTO through.parcel VALUES ($1, $2, $3)",
        &[&uuid::Uuid::new_v4(), &c, &d1],
    )
    .await
    .unwrap();
    let ann = app.person("ann").await;
    ann.post(
        &format!("/api/consignments/{c}/repack"),
        json!({"depots": [d2, d2]}),
    )
    .await
    .ok();
    let depots: Vec<uuid::Uuid> = app
        .sql("SELECT depot_id FROM through.parcel ORDER BY id", &[])
        .await;
    assert_eq!(depots, [d2, d2]);
    let audited: Vec<i64> = app
        .sql(
            "SELECT jsonb_array_length(changes->'parts.through.parcel'->'removed') * 10 + jsonb_array_length(changes->'parts.through.parcel'->'added')::bigint FROM roka.audit WHERE kind = 'consignment' AND op = 'update'",
            &[],
        )
        .await;
    assert_eq!(audited, [12]);
    assert_eq!(
        ann.post(&format!("/api/consignments/{c}/repack-unlocked"), json!({}))
            .await
            .status,
        500
    );
}

#[tokio::test]
async fn only_the_parts_that_differ_are_written_and_audited_with_their_secrets_hidden() {
    let app = TestApp::start(parcels(), &[]).await;
    let bob = app.person("bob").await;
    let id = bob.post("/api/owned", json!({})).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let labels = format!("/api/owned/{id}/labels");
    bob.post(&labels, json!({"texts": ["a", "b"]})).await.ok();
    let where_a = || async {
        app.sql::<String>("SELECT ctid::text FROM through.label WHERE text = 'a'", &[])
            .await
    };
    let a = where_a().await;
    bob.post(&labels, json!({"texts": ["a", "c"]})).await.ok();
    // a stayed where it was: it was never taken away and put back
    assert_eq!(where_a().await, a);
    let audited: Vec<serde_json::Value> = app
        .sql(
            "SELECT changes->'parts.through.label' FROM roka.audit WHERE kind = 'owned' AND op = 'update' ORDER BY at, id",
            &[],
        )
        .await;
    assert_eq!(
        audited.last().unwrap(),
        &json!({
            "removed": [{"owned_id": id, "text": "b", "code": null}],
            "added": [{"owned_id": id, "text": "c", "code": null}],
        })
    );
    // the same again changes nothing, and says nothing
    bob.post(&labels, json!({"texts": ["c", "a"]})).await.ok();
    let again: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka.audit WHERE kind = 'owned' AND op = 'update'",
            &[],
        )
        .await;
    assert_eq!(again, [i64::try_from(audited.len()).unwrap()]);
    // a value that serializes the same and is written another is a change: it is written
    bob.post(&labels, json!({"texts": ["c", "a"], "note": "changed"}))
        .await
        .ok();
    let notes: Vec<String> = app
        .sql("SELECT DISTINCT note FROM through.label", &[])
        .await;
    assert_eq!(notes, ["changed"]);
    // a label that says it belongs to another that is there is a mistake of the code, and the other's labels stay
    let other = bob.post("/api/owned", json!({})).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let others = || async {
        app.sql::<String>(
            "SELECT text FROM through.label WHERE owned_id = $1::text::uuid",
            &[&other],
        )
        .await
    };
    assert_eq!(others().await, ["first"]);
    assert_eq!(
        bob.post(&format!("/api/owned/{id}/stray"), json!({"other": other}))
            .await
            .status,
        500
    );
    assert_eq!(others().await, ["first"]);
}

#[tokio::test]
async fn what_the_parts_say_of_him_goes_with_his_account_from_them_and_from_the_audit() {
    let app = TestApp::start(parcels(), &[]).await;
    let bob = app.person("bob").await;
    let id = bob.post("/api/owned", json!({})).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    bob.post(
        &format!("/api/owned/{id}/labels"),
        json!({"texts": ["his name"]}),
    )
    .await
    .ok();
    // shown before he goes, and given to him when he asks, as the records are
    let preview = bob.get("/api/me/close").await.ok();
    assert_eq!(
        preview["emptied"],
        json!([
            {"kind": "owned", "count": 1, "fields": []},
            {"kind": "through.label", "count": 1, "fields": ["text"]},
        ])
    );
    let known = bob.post("/api/me/known", json!({})).await.ok();
    assert_eq!(
        known["records"]["through.label"],
        json!([{"owned_id": id, "text": "his name"}])
    );
    bob.post("/api/me/close", json!({})).await.ok();
    app.work().await;
    let texts: Vec<String> = app.sql("SELECT text FROM through.label", &[]).await;
    assert_eq!(texts, [""]);
    let kept: Vec<bool> = app
        .sql(
            "SELECT changes ? 'parts.through.label' FROM roka.audit WHERE kind = 'owned' AND op = 'update'",
            &[],
        )
        .await;
    assert_eq!(kept, [false]);
}

/// Nothing is put into a record that somebody else may be changing, and nothing without a trace.
#[tokio::test]
async fn parts_put_in_need_the_lock_and_stand_in_the_audit() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let own = ann.post("/api/owned", json!({})).await.ok();
    let more = format!("/api/owned/{}/more", own["id"].as_str().unwrap());
    for how in ["rows", "unlocked"] {
        assert_eq!(
            ann.post(&more, json!({"how": how})).await.status,
            500,
            "{how}"
        );
    }
    let there = "SELECT count(*) FROM through.label WHERE text = 'more'";
    assert_eq!(app.sql::<i64>(there, &[]).await, [0]);
    ann.post(&more, json!({"how": "locked"})).await.ok();
    assert_eq!(app.sql::<i64>(there, &[]).await, [1]);
    let said: Vec<serde_json::Value> = app
        .sql(
            "SELECT changes->'parts.through.label'->'added'->0->'text' FROM roka.audit WHERE op = 'update' AND kind = 'owned'",
            &[],
        )
        .await;
    assert_eq!(said, [json!("more")]);
}

/// Numbers, at once, one of this somebody.
async fn now(who: &roka_testing::Client, segment: &str, then: &str) -> roka_testing::Answer {
    let it = who.post("/api/owned", json!({})).await.ok();
    let at = format!("/api/owned/{}/number-now", it["id"].as_str().unwrap());
    who.post(&at, json!({"segment": segment, "then": then}))
        .await
}

#[tokio::test]
async fn a_gapless_number_had_at_once_is_the_next_and_one_not_kept_comes_again() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    assert_eq!(now(&ann, "a", "").await.ok(), json!(1));
    now(&ann, "a", "fail").await.refused(422, "asked_to_fail");
    assert_eq!(now(&ann, "a", "").await.ok(), json!(2));
    assert_eq!(now(&ann, "b", "").await.ok(), json!(1));
    // With one that is numbered by the commit: this one is had first, the other goes on after it.
    let it = ann.post("/api/owned", json!({})).await.ok();
    let at = format!("/api/owned/{}/both-ways", it["id"].as_str().unwrap());
    assert_eq!(ann.post(&at, json!({})).await.ok(), json!(1));
    let used = "SELECT last FROM roka.numbering WHERE name = 'owned.number' AND segment = 'both'";
    assert_eq!(app.sql::<i64>(used, &[]).await, [2]);
}

#[tokio::test]
async fn gapless_numbers_had_at_once_by_many_are_each_one_and_none_is_skipped() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let mut all = tokio::task::JoinSet::new();
    for n in 0..30 {
        let ann = ann.clone();
        all.spawn(async move {
            now(&ann, "busy", if n % 3 == 0 { "fail" } else { "" })
                .await
                .body
        });
    }
    let said = all.join_all().await;
    let mut said: Vec<i64> = said.iter().filter_map(serde_json::Value::as_i64).collect();
    said.sort_unstable();
    assert_eq!(said, (1..=20).collect::<Vec<i64>>());
}

#[tokio::test]
async fn a_gapless_number_whose_transaction_is_cut_off_comes_again() {
    let app = TestApp::start(parcels(), &[]).await;
    let ann = app.person("ann").await;
    let hangs = tokio::spawn({
        let ann = ann.clone();
        async move { now(&ann, "cut", "hang").await.status }
    });
    // Whoever numbers in the same segment waits for it, and in another does not.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(now(&ann, "other", "").await.ok(), json!(1));
    let mut waits = tokio::spawn({
        let ann = ann.clone();
        async move { now(&ann, "cut", "").await.ok() }
    });
    let half = std::time::Duration::from_millis(500);
    assert!(tokio::time::timeout(half, &mut waits).await.is_err());
    let cut = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE state = 'idle in transaction' AND datname = current_database() AND pid <> pg_backend_pid()";
    let db = app.context().write.get().await.unwrap();
    db.batch_execute(cut).await.unwrap();
    drop(db);
    assert_eq!(waits.await.unwrap(), json!(1));
    hangs.abort();
}

/// How many are numbered in a second by sixteen at once in one segment: with the commit, and at once.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, run by hand"]
#[allow(clippy::print_stdout, reason = "a measurement says what it measured")]
async fn how_many_are_numbered_in_a_second() {
    let app = TestApp::start(parcels(), &[]).await;
    let who: Id<Account> = app.person("ann").await.account().await.parse().unwrap();
    let (system, by) = (Caller::system("a test"), Action::new("owned.number"));
    for way in ["skips", "with the commit", "at once"] {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut all = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let (cx, system, by) = (app.context().clone(), system.clone(), by.clone());
            all.spawn(async move {
                let mut done = 0_u32;
                while std::time::Instant::now() < until {
                    let one = |tx: Tx| async move {
                        let mut it = Owned {
                            id: tx.new_id(),
                            account_id: who,
                            number: None,
                        };
                        match way {
                            "skips" => {
                                it.number =
                                    Some(tx.sequence_number("through.parcel_number").await?);
                                tx.insert(&it).await
                            }
                            "at once" => {
                                it.number =
                                    Some(tx.gapless_number_now("owned.number", "one").await?);
                                tx.insert(&it).await
                            }
                            _ => {
                                tx.insert(&it).await?;
                                tx.gapless_number(it.id, Owned::number, "owned.number", "two")
                            }
                        }
                    };
                    cx.transaction(&system, &by, one).await.unwrap();
                    done += 1;
                }
                done
            });
        }
        let done: u32 = all.join_all().await.into_iter().sum();
        println!("{way}: {} in a second", done / 5);
    }
}
