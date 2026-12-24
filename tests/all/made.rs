//! What a transaction made it may change before it ends, without locking it first: nobody else sees it yet.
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

#[derive(Deserialize, Schema)]
struct Named {
    name: String,
}

/// Made under a first name, then named again in the same transaction.
async fn make(tx: Tx, Json(input): Json<Named>) -> Result<Created<Consignment>> {
    let mut it = Consignment {
        id: tx.new_id(),
        name: "first".to_owned(),
    };
    tx.insert(&it).await?;
    it.name = input.name;
    tx.save(&mut it).await?;
    Ok(Created(it))
}

async fn read(db: Reader, Path(id): Path<Id<Consignment>>) -> Result<Json<Consignment>> {
    Ok(Json(db.find(id).await?))
}

#[tokio::test]
async fn what_a_transaction_made_it_changes_without_a_lock() {
    let app = App::new("made", "0.1.0")
        .migrations(migrations!("through"))
        .module(Module::new("made").resource::<Consignment>().routes([
            post("/api/consignments", SIGNED_IN, make),
            get("/api/consignments/{id}", SIGNED_IN, read),
        ]));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    let made = ann
        .post("/api/consignments", json!({"name": "second"}))
        .await
        .ok();
    let id = made["id"].as_str().unwrap();
    assert_eq!(
        ann.get(&format!("/api/consignments/{id}")).await.ok()["name"],
        "second"
    );
}

#[derive(Deserialize, Schema)]
struct Changed {
    #[serde(default)]
    #[check(length = 1..=10)]
    name: Edit<String>,
}

/// Its name as it is after the change, without a word of it kept.
async fn change(tx: Tx, Json(input): Json<Changed>) -> Result<Json<String>> {
    let _ = tx.account()?;
    let mut name = "as it was".to_owned();
    input.name.onto_text(&mut name);
    Ok(Json(name))
}

/// Left out it stays, null empties it, anything else takes its place; and that is held to its limits.
#[tokio::test]
async fn a_change_tells_what_is_left_out_from_what_is_emptied() {
    let app = App::new("made", "0.1.0").module(Module::new("made").routes([patch(
        "/api/consignments",
        SIGNED_IN,
        change,
    )]));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    for (said, is) in [
        (json!({}), "as it was"),
        (json!({"name": null}), ""),
        (json!({"name": "oak"}), "oak"),
    ] {
        assert_eq!(ann.patch("/api/consignments", said).await.ok(), is);
    }
    let long = json!({"name": "far too long a name"});
    let long = ann.patch("/api/consignments", long).await;
    long.refused(422, "input_invalid");
}

/// A record nobody sees by its rule.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Parcel {
    id: Id<Parcel>,
    consignment_id: Id<Consignment>,
    depot_id: Id<Parcel>,
}

impl Resource for Parcel {
    const NAME: &'static str = "parcel";
    const TABLE: &'static str = "through.parcel";
    fn visible() -> Rule<Self> {
        nobody()
    }
}

/// What follows from something the caller may do moves a record he does not see: locked unchecked, saved, and in the audit.
async fn move_parcel(tx: Tx, Path(id): Path<Id<Parcel>>) -> Result<()> {
    let mut parcel: Parcel = tx
        .unchecked("a parcel moves with its consignment")
        .lock(id)
        .await?;
    parcel.depot_id = id;
    tx.save(&mut parcel).await
}

/// A note under Roka's own names: as if it had been locked unchecked.
async fn claim(tx: Tx) -> Result<()> {
    tx.note("roka.unchecked", "made up");
    Ok(())
}

#[tokio::test]
async fn a_record_the_caller_does_not_see_is_locked_unchecked_and_saved_in_the_audit() {
    let app = App::new("made", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("made")
                .resource::<Consignment>()
                .resource::<Parcel>()
                .routes([
                    post("/api/parcels/{id}/move", SIGNED_IN, move_parcel),
                    post("/api/claim", SIGNED_IN, claim),
                ]),
        );
    let app = TestApp::start(app, &[]).await;
    let (c, p) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let db = app.owner_connection().await;
    db.execute("INSERT INTO through.consignment VALUES ($1, 'c')", &[&c])
        .await
        .unwrap();
    db.execute("INSERT INTO through.parcel VALUES ($1, $2, $2)", &[&p, &c])
        .await
        .unwrap();
    let ann = app.person("ann").await;
    ann.post(&format!("/api/parcels/{p}/move"), json!({}))
        .await
        .ok();
    let moved: Vec<uuid::Uuid> = app.sql("SELECT depot_id FROM through.parcel", &[]).await;
    assert_eq!(moved, [p]);
    let audited: Vec<String> = app
        .sql(
            "SELECT detail->>'roka.unchecked' FROM roka.audit WHERE kind = 'parcel' AND op = 'update'",
            &[],
        )
        .await;
    assert_eq!(audited, ["a parcel moves with its consignment"]);
    // Roka's names in the detail are Roka's: a note of the code cannot say one
    assert_eq!(ann.post("/api/claim", json!({})).await.status, 500);
    let claimed: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka.audit WHERE detail ? 'roka.unchecked' AND kind IS DISTINCT FROM 'parcel'",
            &[],
        )
        .await;
    assert_eq!(claimed, [0]);
}

/// A parcel whose depot nobody sees by the rule of the field.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Covered {
    id: Id<Covered>,
    consignment_id: Id<Consignment>,
    depot_id: Option<Id<Covered>>,
}

impl Resource for Covered {
    const NAME: &'static str = "covered";
    const TABLE: &'static str = "through.parcel";
    fn visible() -> Rule<Self> {
        nobody()
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Covered::depot_id, nobody())]
    }
}

