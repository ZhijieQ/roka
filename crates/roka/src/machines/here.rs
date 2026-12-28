use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::ensure;
use roka_core::{Context, Result, Topic};
use roka_database::Batch;
use roka_tasks::{Lane, Places, Queue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, broadcast::error::RecvError, watch};
use uuid::Uuid;

use super::{
    Does, Known, Orders, Span,
    busy::{Busy, Meter, has_memory, own_memory},
};
use crate::settings::Part;

pub(crate) const ALTERED: &str = "roka.machines";
const REPORTED: Duration = Duration::from_secs(10);
const MEASURED: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LaneUsed {
    pub places: usize,
    pub used: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Beside {
    pub installed: bool,
    pub ready: usize,
    pub beginning: usize,
    pub in_hand: usize,
    pub places: usize,
    pub spare: usize,
    pub held: usize,
    pub holds: u64,
    pub waits: bool,
    pub fits: bool,
    pub held_back: bool,
    pub failed: u32,
    pub why: Option<String>,
}

impl Beside {
    pub fn there(&self) -> usize {
        self.ready + self.beginning
    }
    pub fn failing(&self) -> bool {
        self.failed >= 3
    }
    #[cfg(feature = "programs")]
    pub fn able(&self) -> bool {
        self.installed && self.fits && !self.held_back
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Report {
    pub stopping: bool,
    pub begins: Does,
    pub busy: Busy,
    pub lanes: BTreeMap<String, LaneUsed>,
    pub doing: BTreeMap<String, usize>,
    pub programs: BTreeMap<String, Beside>,
}

pub(crate) struct Machine {
    pub name: String,
    pub run: Uuid,
    version: &'static str,
    begins: Does,
    known: Vec<Known>,
    lanes: BTreeMap<String, Lane>,
    queue: Arc<Queue>,
    does: watch::Sender<Does>,
    places: watch::Sender<Places>,
    programs: Mutex<BTreeMap<&'static str, Beside>>,
    pub memory_of_programs: AtomicU64,
    pub ticks_of_programs: AtomicU64,
    measured: Mutex<(Meter, Option<Instant>, Busy)>,
    stopping: AtomicBool,
    altered: Notify,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Machine {
    pub fn new(
        name: String,
        version: &'static str,
        part: &Part,
        known: Vec<Known>,
        queue: Arc<Queue>,
        memory: Option<usize>,
        installed: impl Fn(&str) -> bool,
    ) -> anyhow::Result<Self> {
        let mut lanes: BTreeMap<String, Lane> = Lane::ALL
            .iter()
            .map(|lane| (lane.as_str().to_owned(), *lane))
            .collect();
        for (_, lane) in queue.lanes() {
            lanes.insert(lane.as_str().to_owned(), lane);
        }
        for one in &known {
            lanes.remove(one.name);
        }
        let mut begins = Does {
            requests: part.requests,
            rounds: part.rounds,
            ..Does::default()
        };
        for one in &known {
            let span = Span {
                least: if part.said { 0 } else { one.least },
                most: if part.said { 0 } else { one.most },
            };
            begins.programs.insert(one.name.to_owned(), span);
        }
        for (word, n) in &part.places {
            if let Some(span) = begins.programs.get_mut(word) {
                let least = known.iter().find(|one| one.name == word);
                let least = least.map_or(0, |one| one.least);
                *span = Span {
                    least: least.min(*n),
                    most: *n,
                };
            } else {
                ensure!(
                    lanes.contains_key(word),
                    "APP_DOES says {word}={n}, and no task goes by a kind of work of that name, nor is there such a program beside this one"
                );
                begins.lanes.insert(word.clone(), *n);
            }
        }
        if !known.is_empty() {
            begins.memory = memory.map_or_else(|| has_memory() / 2, |most| most as u64);
        }
        let programs = known.iter().map(|one| {
            let here = Beside {
                installed: installed(one.name),
                fits: one.memory <= begins.memory,
                ..Beside::default()
            };
            (one.name, here)
        });
        let programs = Mutex::new(programs.collect());
        let it = Self {
            name,
            run: Uuid::new_v4(),
            version,
            does: watch::Sender::new(begins.clone()),
            begins,
            programs,
            known,
            lanes,
            queue,
            places: watch::Sender::default(),
            memory_of_programs: AtomicU64::new(0),
            ticks_of_programs: AtomicU64::new(0),
            measured: Mutex::new((Meter::new(), None, Busy::default())),
            stopping: AtomicBool::new(false),
            altered: Notify::new(),
        };
        it.set_places();
        Ok(it)
    }

    pub fn known(&self) -> &[Known] {
        &self.known
    }
    pub fn lanes(&self) -> &BTreeMap<String, Lane> {
        &self.lanes
    }
    pub fn does(&self) -> watch::Receiver<Does> {
        self.does.subscribe()
    }
    pub fn places(&self) -> watch::Receiver<Places> {
        self.places.subscribe()
    }

    pub fn says(&self) {
        self.altered.notify_one();
    }

    #[cfg(feature = "programs")]
    pub fn program(&self, name: &str) -> Beside {
        locked(&self.programs)
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    #[cfg(feature = "programs")]
    pub fn set_program(&self, name: &str, set: impl FnOnce(&mut Beside)) {
        let altered = {
            let mut all = locked(&self.programs);
            let Some(one) = all.get_mut(name) else {
                return;
            };
            let was = one.clone();
            set(one);
            let of = |one: &Beside| {
                let told = (one.places, one.there(), one.held_back, one.failed);
                (told, one.fits, one.in_hand > 0, one.held, one.waits)
            };
            of(one) != of(&was)
        };
        if altered {
            self.set_places();
            self.says();
        }
    }

    fn set_places(&self) {
        let does = self.does.borrow().clone();
        let mut places = Places::default();
        for (name, lane) in &self.lanes {
            let n = does.lanes.get(name).copied().unwrap_or_default();
            places.lanes.insert(*lane, n);
        }
        for (name, one) in &*locked(&self.programs) {
            places.lanes.insert(Lane::Own(name), one.places);
        }
        places.kinds = does.kinds;
        self.places.send_if_modified(|was| {
            let altered = *was != places;
            *was = places;
            altered
        });
    }

    fn follow(&self, orders: &Orders) {
        let does = orders.over(&self.begins);
        let altered = self.does.send_if_modified(|was| {
            let altered = *was != does;
            *was = does;
            altered
        });
        if altered {
            tracing::info!(does = ?*self.does.borrow(), "this machine does");
            self.set_places();
        }
    }

    fn busy(&self, cx: &Context) -> Busy {
        let mut measured = locked(&self.measured);
        let (meter, last, busy) = &mut *measured;
        let answered = cx.shared::<roka_web::Answered>().ok();
        if last.is_none_or(|at| at.elapsed() >= MEASURED) {
            let ticks = self.ticks_of_programs.load(Ordering::Relaxed);
            let ever = answered.as_ref().map_or(0, |all| all.ever());
            let (processors, asked) = meter.since(ticks, ever);
            *last = Some(Instant::now());
            *busy = Busy {
                cores: std::thread::available_parallelism().map_or(1, usize::from),
                processors,
                asked,
                memory_most: has_memory(),
                ..Busy::default()
            };
        }
        Busy {
            memory: own_memory(),
            memory_of_programs: self.memory_of_programs.load(Ordering::Relaxed),
            answering: answered.map_or(0, |all| all.under_way()),
            ..*busy
        }
    }

    fn report(&self, cx: &Context) -> Report {
        let lane_of: BTreeMap<&str, Lane> = self.queue.lanes().into_iter().collect();
        let doing = self.queue.doing_here();
        let mut lanes = BTreeMap::<String, LaneUsed>::new();
        for (lane, places) in &self.places.borrow().lanes {
            let used = LaneUsed {
                places: *places,
                used: 0,
            };
            lanes.insert(lane.as_str().to_owned(), used);
        }
        for (name, n) in &doing {
            if let Some(lane) = lane_of.get(name) {
                lanes.entry(lane.as_str().to_owned()).or_default().used += n;
            }
        }
        let doing = doing.into_iter().map(|(name, n)| (name.to_owned(), n));
        let programs = locked(&self.programs).clone().into_iter();
        Report {
            stopping: self.stopping.load(Ordering::Relaxed),
            begins: self.begins.clone(),
            busy: self.busy(cx),
            lanes,
            doing: doing.collect(),
            programs: programs.map(|(name, one)| (name.to_owned(), one)).collect(),
        }
    }

    pub fn say_in(&self, cx: &Context, batch: &mut Batch) -> Result<()> {
        let sql = "INSERT INTO roka.machine_run (run, name, version, report) VALUES ($1, $2, $3, $4) ON CONFLICT (run) DO UPDATE SET seen_at = now(), report = excluded.report";
        let report = serde_json::to_value(self.report(cx))?;
        batch.change(
            "machines",
            Some(1),
            sql,
            vec![
                Box::new(self.run),
                Box::new(self.name.clone()),
                Box::new(self.version),
                Box::new(report),
            ],
        );
        Ok(())
    }

    async fn say(&self, cx: &Context) -> Result<()> {
        let mut batch = Batch::default();
        self.say_in(cx, &mut batch)?;
        let orders = "SELECT does FROM roka.machine WHERE name = $1";
        batch.read("machines", orders, vec![Box::new(self.name.clone())]);
        let db = cx.write.get().await?;
        let mut got = batch.alone(&db).await?;
        let rows = got.pop().map(roka_database::Got::rows).unwrap_or_default();
        let orders: Option<Value> = rows.first().map(|row| row.try_get(0)).transpose()?;
        let orders = orders.map(serde_json::from_value).transpose()?;
        self.follow(&orders.unwrap_or_default());
        Ok(())
    }

    #[cfg(feature = "programs")]
    pub async fn tells(&self, cx: &Context) -> Result<()> {
        self.say(cx).await?;
        cx.events.tell([Topic::from(ALTERED)]);
        Ok(())
    }

    pub async fn begin(&self, cx: &Context) -> Result<()> {
        self.tidy(cx).await?;
        self.say(cx).await
    }

    async fn tidy(&self, cx: &Context) -> Result<()> {
        let db = cx.write.get().await?;
        let gone = "DELETE FROM roka.machine_run WHERE seen_at < now() - interval '1 day' OR (name = $1 AND run <> $2 AND (ended_at IS NOT NULL OR seen_at < now() - interval '30 seconds'))";
        db.execute(gone, &[&self.name, &self.run]).await?;
        let seen = "UPDATE roka.machine SET seen_at = now() WHERE name = $1";
        db.execute(seen, &[&self.name]).await?;
        let forgotten = "DELETE FROM roka.machine WHERE seen_at < now() - interval '30 days'";
        db.execute(forgotten, &[]).await?;
        Ok(())
    }

    pub async fn keep(self: Arc<Self>, cx: Context) {
        let mut heard = cx.events.listen();
        let about = std::collections::BTreeSet::from([Topic::from(ALTERED)]);
        let mut tidied = Instant::now();
        loop {
            let wait = match self.say(&cx).await {
                Ok(()) => REPORTED,
                Err(error) => {
                    tracing::warn!(%error, "this machine cannot say how it stands");
                    AGAIN
                }
            };
            if tidied.elapsed() > Duration::from_hours(1) {
                tidied = Instant::now();
                if let Err(error) = self.tidy(&cx).await {
                    tracing::warn!(%error, "machines");
                }
            }
            let told = async {
                loop {
                    match heard.recv().await {
                        Ok(said) if !said.is_about(&about) => {}
                        Ok(_) | Err(RecvError::Lagged(_)) => return,
                        Err(RecvError::Closed) => std::future::pending().await,
                    }
                }
            };
            tokio::select! {
                () = told => {}
                () = self.altered.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    pub fn stops(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        self.says();
    }

    pub async fn ended(&self, cx: &Context) -> Result<()> {
        let db = cx.write.get().await?;
        let sql = "UPDATE roka.machine_run SET ended_at = now(), seen_at = now() WHERE run = $1";
        db.execute(sql, &[&self.run]).await?;
        cx.events.tell([Topic::from(ALTERED)]);
        Ok(())
    }
}

pub(crate) async fn while_it_does<F, Fut>(
    mut does: watch::Receiver<Does>,
    does_it: impl Fn(&Does) -> bool,
    mut stop: watch::Receiver<bool>,
    run: F,
) where
    F: Fn(watch::Receiver<bool>) -> Fut,
    Fut: Future<Output = ()>,
{
    loop {
        tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return,
            begun = does.wait_for(&does_it) => if begun.is_err() { return },
        }
        let (end, ends) = watch::channel(false);
        let going = run(ends);
        tokio::pin!(going);
        tokio::select! {
            () = &mut going => return,
            _ = stop.wait_for(|stop| *stop) => {}
            _ = does.wait_for(|does| !does_it(does)) => {}
        }
        end.send_replace(true);
        going.await;
    }
}

pub(crate) async fn doors(
    server: Arc<roka_web::Server>,
    mut does: watch::Receiver<Does>,
    drain: Duration,
) {
    let mut took = does.borrow_and_update().requests;
    loop {
        if does.wait_for(|does| does.requests != took).await.is_err() {
            return std::future::pending().await;
        }
        took = !took;
        if took {
            server.takes(roka_web::Takes::All);
            continue;
        }
        server.takes(roka_web::Takes::Last);
        let back = tokio::time::timeout(drain, does.wait_for(|does| does.requests)).await;
        if back.is_err() {
            server.turn_away();
        }
    }
}
