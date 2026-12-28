use std::{collections::BTreeMap, sync::Arc};

use jiff::{Timestamp, civil::Time};
use roka_core::{Fault, Reader, Record, Refusal, Result, Schema, Tx};
use roka_tasks::{Lane, Queue};
use roka_web::{Json, Path, Route, get, post};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{
    How, Known, MANAGE_MACHINES, Machine, ProgramSeen, ProgramsSeen, Runs, Why, bytes, counted,
    runs, tell,
};

const SHORTEST_IDLE: i64 = 60;
const LONGEST_IDLE: i64 = 24 * 60 * 60;

pub(super) fn routes() -> [Route; 5] {
    let kept = "what the machines do is kept in order";
    [
        get("/api/programs", MANAGE_MACHINES, all),
        post("/api/programs/{name}/how", MANAGE_MACHINES, how)
            .always(kept)
            .named("program_how"),
        post("/api/programs/{name}/on", MANAGE_MACHINES, on)
            .always(kept)
            .named("program_on"),
        post("/api/programs/{name}/off", MANAGE_MACHINES, off)
            .always(kept)
            .named("program_off"),
        post("/api/programs/{name}/auto", MANAGE_MACHINES, auto)
            .always(kept)
            .named("program_auto"),
    ]
}

pub(crate) const ORDERS: &str =
    "SELECT name, how, by_hand, pressed, changed_at, changed_by, why FROM roka.beside";

#[derive(Clone, Record)]
pub(crate) struct Order {
    pub name: String,
    pub how: Option<Value>,
    pub by_hand: Option<bool>,
    pub pressed: i64,
    pub changed_at: Timestamp,
    pub changed_by: Option<Uuid>,
    pub why: String,
}

impl Order {
    pub fn runs(&self, usual: Runs) -> Runs {
        let chosen = self.how.clone();
        let chosen = chosen.and_then(|how| serde_json::from_value(how).ok());
        chosen.unwrap_or(usual)
    }
}

pub(crate) async fn orders_of(db: &Reader) -> Result<BTreeMap<String, Order>> {
    let all: Vec<Order> = db.all(ORDERS, &[]).await?;
    Ok(all.into_iter().map(|one| (one.name.clone(), one)).collect())
}

/// The programs beside: how each is to run, and what waits for it.
async fn all(db: Reader) -> Result<Json<ProgramsSeen>> {
    db.require_everywhere(MANAGE_MACHINES)?;
    let (here, queue) = (db.shared::<Machine>()?, db.shared::<Queue>()?);
    let cx = db.context();
    let zone = cx.zone.iana_name().unwrap_or("UTC").to_owned();
    let mut programs = Vec::new();
    if here.known().is_empty() {
        return Ok(Json(ProgramsSeen {
            data: programs,
            zone,
        }));
    }
    let all = runs(&db).await?;
    let orders = orders_of(&db).await?;
    let now = cx.zone.to_datetime(db.now()).time();
    for known in here.known() {
        let order = orders.get(known.name);
        let runs = order.map_or(known.usual, |order| order.runs(known.usual));
        let by_hand = order.and_then(|order| order.by_hand);
        let load = queue.load(cx, Lane::Own(known.name)).await?;
        let there = all.iter().filter(|one| one.row.here).any(|one| {
            let of = one.report.programs.get(known.name);
            of.is_some_and(|of| of.there() > 0)
        });
        let has_work = load.due > 0 || load.doing > 0 || there;
        let altered = order.filter(|order| order.how.is_some() || order.by_hand.is_some());
        programs.push(ProgramSeen {
            name: known.name.to_owned(),
            how: runs.how,
            idle: runs.idle,
            from: runs.from,
            to: runs.to,
            by_hand,
            on: runs.is_on(by_hand, now, has_work),
            waiting: load.due,
            doing: load.doing,
            memory: bytes(known.memory),
            at_once: counted(known.at_once),
            changed_at: altered.map(|order| order.changed_at),
            changed_by: altered.and_then(|order| order.changed_by),
            why: altered.map(|order| order.why.clone()),
        });
    }
    Ok(Json(ProgramsSeen {
        data: programs,
        zone,
    }))
}

