//! The routes by which the people who run a system fill in its calendar of working days.

use std::sync::Arc;

use jiff::civil::Date;
use roka_core::{
    Permission, Reader, Record, Result, Schema, Stretch, Topic, Tx, WORK_DAYS_CHANGED, WORK_HOURS,
    WORK_WEEK, WeekDay, WorkDays, WorkHours, check, refuse,
};
use roka_web::{Json, Module, Path, Query, SIGNED_IN, delete, get, put};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::at::At;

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
        .setting(&WORK_HOURS)
        .routes([
            get("/api/work-days", SIGNED_IN, filled).refuses(&[
                "place_missing",
                "place_unknown",
                "range_invalid",
            ]),
            put("/api/work-days/{day}", MANAGE_WORK_DAYS, fill).refuses(&[
                "hours_invalid",
                "place_missing",
                "place_unknown",
            ]),
            delete("/api/work-days/{day}", MANAGE_WORK_DAYS, take_back)
                .refuses(&["place_missing", "place_unknown"]),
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
#[schema(name = "WorkDay")]
struct Day {
    day: Date,
    working: bool,
    /// Its own hours, where it has not the usual ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    hours: Option<Vec<Stretch>>,
    /// It was filled in for the very place that was asked for, not for one it is within or for all.
    here: bool,
}

#[derive(Serialize, Schema)]
#[schema(name = "WorkDaysFilled")]
struct Filled {
    /// By which clock the days and hours there go.
    zone: String,
    /// The days of the week that are worked there.
    week: Vec<WeekDay>,
    /// The hours of a day that are worked there.
    hours: Vec<WorkHours>,
    /// The days filled in; every other is as the week has it.
    days: Vec<Day>,
}

#[derive(Record)]
struct Own {
    day: Date,
}

async fn filled(db: Reader, Query(between): Query<Between>) -> Result<Json<Filled>> {
    let long = between
        .from
        .until(between.to)
        .map_err(|_| refuse("range_invalid"))?;
    if between.to < between.from || long.get_days() > LONGEST {
        return Err(refuse("range_invalid"));
    }
    let Between {
        place_kind,
        place_id,
        ..
    } = between;
    let at = At {
        place_kind,
        place_id,
    };
    let own: Vec<Own> = db
        .all(
            "SELECT day FROM roka.work_day WHERE day BETWEEN $1 AND $2 AND place_kind IS NOT DISTINCT FROM $3 AND place_id IS NOT DISTINCT FROM $4",
            &[&between.from, &between.to, &at.place_kind, &at.place_id],
        )
        .await?;
    let calendar = db.calendar(at.place(&db)?).await?;
    let days = calendar.filled.range(between.from..=between.to);
    let days = days.map(|(day, one)| Day {
        day: *day,
        working: one.works,
        hours: one.hours.clone(),
        here: own.iter().any(|one| one.day == *day),
    });
    Ok(Json(Filled {
        days: days.collect(),
        zone: calendar.zone.iana_name().unwrap_or("UTC").to_owned(),
        week: calendar.week,
        hours: calendar.hours,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "FillWorkDays")]
struct Fill {
    /// Off on a weekday is false, worked on a weekend true.
    working: bool,
    /// Its own hours, for a day that is worked and has not the usual ones: half a day.
    hours: Option<Vec<Stretch>>,
}

impl Fill {
    /// The hours of a day off are none, and a stretch that ends where it begins is one only from midnight to midnight.
    fn check(&self) -> Result<()> {
        let long = |one: &Stretch| one.from != one.to || one.from == jiff::civil::Time::midnight();
        let fits =
            |hours: &Vec<Stretch>| self.working && !hours.is_empty() && hours.iter().all(long);
        check(self.hours.as_ref().is_none_or(fits), "hours_invalid")
    }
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
    Query(at): Query<At>,
    Json(input): Json<Fill>,
) -> Result<()> {
    at.require(&tx, MANAGE_WORK_DAYS)?;
    input.check()?;
    let before: Option<Taken> = tx
        .maybe(
            "SELECT working, hours FROM roka.work_day WHERE day = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 FOR UPDATE",
            &[&day, &at.place_kind, &at.place_id],
        )
        .await?;
    let hours = input.hours.map(serde_json::to_value).transpose()?;
    tx.execute(
        "INSERT INTO roka.work_day (day, working, hours, changed_by, changed_at, place_kind, place_id) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (day, place_kind, place_id) DO UPDATE SET working = excluded.working, hours = excluded.hours, changed_by = excluded.changed_by, changed_at = excluded.changed_at",
        &[&day, &input.working, &hours, &tx.caller().account, &tx.now(), &at.place_kind, &at.place_id],
    )
    .await?;
    let now = Taken {
        working: input.working,
        hours,
    };
    note(&tx, day, &at, before, Some(now));
    told(&tx)
}

/// What is filled in for a day.
#[derive(Record)]
struct Taken {
    working: bool,
    hours: Option<serde_json::Value>,
}

/// Into the audit, what it was and what it is.
fn note(tx: &Tx, day: Date, at: &At, before: Option<Taken>, now: Option<Taken>) {
    let working = [&before, &now].map(|one| one.as_ref().map(|one| one.working));
    let hours = [before, now].map(|one| one.and_then(|one| one.hours));
    let mut noted = serde_json::json!({"day": day, "working": working, "place_kind": at.place_kind, "place_id": at.place_id});
    if hours[0] != hours[1] {
        noted["hours"] = serde_json::json!(hours);
    }
    tx.note("work_day", noted);
}

async fn take_back(tx: Tx, Path(day): Path<Date>, Query(at): Query<At>) -> Result<()> {
    at.require(&tx, MANAGE_WORK_DAYS)?;
    // `one`: none filled in there is 404.
    let before: Taken = tx
        .one(
            "DELETE FROM roka.work_day WHERE day = $1 AND place_kind IS NOT DISTINCT FROM $2 AND place_id IS NOT DISTINCT FROM $3 RETURNING working, hours",
            &[&day, &at.place_kind, &at.place_id],
        )
        .await?;
    note(&tx, day, &at, Some(before), None);
    told(&tx)
}
