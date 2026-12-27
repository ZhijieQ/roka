//! What is done by the clock, for the people who run a system: when each is due and how it last went; to have one wait, have it done
//! now, and pass over a time of it that will never go well.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{Choice, Reader, Record, Refusal, Result, Round, Schema, Tx, When, check};
use roka_web::{Json, Module, Path, get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{MANAGE_TASKS, rounds::Rounds};

pub(crate) fn module() -> Module {
    Module::new("rounds").routes([
        get("/api/rounds", MANAGE_TASKS, all),
        post("/api/rounds/{name}/now", MANAGE_TASKS, now)
            .named("now")
            .refuses(&["round_paused", "round_under_way"]),
        post("/api/rounds/{name}/pause", MANAGE_TASKS, pause).named("pause"),
        post("/api/rounds/{name}/resume", MANAGE_TASKS, resume).named("resume"),
        post("/api/rounds/{name}/skip", MANAGE_TASKS, skip)
            .named("skip")
            .refuses(&["round_not_due", "round_under_way"])
            .confirmed(),
    ])
}

/// How often something is done.
#[derive(Clone, Copy, Debug, Choice)]
pub(crate) enum How {
    Every,
    Daily,
    WorkingDays,
    Weekly,
    Monthly,
}

/// Something done by the clock.
#[derive(Debug, Serialize, Schema)]
#[schema(name = "RoundSeen")]
pub(crate) struct Seen {
    /// `orders.close_old`.
    name: String,
    how: How,
    /// Every so many seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<i64>,
    /// At this time of the day, in the time zone of the deployment: `03:00:00`.
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<String>,
    /// On this day of the week, Monday being 1, or of the month.
    #[serde(skip_serializing_if = "Option::is_none")]
    day: Option<i32>,
    /// Each time that is missed is made up for by itself, in order.
    each_missed: bool,
    /// The first of its times that is not done.
    due: Timestamp,
    /// When it is done next; later than it was due where it went wrong.
    next: Timestamp,
    /// An instance does it now.
    doing: bool,
    /// When it last went well, and how many seconds that took.
    went: Option<Timestamp>,
    took: Option<f64>,
    /// Since when it has not gone well, how often it was tried since then, and what went wrong the last time, in the words of the
    /// program.
    since: Option<Timestamp>,
    tries: i64,
    failed: Option<String>,
    /// The other system that could not be reached or did not answer as it should, by its name, where that was it.
    away: Option<String>,
    /// Since when a person has it wait, who, and why.
    paused_at: Option<Timestamp>,
    paused_by: Option<Uuid>,
    paused_why: Option<String>,
}

/// For the command line.
impl std::fmt::Display for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}  next {}", self.name, self.next)?;
        if self.doing {
            write!(f, ", under way")?;
        }
        if let (Some(went), Some(took)) = (self.went, self.took) {
            write!(f, ", last went well {went}, in {took:.1} s")?;
        }
        if let (Some(at), Some(why)) = (self.paused_at, &self.paused_why) {
            write!(f, "\n  waits since {at}: {why}")?;
        }
        if let (Some(since), Some(failed)) = (self.since, &self.failed) {
            write!(
                f,
                "\n  goes wrong since {since}, tried {} times: {failed}",
                self.tries
            )?;
        }
        Ok(())
    }
}

#[derive(Record)]
struct Row {
    name: String,
    due: Timestamp,
    at: Timestamp,
    doing: bool,
    went: Option<Timestamp>,
    took: Option<f64>,
    since: Option<Timestamp>,
    tries: i64,
    failed: Option<String>,
    away: Option<String>,
    paused_at: Option<Timestamp>,
    paused_by: Option<Uuid>,
    paused_why: Option<String>,
}

fn seen(round: &Round, row: Row) -> Seen {
    let (how, seconds, time, day) = match round.when {
        When::Every(every) => (How::Every, i64::try_from(every.as_secs()).ok(), None, None),
        When::Daily(time) => (How::Daily, None, Some(time), None),
        When::WorkingDays(time) => (How::WorkingDays, None, Some(time), None),
        When::Weekly(day, time) => (
            How::Weekly,
            None,
            Some(time),
            Some(i32::from(day.to_monday_one_offset())),
        ),
        When::Monthly(day, time) => (How::Monthly, None, Some(time), Some(day.into())),
    };
    Seen {
        name: row.name,
        how,
        seconds,
        time: time.map(|time| time.to_string()),
        day,
        each_missed: round.each_missed.is_some(),
        due: row.due,
        next: row.at,
        doing: row.doing,
        went: row.went,
        took: row.took,
        since: row.since,
        tries: row.tries,
        failed: row.failed,
        away: row.away,
        paused_at: row.paused_at,
        paused_by: row.paused_by,
        paused_why: row.paused_why,
    }
}

