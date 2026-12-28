//! What was deleted: what there is of it, how it is taken back, and how it is cleared.

use roka_core::{Code, Deleted, MANAGE_BIN, PartAsked, Reader, Result, Schema, Tx};
use roka_permissions::Permissions;
use roka_web::{Json, Module, Query, SIGNED_IN, get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) fn module() -> Module {
    Module::new("bin").permissions(&[MANAGE_BIN]).routes([
        get("/api/bin", SIGNED_IN, deleted).live(),
        post("/api/bin/take-back", SIGNED_IN, take_back)
            .named("take_back")
            .refuses(&stands_in_the_way()),
        post("/api/bin/take-back/himself", SIGNED_IN, take_back_himself)
            .named("take_back_himself")
            .refuses(&stands_in_the_way())
            .as_himself(),
        post("/api/bin/clear", MANAGE_BIN, clear)
            .named("clear")
            .confirmed(),
        post("/api/bin/clear-all", MANAGE_BIN, clear_all)
            .named("clear_all")
            .confirmed(),
    ])
}

fn stands_in_the_way() -> [Code; 3] {
    [
        Code::new("bin_taken")
            .tells::<Option<String>>("field")
            .tells::<Option<String>>("value"),
        Code::new("bin_points_to_gone").tells::<Option<String>>("field"),
        Code::new("bin_altered").tells::<Option<String>>("table"),
    ]
}

#[derive(Deserialize, Schema)]
#[schema(name = "DeletedAsked")]
struct Asked {
    /// Of this kind alone: `order`.
    #[check(length = 1..=100)]
    kind: Option<String>,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: a moment.
    around: Option<String>,
}

#[derive(Serialize, Schema)]
#[schema(name = "DeletedRecords")]
struct Told {
    data: Vec<Deleted>,
    /// Asked around a moment: which of these is at it, from 0 on.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prev_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    /// How many there are, for whom may clear them.
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<i64>,
}

#[derive(Deserialize, Schema)]
#[schema(name = "DeletedRecord")]
struct Which {
    #[check(length = 1..=100)]
    kind: String,
    record_id: Uuid,
}

#[derive(Serialize, Schema)]
#[schema(name = "DeletedCleared")]
struct Cleared {
    count: i64,
}

/// What was deleted of what he may take back, and all of it for whoever looks after the bin, the last first.
async fn deleted(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Told>> {
    let known = db.shared::<Permissions>()?;
    let part = PartAsked {
        limit: asked.limit,
        cursor: asked.cursor,
        around: asked.around,
    };
    let find = |name: &str| known.find(name);
    let these = db.deleted(asked.kind.as_deref(), &part, &find).await?;
    let count = match db.reach(MANAGE_BIN).everything {
        true => Some(db.count_deleted().await?),
        false => None,
    };
    Ok(Json(Told {
        data: these.data,
        at: these.at,
        prev_cursor: these.prev_cursor,
        next_cursor: these.next_cursor,
        count,
    }))
}

/// Puts one back as it was, with all that went with it: whoever may delete it.
async fn take_back(tx: Tx, Json(which): Json<Which>) -> Result<()> {
    let known = tx.shared::<Permissions>()?;
    let find = |name: &str| known.find(name);
    tx.take_back(&which.kind, which.record_id, &find).await
}

/// The same by who he is himself, in whichever seat he sits: what was deleted by him so.
async fn take_back_himself(tx: Tx, which: Json<Which>) -> Result<()> {
    take_back(tx, which).await
}

/// Has one go for good.
async fn clear(tx: Tx, Json(which): Json<Which>) -> Result<()> {
    tx.require_everywhere(MANAGE_BIN)?;
    tx.clear_deleted(Some((&which.kind, which.record_id)))
        .await?;
    if let Some(kind) = tx.context().kinds.get(&which.kind) {
        tx.about(kind.name, which.record_id);
    }
    Ok(())
}

/// Has all there are go for good, whether he sees them or not.
async fn clear_all(tx: Tx) -> Result<Json<Cleared>> {
    tx.require_everywhere(MANAGE_BIN)?;
    let count = tx.clear_deleted(None).await?;
    tx.note("cleared", count);
    Ok(Json(Cleared { count }))
}
