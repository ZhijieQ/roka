//! The routes by which the people who run a system change its settings while it runs.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, AnySetting, Fault, Id, Permission, Reader, Record, Refusal, Result, Round,
    SETTINGS_CHANGED, Schema, Topic, Tx, Values,
};
use roka_web::{Json, Module, Path, Query, SIGNED_IN, delete, get, put};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::at::At;

/// To change what the settings are, where it is held.
pub const MANAGE_SETTINGS: Permission =
    Permission::new("settings.manage", "Change the settings").in_any_place();

/// How long the audit is kept, in days; none: for good. Never less than half a year.
pub const AUDIT_KEPT: roka_core::Setting<Option<i64>> =
    roka_core::Setting::new("audit.keep_days", "Days the audit is kept", || None)
        .least(180)
        .most(36_500);

/// All the settings there are, by name.
pub(crate) struct Known(pub Vec<&'static dyn AnySetting>);

pub(crate) fn module() -> Module {
    Module::new("settings")
        .permissions(&[MANAGE_SETTINGS])
        .setting(&AUDIT_KEPT)
        .round(Round::at(
            roka_core::When::Daily(jiff::civil::Time::constant(4, 0, 0, 0)),
            "roka.expire_audit",
            expire_audit,
        ))
        .routes([
            get("/api/settings", SIGNED_IN, settings),
            put("/api/settings/{name}", MANAGE_SETTINGS, change)
                .refuses(&["place_missing", "place_unknown", "setting_does_not_fit"])
                .confirmed(),
            delete("/api/settings/{name}", MANAGE_SETTINGS, take_back)
                .refuses(&["place_missing", "place_unknown"])
                .confirmed(),
        ])
}

#[derive(Serialize, Schema)]
#[schema(name = "SettingSeen")]
struct Seen {
    name: String,
    title: String,
    /// What may be set, as JSON Schema says it.
    schema: Value,
    /// Where nobody has set it.
    usual: Value,
    /// What is set, for everything or for a place, where the caller may change it.
    set: Vec<Set>,
}

#[derive(Serialize, Schema, Record)]
#[schema(name = "SettingSet")]
struct Set {
    name: String,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    value: Value,
    /// Who set it, and when.
    changed_by: Option<Id<Account>>,
    changed_at: Timestamp,
}

async fn settings(db: Reader) -> Result<Json<Vec<Seen>>> {
    db.require_anywhere(MANAGE_SETTINGS)?;
    let known: Arc<Known> = db.shared()?;
    let ours: Arc<roka_core::Usual> = db.shared()?;
    let reach = db.reach(MANAGE_SETTINGS);
    let all: Vec<Set> = db
        .all(
            "SELECT name, place_kind, place_id, value, changed_by, changed_at FROM roka.setting ORDER BY name",
            &[],
        )
        .await?;
    let mine = |set: &Set| match (&set.place_kind, set.place_id) {
        (Some(kind), Some(id)) => {
            reach.everything || reach.places.get(kind).is_some_and(|ids| ids.contains(&id))
        }
        _ => reach.everything,
    };
    let mut all: Vec<Set> = all.into_iter().filter(mine).collect();
    let seen = known.0.iter().map(|s| Seen {
        name: s.name().to_owned(),
        title: s.title().to_owned(),
        schema: s.schema(),
        usual: ours.of(*s),
        set: {
            let (these, rest) = std::mem::take(&mut all)
                .into_iter()
                .partition(|set| set.name == s.name());
            all = rest;
            these
        },
    });
    Ok(Json(seen.collect()))
}

#[derive(Deserialize, Schema)]
#[schema(name = "SettingValue")]
struct Change {
    value: Value,
}

fn known(tx: &Tx, name: &str) -> Result<&'static dyn AnySetting> {
    let known: Arc<Known> = tx.shared()?;
    known
        .0
        .iter()
        .find(|s| s.name() == name)
        .copied()
        .ok_or_else(|| Refusal::not_found().into())
}

/// A field within another; the whole of it where no field is said.
fn within(of: &str, field: &str) -> String {
    if field.is_empty() {
        of.to_owned()
    } else {
        format!("{of}.{field}")
    }
}

/// Counts from the next request on, in every instance.
fn told(tx: &Tx) -> Result<()> {
    let values: Arc<Values> = tx.shared()?;
    tx.after_commit(move || values.changed());
    tx.changed(Topic::new(SETTINGS_CHANGED));
    Ok(())
}

async fn change(
    tx: Tx,
    Path(name): Path<String>,
    Query(at): Query<At>,
    Json(input): Json<Change>,
) -> Result<()> {
    let setting = known(&tx, &name)?;
    at.require(&tx, MANAGE_SETTINGS)?;
    let faults = setting.faults(&input.value);
    if !faults.is_empty() {
        let mut no = Refusal::new(422, "setting_does_not_fit");
        no.faults = faults
            .into_iter()
            .map(|fault| Fault::new(within("value", &fault.field), fault.code))
            .collect();
        return Err(no.into());
    }
    let before: Option<Value> = tx
        .scalar(
            "SELECT (SELECT value FROM roka.setting WHERE name = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 FOR UPDATE)",
            &[&name, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka.setting (name, place_kind, place_id, value, changed_by, changed_at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (name, place_kind, place_id) DO UPDATE SET value = excluded.value, changed_by = excluded.changed_by, changed_at = excluded.changed_at",
        &[&name, &at.place_kind, &at.place_id, &input.value, &tx.caller().account, &tx.now()],
    )
    .await?;
    tx.note("setting", serde_json::json!({"name": name, "place_kind": at.place_kind, "place_id": at.place_id, "value": [before, input.value]}));
    told(&tx)
}

/// What was set where nothing is any more.
#[derive(Record)]
struct Taken {
    value: Value,
}

async fn take_back(tx: Tx, Path(name): Path<String>, Query(at): Query<At>) -> Result<()> {
    known(&tx, &name)?;
    at.require(&tx, MANAGE_SETTINGS)?;
    // `one`: none set there is 404.
    let before: Taken = tx
        .one(
            "DELETE FROM roka.setting WHERE name = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 RETURNING value",
            &[&name, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.note(
        "setting",
        serde_json::json!({"name": name, "place_kind": at.place_kind, "place_id": at.place_id, "value": [before.value, null]}),
    );
    told(&tx)
}

/// What of the audit is older than the setting says goes, a thousand rows at a time, until none is.
async fn expire_audit(due: roka_core::Due) -> Result<()> {
    let days = due.read().await?.setting(&AUDIT_KEPT, None).await?;
    let (Some(days), cx) = (days, due.context()) else {
        return Ok(());
    };
    let before = cx.now() - jiff::SignedDuration::from_hours(days * 24);
    let pool = cx.write.get().await?;
    loop {
        let row = pool
            .query_one("SELECT roka.expire_audit($1, 1000)", &[&before])
            .await?;
        if row.try_get::<_, i64>(0)? == 0 {
            break;
        }
    }
    drop(pool);
    roka_permissions::Permissions::forget_before(cx, before).await
}