/// Moves it on to the depot it is at, which it has to read whole for that.
async fn move_covered(tx: Tx, Path(id): Path<Id<Covered>>) -> Result<Json<Option<Id<Covered>>>> {
    let mut it: Covered = tx.unchecked("it moves with what he does").lock(id).await?;
    tx.save(&mut it).await?;
    Ok(Json(it.depot_id))
}

#[tokio::test]
async fn what_is_locked_unchecked_is_read_whole() {
    let app = App::new("made", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("made")
                .resource::<Consignment>()
                .resource::<Covered>()
                .routes([post("/api/covered/{id}/move", SIGNED_IN, move_covered)]),
        );
    let app = TestApp::start(app, &[]).await;
    let (c, p, d) = (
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
        &[&p, &c, &d],
    )
    .await
    .unwrap();
    let ann = app.person("ann").await;
    let depot = ann
        .post(&format!("/api/covered/{p}/move"), json!({}))
        .await
        .ok();
    assert_eq!(depot, json!(d));
}

/// A consignment nobody sees by its rule, with its parcels as its parts.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Hidden {
    id: Id<Hidden>,
    name: String,
}

impl Resource for Hidden {
    const NAME: &'static str = "hidden";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        nobody()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Piece {
    id: Id<Piece>,
    consignment_id: Id<Hidden>,
    depot_id: Id<Piece>,
}

impl Part for Piece {
    const TABLE: &'static str = "through.parcel";
    const OF: &'static str = "consignment_id";
    const ORDER_BY: &'static str = "id";
    type Of = Hidden;
}

/// Its parts, as he sees them.
async fn parts(db: Reader, Path(id): Path<Id<Hidden>>) -> Result<Json<usize>> {
    Ok(Json(db.parts_of::<Piece>(id).await?.len()))
}

/// Locked unchecked, its parts are his transaction's to read, through the transaction or the reader it is.
async fn count_parts(tx: Tx, Path(id): Path<Id<Hidden>>) -> Result<Json<Vec<usize>>> {
    let it: Hidden = tx.unchecked("it moves with what he does").lock(id).await?;
    tx.unchanged(&it)?;
    let reader: &Reader = &tx;
    Ok(Json(vec![
        tx.parts_of::<Piece>(id).await?.len(),
        reader.parts_of::<Piece>(id).await?.len(),
    ]))
}

#[tokio::test]
async fn the_parts_of_what_a_transaction_locked_are_its_to_read() {
    let app = App::new("made", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("made")
                .resource::<Hidden>()
                .part::<Piece>()
                .routes([
                    post("/api/hidden/{id}/count", SIGNED_IN, count_parts)
                        .repeatable("it only reads"),
                    get("/api/hidden/{id}/parts", SIGNED_IN, parts),
                ]),
        );
    let app = TestApp::start(app, &[]).await;
    let (c, p) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let db = app.owner_connection().await;
    db.execute("INSERT INTO through.consignment VALUES ($1, 'c')", &[&c])
        .await
        .unwrap();
    db.execute("INSERT INTO through.parcel VALUES ($1, $2, $1)", &[&p, &c])
        .await
        .unwrap();
    let ann = app.person("ann").await;
    // what he does not see has no parts to him: it is not there, rather than empty
    ann.get(&format!("/api/hidden/{c}/parts"))
        .await
        .refused(404, "not_found");
    let counted = ann
        .post(&format!("/api/hidden/{c}/count"), json!({}))
        .await
        .ok();
    assert_eq!(counted, json!([1, 1]));
}

/// Whether anybody is told: not where no broker is set.
async fn telling(tx: Tx) -> Result<Json<bool>> {
    Ok(Json(roka::streams::on(&tx)))
}

#[tokio::test]
async fn a_deployment_without_a_broker_says_it_tells_nobody() {
    let app = App::new("made", "0.1.0").module(
        Module::new("made")
            .routes([post("/api/telling", SIGNED_IN, telling).repeatable("it only reads")]),
    );
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    assert_eq!(ann.post("/api/telling", json!({})).await.ok(), json!(false));
}

/// What is sent with the commit is a statement of one's own like any other.
async fn rename_all(tx: Tx, Json(input): Json<Named>) -> Result<()> {
    tx.with_commit(|last| {
        last.change(
            "names",
            None,
            "UPDATE through.consignment SET name = $1",
            vec![Box::new(input.name)],
        );
    });
    Ok(())
}

async fn rename_all_unchecked(tx: Tx, Json(input): Json<Named>) -> Result<()> {
    tx.unchecked("the name of all of them is another now")
        .with_commit(|last| {
            last.change(
                "names",
                None,
                "UPDATE through.consignment SET name = $1",
                vec![Box::new(input.name)],
            );
        });
    Ok(())
}

#[tokio::test]
async fn a_statement_with_the_commit_goes_past_the_rules_only_with_a_reason() {
    let app = App::new("made", "0.1.0")
        .migrations(migrations!("through"))
        .module(Module::new("made").resource::<Consignment>().routes([
            post("/api/consignments", SIGNED_IN, make),
            post("/api/names", SIGNED_IN, rename_all),
            post("/api/names/unchecked", SIGNED_IN, rename_all_unchecked),
        ]));
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    ann.post("/api/consignments", json!({"name": "one"}))
        .await
        .ok();
    let named = ann.post("/api/names", json!({"name": "two"})).await;
    assert_eq!(named.status, 500);
    let names: Vec<String> = app.sql("SELECT name FROM through.consignment", &[]).await;
    assert_eq!(names, ["one"]);
    ann.post("/api/names/unchecked", json!({"name": "two"}))
        .await
        .ok();
    let names: Vec<String> = app.sql("SELECT name FROM through.consignment", &[]).await;
    assert_eq!(names, ["two"]);
}
