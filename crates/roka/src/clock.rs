//! What is done by the clock, for the people who run a system: when each is due and how it last went; to have one wait, have it done
//! now, at other times than the program has it, and pass over a time of it that will never go well.

use std::{sync::Arc, time::Duration};

use jiff::{
    Timestamp,
    civil::{Time, Weekday},
};
use roka_core::{Choice, Fault, Reader, Record, Refusal, Result, Round, Schema, Tx, When, check};
use roka_web::{Json, Module, Path, get, post};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{MANAGE_TASKS, rounds::Rounds};

pub(crate) fn module() -> Module {
    Module::new("rounds").routes([
        get("/api/rounds", MANAGE_TASKS, all),
        post("/api/rounds/{name}/now", MANAGE_TASKS, now)
            .always("what was begun is brought to its end")
            .named("now")
            .refuses(&["round_paused", "round_rests", "round_under_way"]),
        post("/api/rounds/{name}/pause", MANAGE_TASKS, pause)
            .always("what was begun is brought to its end")
            .named("pause")
            .refuses(&["round_never_waits"]),
        post("/api/rounds/{name}/resume", MANAGE_TASKS, resume)
            .always("what was begun is brought to its end")
            .named("resume"),
        post("/api/rounds/{name}/skip", MANAGE_TASKS, skip)
            .always("what was begun is brought to its end")
            .named("skip")
            .refuses(&["round_not_due", "round_under_way"])
            .confirmed(),
        post("/api/rounds/{name}/set-when", MANAGE_TASKS, set_when)
            .always("what the system does by itself is kept in order")
            .named("set_when")
            .refuses(&["round_never_waits", "round_under_way"]),
        post("/api/rounds/{name}/usual-when", MANAGE_TASKS, usual_when)
            .always("what the system does by itself is kept in order")
            .named("usual_when")
            .refuses(&["round_under_way"]),
    ])
}

/// How often something is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum How {
    Every,
    Daily,
    WorkingDays,
    Weekly,
    Monthly,
}

impl How {
    const BY_THE_CALENDAR: [Self; 4] =
        [Self::Daily, Self::WorkingDays, Self::Weekly, Self::Monthly];

    fn of(when: When) -> Self {
        match when {
            When::Every(_) => Self::Every,
            When::Daily(_) => Self::Daily,
            When::WorkingDays(_) => Self::WorkingDays,
            When::Weekly(..) => Self::Weekly,
            When::Monthly(..) => Self::Monthly,
        }
    }

    /// Those it can be done by instead ([`Round::may_be`]).
    fn all_for(round: &Round) -> Vec<Self> {
        if round.never_waits {
            return Vec::new();
        }
        let usual = Self::of(round.when);
        match (usual, round.each_missed) {
            (Self::Daily | Self::WorkingDays | Self::Weekly | Self::Monthly, None) => {
                Self::BY_THE_CALENDAR.to_vec()
            }
            _ => vec![usual],
        }
    }
}

/// When something is done, as it is told and kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
#[schema(name = "RoundTiming")]
pub(crate) struct Timing {
    how: How,
    /// Every so many seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds: Option<i64>,
    /// At this time of the day, in the time zone of the deployment: `03:00:00`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time: Option<Time>,
    /// On this day of the week, Monday being 1, or of the month; a day that the month does not have is its last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    day: Option<i32>,
}

impl From<When> for Timing {
    fn from(when: When) -> Self {
        let (seconds, time, day) = match when {
            When::Every(every) => (i64::try_from(every.as_secs()).ok(), None, None),
            When::Daily(time) | When::WorkingDays(time) => (None, Some(time), None),
            When::Weekly(day, time) => (
                None,
                Some(time),
                Some(i32::from(day.to_monday_one_offset())),
            ),
            When::Monthly(day, time) => (None, Some(time), Some(i32::from(day))),
        };
        Self {
            how: How::of(when),
            seconds,
            time,
            day,
        }
    }
}

impl Timing {
    /// As it stands in the database; none: what a program of another time wrote there and this one cannot read.
    pub(crate) fn kept(kept: Value) -> Option<When> {
        serde_json::from_value::<Self>(kept).ok()?.when().ok()
    }

