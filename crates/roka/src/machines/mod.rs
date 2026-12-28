mod busy;
mod does;
mod here;
mod how;
mod program;
mod with;
mod world;

use std::collections::BTreeMap;

use jiff::Timestamp;
use roka_core::{
    Choice, Code, Fault, Permission, Reader, Refusal, Result, Schema, Topic, Tx, check,
};
use roka_tasks::{Lane, Queue};
use roka_web::{Json, Module, Path, get, post};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(feature = "programs")]
pub(crate) use busy::{pages, stat};
pub(crate) use does::{Does, Orders, Span};
use does::{MOST_OF_ONE, MOST_PLACES};
pub(crate) use here::{ALTERED, Machine, Report, doors, while_it_does};
pub(crate) use how::Known;
pub use how::{How, Runs};
pub(crate) use program::orders_of;
#[cfg(feature = "programs")]
pub(crate) use program::{ORDERS, Order};
pub(crate) use with::{With, with};
#[cfg(feature = "programs")]
pub(crate) use world::{RUNS, Row};
pub(crate) use world::{Run, runs};

pub const MANAGE_MACHINES: Permission = Permission::new(
    "machines.manage",
    "Look after the machines and the programs beside them",
);

pub(crate) fn module() -> Module {
    let last = [Code::new("last_for_requests"), Code::new("last_for_rounds")];
    Module::new("machines")
        .permissions(&[MANAGE_MACHINES])
        .routes([
            get("/api/machines", MANAGE_MACHINES, all),
            post("/api/machines/{name}/does", MANAGE_MACHINES, does)
                .always("what the machines do is kept in order")
                .named("does")
                .refuses(&last),
            post("/api/machines/{name}/usual", MANAGE_MACHINES, usual)
                .always("what the machines do is kept in order")
                .named("usual")
                .refuses(&last),
        ])
        .routes(program::routes())
}