enum Ordered {
    How(Runs),
    ByHand(Option<bool>),
}

async fn order(tx: &Tx, name: &str, why: &str, ordered: Ordered) -> Result<()> {
    tx.require_everywhere(MANAGE_MACHINES)?;
    let here: Arc<Machine> = tx.shared()?;
    let known = here.known().iter().find(|one| one.name == name);
    let known: &Known = known.ok_or_else(Refusal::not_found)?;
    let who = tx.caller().account;
    tx.note("program", name);
    tx.note("why", why);
    match ordered {
        Ordered::How(runs) => {
            let kept = (runs != known.usual)
                .then(|| serde_json::to_value(runs))
                .transpose()?;
            let sql = "INSERT INTO roka.beside AS b (name, how, changed_at, changed_by, why) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (name) DO UPDATE SET how = excluded.how, changed_at = excluded.changed_at, changed_by = excluded.changed_by, why = excluded.why";
            tx.execute(sql, &[&name, &kept, &tx.now(), &who, &why])
                .await?;
            tx.note("became", serde_json::to_value(runs)?);
        }
        Ordered::ByHand(by_hand) => {
            let sql = "INSERT INTO roka.beside AS b (name, by_hand, pressed, changed_at, changed_by, why) VALUES ($1, $2, 1, $3, $4, $5) ON CONFLICT (name) DO UPDATE SET by_hand = excluded.by_hand, pressed = b.pressed + 1, changed_at = excluded.changed_at, changed_by = excluded.changed_by, why = excluded.why";
            tx.execute(sql, &[&name, &by_hand, &tx.now(), &who, &why])
                .await?;
            tx.note("by_hand", by_hand);
        }
    }
    tell(tx);
    Ok(())
}

#[derive(Deserialize, Schema)]
#[schema(name = "ProgramHow")]
struct Chosen {
    how: How,
    /// For `work`: for how many seconds one has nothing to do before it is closed.
    #[check(range = SHORTEST_IDLE..=LONGEST_IDLE)]
    idle: Option<i64>,
    /// For `hours`, in the time zone of the deployment; `to` no later than `from` is the day after.
    from: Option<Time>,
    to: Option<Time>,
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

/// Has a program run otherwise, on all machines: always, when there is work, at some hours, or only where a person has it so.
async fn how(tx: Tx, Path(name): Path<String>, Json(input): Json<Chosen>) -> Result<()> {
    let Chosen {
        how,
        idle,
        from,
        to,
        why,
    } = input;
    let mut faults = Vec::new();
    let mut wants = |field: &str, wanted: bool, given: bool| match (wanted, given) {
        (true, false) => faults.push(Fault::new(field, "required")),
        (false, true) => faults.push(Fault::new(field, "unknown")),
        _ => {}
    };
    wants("idle", how == How::Work, idle.is_some());
    wants("from", how == How::Hours, from.is_some());
    wants("to", how == How::Hours, to.is_some());
    if !faults.is_empty() {
        return Err(Refusal::invalid(faults).into());
    }
    let here: Arc<Machine> = tx.shared()?;
    let known = here.known().iter().find(|one| one.name == name);
    let usual = known.ok_or_else(Refusal::not_found)?.usual;
    let runs = Runs {
        how,
        idle: idle.unwrap_or(usual.idle),
        from,
        to,
    };
    order(&tx, &name, &why, Ordered::How(runs)).await
}

/// Opens a program now and keeps it open, whatever else would have it so.
async fn on(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    order(&tx, &name, &input.why, Ordered::ByHand(Some(true))).await
}

/// Closes a program now and keeps it closed: what it has in hand is finished, the rest waits.
async fn off(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    order(&tx, &name, &input.why, Ordered::ByHand(Some(false))).await
}

/// Has a program run as it is said to run again.
async fn auto(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    order(&tx, &name, &input.why, Ordered::ByHand(None)).await
}