    fn when(&self) -> std::result::Result<When, Vec<Fault>> {
        let mut faults = Vec::new();
        let by_seconds = self.how == How::Every;
        let days = match self.how {
            How::Weekly => Some(7),
            How::Monthly => Some(31),
            How::Every | How::Daily | How::WorkingDays => None,
        };
        let mut wants = |field: &str, wanted: bool, given: bool| match (wanted, given) {
            (true, false) => faults.push(Fault::new(field, "required")),
            (false, true) => faults.push(Fault::new(field, "unknown")),
            _ => {}
        };
        wants("seconds", by_seconds, self.seconds.is_some());
        wants("time", !by_seconds, self.time.is_some());
        wants("day", days.is_some(), self.day.is_some());
        if let (Some(most), Some(day)) = (days, self.day) {
            faults.extend(within("day", i64::from(day), 1, most));
        }
        if !faults.is_empty() {
            return Err(faults);
        }
        let invalid = |field: &str| vec![Fault::new(field, "invalid")];
        let time = || self.time.ok_or_else(|| invalid("time"));
        let day = || {
            let day = self.day.and_then(|day| i8::try_from(day).ok());
            day.ok_or_else(|| invalid("day"))
        };
        Ok(match self.how {
            How::Every => {
                let seconds = self.seconds.and_then(|n| u64::try_from(n).ok());
                let seconds = seconds.ok_or_else(|| invalid("seconds"))?;
                When::Every(Duration::from_secs(seconds))
            }
            How::Daily => When::Daily(time()?),
            How::WorkingDays => When::WorkingDays(time()?),
            How::Weekly => {
                let day = Weekday::from_monday_one_offset(day()?).map_err(|_| invalid("day"))?;
                When::Weekly(day, time()?)
            }
            How::Monthly => When::Monthly(day()?, time()?),
        })
    }

    /// The same for this one, with what keeps it from being done so.
    fn when_for(&self, round: &Round) -> Result<When> {
        let mut faults = Vec::new();
        if !How::all_for(round).contains(&self.how) {
            faults.push(Fault::new("how", "invalid"));
        } else if let Some(seconds) = self.seconds.filter(|_| self.how == How::Every) {
            faults.extend(within(
                "seconds",
                seconds,
                in_seconds(round.shortest()),
                in_seconds(round.longest),
            ));
        }
        match self.when() {
            Ok(when) if faults.is_empty() => Ok(when),
            Ok(_) => Err(Refusal::invalid(faults).into()),
            Err(more) => {
                faults.extend(more);
                Err(Refusal::invalid(faults).into())
            }
        }
    }
}

fn in_seconds(long: Duration) -> i64 {
    i64::try_from(long.as_secs()).unwrap_or(i64::MAX)
}