fn tell(tx: &Tx) {
    let cx = tx.context().clone();
    tx.after_commit(move || cx.events.tell([Topic::from(ALTERED)]));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum MachineState {
    Here,
    Stopping,
    Stopped,
    Gone,
}

fn counted(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
fn bytes(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

#[derive(Serialize, Schema)]
#[schema(name = "MachineLane")]
struct LaneSeen {
    name: String,
    /// How many of it at once, and how many are under way.
    places: i64,
    used: i64,
    /// As the machine began.
    usual: i64,
}

#[derive(Serialize, Schema)]
#[schema(name = "MachineKind")]
struct KindSeen {
    name: String,
    lane: String,
    doing: i64,
    /// How many of it at once, where somebody chose that here.
    #[serde(skip_serializing_if = "Option::is_none")]
    at_once: Option<i64>,
}

#[derive(Serialize, Schema)]
#[schema(name = "MachineProgram")]
struct ProgramHere {
    name: String,
    least: i64,
    most: i64,
    usual_least: i64,
    usual_most: i64,
    /// The deployment says where it is on this machine.
    installed: bool,
    ready: i64,
    beginning: i64,
    in_hand: i64,
    /// One more fits in what the programs may hold here.
    fits: bool,
    /// It came to nothing three times on end or more.
    failing: bool,
    /// Why it came to nothing the last time, in the words of the program.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Serialize, Schema)]
struct MachineSeen {
    name: String,
    run: Uuid,
    version: String,
    state: MachineState,
    started_at: Timestamp,
    seen_at: Timestamp,
    requests: bool,
    rounds: bool,
    usual_requests: bool,
    usual_rounds: bool,
    /// Nobody else does it: it cannot be taken from this one.
    last_for_requests: bool,
    last_for_rounds: bool,
    lanes: Vec<LaneSeen>,
    kinds: Vec<KindSeen>,
    programs: Vec<ProgramHere>,
    /// How much the programs beside it may hold in all, in bytes.
    programs_memory: i64,
    usual_programs_memory: i64,
    cores: i64,
    /// So many processors were in use, by it and the programs beside it.
    processors: f64,
    memory: i64,
    memory_of_programs: i64,
    memory_most: i64,
    /// Requests in a minute, and those under way now.
    asked: i64,
    answering: i64,
    /// When something of it was altered last that still is, by whom, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_by: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Serialize, Schema)]
struct ProgramSeen {
    name: String,
    how: How,
    /// For how many seconds one has nothing to do before it is closed.
    idle: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<jiff::civil::Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<jiff::civil::Time>,
    /// A person had it opened, or closed, whatever else would have it so.
    #[serde(skip_serializing_if = "Option::is_none")]
    by_hand: Option<bool>,
    on: bool,
    /// How many tasks for it are due and wait, and how many are under way.
    waiting: i64,
    doing: i64,
    /// What one may hold at the most, in bytes, and how many tasks it does at once.
    memory: i64,
    at_once: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_by: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Serialize, Schema)]
struct NobodyTakes {
    lane: String,
    waiting: i64,
}

#[derive(Serialize, Schema)]
struct MachinesSeen {
    data: Vec<MachineSeen>,
    /// The kinds of work that wait and no machine takes.
    nobody: Vec<NobodyTakes>,
}

#[derive(Serialize, Schema)]
struct ProgramsSeen {
    data: Vec<ProgramSeen>,
    /// The time zone of the deployment, which the hours are in.
    zone: String,
}

fn machine_seen(here: &Machine, queue: &Queue, all: &[Run], one: &Run) -> MachineSeen {
    let (row, report, does) = (&one.row, &one.report, &one.does);
    let begins = &report.begins;
    let places = |of: &Does, name: &str| of.lanes.get(name).copied().unwrap_or_default();
    let lanes = here.lanes().keys().map(|name| LaneSeen {
        name: name.clone(),
        places: counted(places(does, name)),
        used: counted(report.lanes.get(name).copied().unwrap_or_default().used),
        usual: counted(places(begins, name)),
    });
    let kinds = queue.lanes().into_iter().map(|(name, lane)| KindSeen {
        name: name.to_owned(),
        lane: lane.as_str().to_owned(),
        doing: counted(report.doing.get(name).copied().unwrap_or_default()),
        at_once: does.kinds.get(name).copied().map(counted),
    });
    let programs = here.known().iter().map(|known| {
        let span = |of: &Does| of.programs.get(known.name).copied().unwrap_or_default();
        let (now, usual) = (span(does), span(begins));
        let is = report.programs.get(known.name).cloned().unwrap_or_default();
        ProgramHere {
            name: known.name.to_owned(),
            least: counted(now.least),
            most: counted(now.most),
            usual_least: counted(usual.least),
            usual_most: counted(usual.most),
            installed: is.installed,
            ready: counted(is.ready),
            beginning: counted(is.beginning),
            in_hand: counted(is.in_hand),
            fits: is.fits,
            failing: is.failing(),
            why: is.why.filter(|_| is.failed > 0),
        }
    });
    let altered = !one.orders.is_empty();
    MachineSeen {
        name: row.name.clone(),
        run: row.run,
        version: row.version.clone(),
        state: match (row.ended_at, row.here, report.stopping) {
            (Some(_), ..) => MachineState::Stopped,
            (None, false, _) => MachineState::Gone,
            (None, true, true) => MachineState::Stopping,
            (None, true, false) => MachineState::Here,
        },
        started_at: row.started_at,
        seen_at: row.seen_at,
        requests: does.requests,
        rounds: does.rounds,
        usual_requests: begins.requests,
        usual_rounds: begins.rounds,
        last_for_requests: does.requests && world::is_last(all, &row.name, |does| does.requests),
        last_for_rounds: does.rounds && world::is_last(all, &row.name, |does| does.rounds),
        lanes: lanes.collect(),
        kinds: kinds.collect(),
        programs: programs.collect(),
        programs_memory: bytes(does.memory),
        usual_programs_memory: bytes(begins.memory),
        cores: counted(report.busy.cores),
        processors: report.busy.processors,
        memory: bytes(report.busy.memory),
        memory_of_programs: bytes(report.busy.memory_of_programs),
        memory_most: bytes(report.busy.memory_most),
        asked: bytes(report.busy.asked),
        answering: i64::from(report.busy.answering),
        changed_at: row.changed_at.filter(|_| altered),
        changed_by: row.changed_by.filter(|_| altered),
        why: row.why.clone().filter(|_| altered),
    }
}

pub(crate) async fn nobody_takes(
    cx: &roka_core::Context,
    all: &[Run],
) -> Result<Vec<(Lane, roka_tasks::Load)>> {
    let (here, queue) = (cx.shared::<Machine>()?, cx.shared::<Queue>()?);
    let mut nobody = Vec::new();
    for (name, lane) in here.lanes().iter().filter(|(_, lane)| lane.is_own()) {
        let takes = |one: &Run| one.stays() && one.does.lanes.get(name).is_some_and(|n| *n > 0);
        if all.iter().any(takes) {
            continue;
        }
        let load = queue.load(cx, *lane).await?;
        if load.due > 0 {
            nobody.push((*lane, load));
        }
    }
    Ok(nobody)
}

/// What there is of it, how busy each is, and what it is to do.
async fn all(db: Reader) -> Result<Json<MachinesSeen>> {
    db.require_everywhere(MANAGE_MACHINES)?;
    let (here, queue) = (db.shared::<Machine>()?, db.shared::<Queue>()?);
    let all = runs(&db).await?;
    let cx = db.context().clone();
    let nobody = nobody_takes(&cx, &all).await?;
    let nobody = nobody.into_iter().map(|(lane, load)| NobodyTakes {
        lane: lane.as_str().to_owned(),
        waiting: load.due,
    });
    let all = world::told(all);
    let machines = all.iter().map(|one| machine_seen(&here, &queue, &all, one));
    Ok(Json(MachinesSeen {
        data: machines.collect(),
        nobody: nobody.collect(),
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "MachineLaneAltered")]
struct LaneAltered {
    name: String,
    /// None at all: 0.
    #[check(range = 0..=MOST_PLACES)]
    places: i64,
}

#[derive(Deserialize, Schema)]
#[schema(name = "MachineKindAltered")]
struct KindAltered {
    name: String,
    /// So many of it at once; none: as it is of itself.
    #[check(range = 0..=MOST_PLACES)]
    at_once: Option<i64>,
}

#[derive(Deserialize, Schema)]
#[schema(name = "MachineProgramAltered")]
struct ProgramAltered {
    name: String,
    #[check(range = 0..=MOST_OF_ONE)]
    least: i64,
    /// None of it here: 0.
    #[check(range = 0..=MOST_OF_ONE)]
    most: i64,
}

#[derive(Deserialize, Schema)]
#[schema(name = "MachineAltered")]
struct Altered {
    requests: Option<bool>,
    rounds: Option<bool>,
    /// What is not said stays as it is.
    #[serde(default)]
    lanes: Vec<LaneAltered>,
    #[serde(default)]
    kinds: Vec<KindAltered>,
    #[serde(default)]
    programs: Vec<ProgramAltered>,
    /// In bytes.
    #[check(range = 0..=1_i64 << 50)]
    programs_memory: Option<i64>,
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

#[derive(Deserialize, Schema)]
#[schema(name = "MachineWhy")]
pub(crate) struct Why {
    /// For the audit.
    #[check(length = 1..=1000)]
    why: String,
}

fn places(n: i64) -> usize {
    usize::try_from(n).unwrap_or_default()
}

fn ordered(tx: &Tx, mut orders: Orders, input: &Altered) -> Result<Orders> {
    let (here, queue) = (tx.shared::<Machine>()?, tx.shared::<Queue>()?);
    let mut faults = Vec::new();
    orders.requests = input.requests.or(orders.requests);
    orders.rounds = input.rounds.or(orders.rounds);
    for (nth, one) in input.lanes.iter().enumerate() {
        if !here.lanes().contains_key(&one.name) {
            faults.push(Fault::new(format!("lanes.{nth}.name"), "unknown"));
        }
        orders.lanes.insert(one.name.clone(), places(one.places));
    }
    let kinds: BTreeMap<&str, Lane> = queue.lanes().into_iter().collect();
    for (nth, one) in input.kinds.iter().enumerate() {
        if !kinds.contains_key(&*one.name) {
            faults.push(Fault::new(format!("kinds.{nth}.name"), "unknown"));
        }
        match one.at_once {
            Some(n) => orders.kinds.insert(one.name.clone(), places(n)),
            None => orders.kinds.remove(&one.name),
        };
    }
    for (nth, one) in input.programs.iter().enumerate() {
        if !here.known().iter().any(|known| known.name == one.name) {
            faults.push(Fault::new(format!("programs.{nth}.name"), "unknown"));
        }
        if one.least > one.most {
            let fault = Fault::new(format!("programs.{nth}.least"), "too_large");
            faults.push(fault.telling("most", one.most));
        }
        let span = Span {
            least: places(one.least),
            most: places(one.most),
        };
        orders.programs.insert(one.name.clone(), span);
    }
    if let Some(most) = input.programs_memory {
        orders.memory = u64::try_from(most).ok();
    }
    if !faults.is_empty() {
        return Err(Refusal::invalid(faults).into());
    }
    Ok(orders)
}

async fn alter(
    tx: &Tx,
    name: &str,
    why: &str,
    set: impl FnOnce(Orders) -> Result<Orders>,
) -> Result<()> {
    tx.require_everywhere(MANAGE_MACHINES)?;
    tx.one_at_a_time("roka.machines").await?;
    let mut all = runs(tx).await?;
    let of = |one: &&Run| one.row.name == name;
    let last = all
        .iter()
        .filter(of)
        .max_by_key(|one| (one.row.here, one.row.started_at));
    let last = last.ok_or_else(Refusal::not_found)?;
    let (was, begins) = (last.orders.clone(), last.report.begins.clone());
    let orders = set(was.clone())?.beside(&begins);
    let does_it: [(fn(&Does) -> bool, &'static str); 2] = [
        (|does| does.requests, "last_for_requests"),
        (|does| does.rounds, "last_for_rounds"),
    ];
    let were = does_it.map(|(does_it, _)| world::is_last(&all, name, does_it));
    for one in all.iter_mut().filter(|one| one.row.name == name) {
        one.does = orders.over(&one.report.begins);
    }
    for ((does_it, code), was_last) in does_it.into_iter().zip(were) {
        let still = |one: &Run| one.row.name == name && one.stays() && does_it(&one.does);
        check(!was_last || all.iter().any(still), code)?;
    }
    if orders.is_empty() {
        tx.execute("DELETE FROM roka.machine WHERE name = $1", &[&name])
            .await?;
    } else {
        let sql = "INSERT INTO roka.machine (name, does, changed_at, changed_by, why) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (name) DO UPDATE SET does = excluded.does, changed_at = excluded.changed_at, changed_by = excluded.changed_by, why = excluded.why, seen_at = now()";
        let does = serde_json::to_value(&orders)?;
        let who = tx.caller().account;
        tx.execute(sql, &[&name, &does, &tx.now(), &who, &why])
            .await?;
    }
    tx.note("machine", name);
    tx.note("why", why);
    tx.note("was", serde_json::to_value(was.over(&begins))?);
    tx.note("became", serde_json::to_value(orders.over(&begins))?);
    tell(tx);
    Ok(())
}

/// Has a machine do other things from now on: only what is said here is altered.
async fn does(tx: Tx, Path(name): Path<String>, Json(input): Json<Altered>) -> Result<()> {
    let set = |orders| ordered(&tx, orders, &input);
    alter(&tx, &name, &input.why, set).await
}

/// Has a machine do again what it began with.
async fn usual(tx: Tx, Path(name): Path<String>, Json(input): Json<Why>) -> Result<()> {
    alter(&tx, &name, &input.why, |_| Ok(Orders::default())).await
}