/// What the people who run the system do with one of them.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Does {
    Now,
    Pause,
    Resume,
    Skip,
}

#[derive(Record)]
struct Stands {
    due: Timestamp,
    doing: bool,
    paused: bool,
}

impl Rounds {
    /// All there are, the next first.
    pub(crate) async fn seen(&self, db: &Reader) -> Result<Vec<Seen>> {
        let names: Vec<&str> = self.all.iter().map(|round| round.name).collect();
        let sql = "SELECT name, due, at, until IS NOT NULL AND until > $2 AS doing, went, took, since, tries, failed, away, paused_at, paused_by, paused_why FROM roka.round WHERE name = ANY ($1) ORDER BY at, name";
        let rows: Vec<Row> = db.all(sql, &[&names, &db.now()]).await?;
        let of = |name: &str| self.all.iter().find(|round| round.name == name);
        let all = rows.into_iter();
        Ok(all
            .filter_map(|row| Some(seen(of(&row.name)?, row)))
            .collect())
    }

    /// Changes one of them, with why, in the audit. It is no more done while it is done already, nor while it waits.
    pub(crate) async fn change(&self, tx: &Tx, name: &str, does: Does, why: &str) -> Result<()> {
        let round = self.all.iter().find(|round| round.name == name);
        let round = round.ok_or_else(Refusal::not_found)?;
        let now = tx.now();
        let sql = "SELECT due, until IS NOT NULL AND until > $2 AS doing, paused_at IS NOT NULL AS paused FROM roka.round WHERE name = $1 FOR UPDATE";
        let stands: Option<Stands> = tx.maybe(sql, &[&name, &now]).await?;
        let Stands { due, doing, paused } = stands.ok_or_else(Refusal::not_found)?;
        tx.note("round", name);
        tx.note("why", why);
        match does {
            Does::Now => {
                check(!doing, "round_under_way")?;
                check(!paused, "round_paused")?;
                let sql = "UPDATE roka.round SET due = least(due, $2), at = $2 WHERE name = $1";
                tx.execute(sql, &[&name, &now]).await?;
                tx.wakes();
            }
            Does::Pause => {
                let sql = "UPDATE roka.round SET paused_at = coalesce(paused_at, $2), paused_by = $3, paused_why = $4 WHERE name = $1";
                let who = tx.caller().account;
                tx.execute(sql, &[&name, &now, &who, &why]).await?;
            }
            Does::Resume => {
                let sql = "UPDATE roka.round SET paused_at = NULL, paused_by = NULL, paused_why = NULL WHERE name = $1";
                tx.execute(sql, &[&name]).await?;
                tx.wakes();
            }
            Does::Skip => {
                check(!doing, "round_under_way")?;
                check(due <= now, "round_not_due")?;
                let from = if round.each_missed.is_some() {
                    due
                } else {
                    now
                };
                let next = round.after(from, &tx.context().zone);
                let sql = "UPDATE roka.round SET due = $2, at = $2, tries = 0, silent = 0, failed = NULL, away = NULL, since = NULL WHERE name = $1";
                tx.execute(sql, &[&name, &next]).await?;
                tx.note("due", due.to_string());
                tx.wakes();
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Schema)]
struct AllThereAre {
    data: Vec<Seen>,
}

async fn all(db: Reader) -> Result<Json<AllThereAre>> {
    db.require_everywhere(MANAGE_TASKS)?;
    let rounds: Arc<Rounds> = db.shared()?;
    let data = rounds.seen(&db).await?;
    Ok(Json(AllThereAre { data }))
}

#[derive(Deserialize, Schema)]
struct Why {
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

async fn change(tx: &Tx, name: &str, does: Does, why: &str) -> Result<()> {
    tx.require_everywhere(MANAGE_TASKS)?;
    let rounds: Arc<Rounds> = tx.shared()?;
    rounds.change(tx, name, does, why).await
}

/// Has it done at once. What is done for each of its times is done for the first that is missed, or for now where none is.
async fn now(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    change(&tx, &name, Does::Now, &input.why).await
}

/// Has it wait until somebody lets it go on. What is under way ends as it would.
async fn pause(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    change(&tx, &name, Does::Pause, &input.why).await
}

/// Lets it go on: what came due meanwhile is made up for as after the system was down.
async fn resume(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    change(&tx, &name, Does::Resume, &input.why).await
}

/// Passes over the time that is due and will not go well, so that those after it are done.
async fn skip(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    change(&tx, &name, Does::Skip, &input.why).await
}