fn within(field: &str, is: i64, least: i64, most: i64) -> Option<Fault> {
    if is < least {
        Some(Fault::new(field, "too_small").telling("least", least))
    } else if is > most {
        Some(Fault::new(field, "too_large").telling("most", most))
    } else {
        None
    }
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
    time: Option<Time>,
    /// On this day of the week, Monday being 1, or of the month.
    #[serde(skip_serializing_if = "Option::is_none")]
    day: Option<i32>,
    /// When the program has it done, where a person chose other times.
    usual: Option<Timing>,
    /// Nobody has it wait, nor done at other times.
    never_waits: bool,
    /// What can be chosen, and for every so long between how many seconds.
    hows: Vec<How>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortest: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    longest: Option<i64>,
    /// Each time that is missed is made up for by itself, in order.
    each_missed: bool,
    /// The first of its times that is not done.
    due: Timestamp,
    /// When it is done next; later than it was due where it went wrong.
    next: Timestamp,
    /// An instance does it now.
    doing: bool,
    /// It is not done now: the system may only be looked at, or its module is closed.
    rests: bool,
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
        if self.usual.is_some() {
            write!(f, ", not at the times the program has it")?;
        }
        if self.doing {
            write!(f, ", under way")?;
        }
        if self.rests {
            write!(
                f,
                ", rests: the system may only be looked at, or its module is closed"
            )?;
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
    chosen: Option<Value>,
}

fn seen(round: &Round, row: Row, rests: bool) -> Seen {
    let now = round.as_chosen(row.chosen.and_then(Timing::kept)).when;
    let every = matches!(round.when, When::Every(_));
    let Timing {
        how,
        seconds,
        time,
        day,
    } = now.into();
    Seen {
        name: row.name,
        how,
        seconds,
        time,
        day,
        usual: (now != round.when).then(|| round.when.into()),
        never_waits: round.never_waits,
        hows: How::all_for(round),
        shortest: every.then(|| in_seconds(round.shortest())),
        longest: every.then(|| in_seconds(round.longest)),
        each_missed: round.each_missed.is_some(),
        due: row.due,
        next: row.at,
        doing: row.doing,
        rests,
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
    /// From now on at these times; none: at those of the program.
    Move(Option<Timing>),
}

#[derive(Record)]
struct Stands {
    due: Timestamp,
    doing: bool,
    paused: bool,
    chosen: Option<Value>,
}

impl Rounds {
    /// All there are, the next first.
    pub(crate) async fn seen(&self, db: &Reader) -> Result<Vec<Seen>> {
        let names: Vec<&str> = self.all.iter().map(|round| round.name).collect();
        let sql = "SELECT name, due, at, until IS NOT NULL AND until > $2 AS doing, went, took, since, tries, failed, away, paused_at, paused_by, paused_why, chosen FROM roka.round WHERE name = ANY ($1) ORDER BY at, name";
        let rows: Vec<Row> = db.all(sql, &[&names, &db.now()]).await?;
        let of = |name: &str| self.all.iter().find(|round| round.name == name);
        let within = db.within().await?;
        let all = rows.into_iter().filter_map(|row| {
            let round = of(&row.name)?;
            Some(seen(round, row, self.rests(round, &within)))
        });
        Ok(all.collect())
    }

    /// Changes one of them, with why, in the audit. It is no more done while it is done already, nor while it waits.
    pub(crate) async fn change(&self, tx: &Tx, name: &str, does: Does, why: &str) -> Result<()> {
        let round = self.all.iter().find(|round| round.name == name);
        let round = round.ok_or_else(Refusal::not_found)?;
        let now = tx.now();
        let sql = "SELECT due, until IS NOT NULL AND until > $2 AS doing, paused_at IS NOT NULL AS paused, chosen FROM roka.round WHERE name = $1 FOR UPDATE";
        let stands: Option<Stands> = tx.maybe(sql, &[&name, &now]).await?;
        let Stands {
            due,
            doing,
            paused,
            chosen,
        } = stands.ok_or_else(Refusal::not_found)?;
        let zone = &tx.context().zone;
        let is = round.as_chosen(chosen.and_then(Timing::kept));
        tx.note("round", name);
        tx.note("why", why);
        match does {
            Does::Now => {
                check(!doing, "round_under_way")?;
                check(!paused, "round_paused")?;
                let within = tx.within().await?;
                check(!self.rests(round, &within), "round_rests")?;
                let sql = "UPDATE roka.round SET due = least(due, $2), at = $2, turn = roka.outside_turn() WHERE name = $1";
                tx.execute(sql, &[&name, &now]).await?;
                tx.wakes();
            }
            Does::Pause => {
                check(!round.never_waits, "round_never_waits")?;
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
                let next = is.after(from, zone);
                let sql = "UPDATE roka.round SET due = $2, at = $2, tries = 0, silent = 0, failed = NULL, away = NULL, since = NULL, turn = NULL WHERE name = $1";
                tx.execute(sql, &[&name, &next]).await?;
                tx.changed(roka_tasks::UNWELL);
                tx.note("due", due.to_string());
                tx.wakes();
            }
            Does::Move(timing) => {
                check(timing.is_none() || !round.never_waits, "round_never_waits")?;
                check(!doing, "round_under_way")?;
                let when = timing.map(|to| to.when_for(round)).transpose()?;
                let kept = when.filter(|when| *when != round.when).map(Timing::from);
                let kept = kept.map(serde_json::to_value).transpose()?;
                let becomes = round.as_chosen(when);
                let next = becomes.moved(due, now, zone);
                // What is due and goes wrong is tried again when it would have been.
                let sql = "UPDATE roka.round SET chosen = $2, due = $3, turn = CASE WHEN $3::timestamptz <= $4 THEN turn END, at = CASE WHEN $3::timestamptz <= $4 AND since IS NOT NULL THEN at ELSE $3 END WHERE name = $1";
                tx.execute(sql, &[&name, &kept, &next, &now]).await?;
                tx.note("was", serde_json::to_value(Timing::from(is.when))?);
                tx.note("became", serde_json::to_value(Timing::from(becomes.when))?);
                tx.wakes();
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Schema)]
struct AllThereAre {
    data: Vec<Seen>,
    /// The time zone of the deployment, which the times of the day are in: `Europe/Berlin`.
    zone: String,
}

async fn all(db: Reader) -> Result<Json<AllThereAre>> {
    db.require_everywhere(MANAGE_TASKS)?;
    let rounds: Arc<Rounds> = db.shared()?;
    let data = rounds.seen(&db).await?;
    let zone = db.context().zone.iana_name().unwrap_or("UTC").to_owned();
    Ok(Json(AllThereAre { data, zone }))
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

#[derive(Deserialize, Schema)]
#[schema(name = "RoundMoved")]
struct Move {
    how: How,
    /// Every so many seconds, for `every`.
    seconds: Option<i64>,
    /// At this time of the day, in the time zone of the deployment, for all the others.
    time: Option<Time>,
    /// On this day of the week, Monday being 1, or of the month: for `weekly` and `monthly`.
    day: Option<i32>,
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

/// Has it done at these times from now on, by all instances, and not at those of the program.
async fn set_when(tx: Tx, Path(name): Path<String>, Json(input): Json<Move>) -> Result<()> {
    let Move {
        how,
        seconds,
        time,
        day,
        why,
    } = input;
    let timing = Timing {
        how,
        seconds,
        time,
        day,
    };
    change(&tx, &name, Does::Move(Some(timing)), &why).await
}

/// Has it done at the times of the program again.
async fn usual_when(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    change(&tx, &name, Does::Move(None), &input.why).await
}
