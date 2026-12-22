//! The routes by which the people who run a system fill in its calendar of working days.

use std::sync::Arc;

use jiff::civil::Date;
use roka_core::{
    Permission, PlaceAt, Reader, Record, Result, Schema, Topic, Tx, WORK_DAYS_CHANGED, WORK_WEEK,
    WeekDay, WorkDays, refuse,
};
use roka_web::{Json, Module, Path, Query, SIGNED_IN, delete, get, put};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// To fill in which days are off and which are worked.
pub const MANAGE_WORK_DAYS: Permission = Permission::new(
    "work_days.manage",
    "Fill in the days off and the days worked",
)
.in_any_place();

/// The longest stretch one asks for at once.
const LONGEST: i32 = 366;

pub(crate) fn module() -> Module {
    Module::new("work_days")
        .permissions(&[MANAGE_WORK_DAYS])
        .setting(&WORK_WEEK)
        .routes([
            get("/api/work-days", SIGNED_IN, filled),
            put("/api/work-days/{day}", MANAGE_WORK_DAYS, fill),
            delete("/api/work-days/{day}", MANAGE_WORK_DAYS, take_back),
        ])
}

#[derive(Deserialize, Schema)]
struct Between {
    /// From this day, and to this one, both in.
    from: Date,
    to: Date,
    /// Of a place, with its kind; of what counts for all where nothing is said.
    place_kind: Option<String>,
    place_id: Option<Uuid>,
}

#[derive(Serialize, Schema)]
struct Day {
    day: Date,
    working: bool,
    /// It was filled in for the very place that was asked for, not for one it is within or for all.
    here: bool,
}

#[derive(Serialize, Schema)]
struct Filled {
    /// The days of the week that are worked there.
    week: Vec<WeekDay>,
    /// The days filled in; every other is as the week has it.
    days: Vec<Day>,
}

#[derive(Record)]
struct Own {
    day: Date,
}

#[derive(Deserialize, Schema)]
struct Where {
    /// Of a place, with its kind; for all where nothing is said.
    place_kind: Option<String>,
    place_id: Option<Uuid>,
}

/// The place that is said, if one is.
fn place(db: &Reader, kind: Option<&str>, id: Option<Uuid>) -> Result<Option<PlaceAt>> {
    match kind.zip(id) {
        Some((kind, id)) => {
            let place = db.context().places.named(kind);
            Ok(Some(place.ok_or_else(|| refuse("place_unknown"))?.at(id)))
        }
        None if kind.is_some() || id.is_some() => Err(refuse("place_missing")),
        None => Ok(None),
    }
}

/// The place that is said, where he may fill in its days.
fn may(tx: &Tx, at: &Where) -> Result<()> {
    match place(tx, at.place_kind.as_deref(), at.place_id)? {
        Some(at) => tx.require(MANAGE_WORK_DAYS, at),
        None => tx.require_everywhere(MANAGE_WORK_DAYS),
    }
}

async fn filled(db: Reader, Query(between): Query<Between>) -> Result<Json<Filled>> {
    let long = between
        .from
        .until(between.to)
        .map_err(|_| refuse("range_invalid"))?;
    if between.to < between.from || long.get_days() > LONGEST {
        return Err(refuse("range_invalid"));
    }
    let at = place(&db, between.place_kind.as_deref(), between.place_id)?;
    let own: Vec<Own> = db
        .all(
            "SELECT day FROM roka.work_day WHERE day BETWEEN $1 AND $2 AND place_kind IS NOT DISTINCT FROM $3 AND place_id IS NOT DISTINCT FROM $4",
            &[&between.from, &between.to, &between.place_kind, &between.place_id],
        )
        .await?;
    let calendar = db.calendar(at).await?;
    let days = calendar.filled.range(between.from..=between.to);
    let days = days.map(|(day, working)| Day {
        day: *day,
        working: *working,
        here: own.iter().any(|one| one.day == *day),
    });
    Ok(Json(Filled {
        days: days.collect(),
        week: calendar.week,
    }))
}

#[derive(Deserialize, Schema)]
struct Fill {
    /// Off on a weekday is false, worked on a weekend true.
    working: bool,
}

/// Counts from the next question on, in every instance.
fn told(tx: &Tx) -> Result<()> {
    let days: Arc<WorkDays> = tx.shared()?;
    tx.after_commit(move || days.changed());
    tx.changed(Topic::new(WORK_DAYS_CHANGED));
    Ok(())
}

async fn fill(
    tx: Tx,
    Path(day): Path<Date>,
    Query(at): Query<Where>,
    Json(input): Json<Fill>,
) -> Result<()> {
    may(&tx, &at)?;
    let before: Option<bool> = tx
        .scalar(
            "SELECT (SELECT working FROM roka.work_day WHERE day = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 FOR UPDATE)",
            &[&day, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka.work_day (day, working, changed_by, changed_at, place_kind, place_id) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (day, place_kind, place_id) DO UPDATE SET working = excluded.working, changed_by = excluded.changed_by, changed_at = excluded.changed_at",
        &[&day, &input.working, &tx.caller().account, &tx.now(), &at.place_kind, &at.place_id],
    )
    .await?;
    tx.note(
        "work_day",
        serde_json::json!({"day": day, "working": [before, input.working], "place_kind": at.place_kind, "place_id": at.place_id}),
    );
    told(&tx)
}

/// What was filled in where nothing is any more.
#[derive(Record)]
struct Taken {
    working: bool,
}

async fn take_back(tx: Tx, Path(day): Path<Date>, Query(at): Query<Where>) -> Result<()> {
    may(&tx, &at)?;
    // `one`: none filled in there is 404.
    let before: Taken = tx
        .one(
            "DELETE FROM roka.work_day WHERE day = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 RETURNING working",
            &[&day, &at.place_kind, &at.place_id],
        )
        .await?;
    tx.note(
        "work_day",
        serde_json::json!({"day": day, "working": [before.working, null], "place_kind": at.place_kind, "place_id": at.place_id}),
    );
    told(&tx)
}
