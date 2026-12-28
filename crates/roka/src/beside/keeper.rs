use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use roka_core::{Context, Record as _, Result, Topic};
use roka_database::{Ask, Batch, Got, Mode};
use roka_tasks::{Load, Queue};
use tokio::{
    sync::{Notify, broadcast::error::RecvError, watch},
    task::JoinSet,
};
use uuid::Uuid;

use super::{
    Beside, There,
    child::{BEGUN_BY, Ended, One, State, begin},
    decide::{Asked, Seen, Step, step},
};
use crate::{
    Settings,
    groups::used,
    machines::{ALTERED, Does, Machine, ORDERS, Order, RUNS, Row, Run, Span},
};

const LOOKED: Duration = Duration::from_secs(5);
const REST: Duration = Duration::from_millis(200);
const MEASURED: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_mins(5);
const WELL: Duration = Duration::from_mins(1);
const ALIVE: &str = "roka.beside";

#[derive(Clone, Copy)]
struct Waits {
    until: Instant,
    places: usize,
}

#[derive(Default)]
struct Went {
    failed: u32,
    why: Option<String>,
    again: Option<Instant>,
    pressed: Option<i64>,
    waits: Option<Waits>,
}

impl Went {
    fn held_back(&self) -> bool {
        self.again.is_some_and(|again| again > Instant::now())
    }

    fn piled(&mut self, load: Load, places: usize, within: Duration) -> bool {
        let now = Instant::now();
        let from_now = Waits {
            until: now + within,
            places,
        };
        if load.due == 0 || places == 0 {
            self.waits = None;
            return false;
        }
        let waits = self.waits.filter(|waits| waits.places == places);
        let waits = *self.waits.insert(waits.unwrap_or(from_now));
        if waits.until > now {
            return false;
        }
        let full = load.doing >= i64::try_from(places).unwrap_or(i64::MAX);
        if !full {
            self.waits = Some(from_now);
        }
        full
    }

    fn came_to_nothing(&mut self, why: String, was_well: Duration) {
        if was_well >= WELL {
            self.failed = 0;
        }
        let wait = Duration::from_secs(1 << self.failed.min(9)).min(LONGEST);
        self.failed += 1;
        self.why = Some(why);
        self.again = Some(Instant::now() + wait);
    }
}

pub(crate) struct Keeper {
    pub cx: Context,
    pub machine: Arc<Machine>,
    pub queue: Arc<Queue>,
    pub there: Arc<There>,
    pub settings: Arc<Settings>,
    pub all: Arc<Vec<Beside>>,
}

struct World {
    runs: Vec<Run>,
    orders: BTreeMap<String, Order>,
}

struct Gone {
    program: &'static str,
    one: Arc<One>,
    ended: Ended,
}

impl Keeper {
    pub async fn keep(self, mut stop: watch::Receiver<bool>, over: watch::Receiver<bool>) {
        let begun_by = me();
        clear_left(&begun_by);
        let mut went: BTreeMap<&'static str, Went> = BTreeMap::new();
        let mut living: JoinSet<Gone> = JoinSet::new();
        let altered = Arc::new(Notify::new());
        let (due, mut heard) = (self.cx.due.listen(), self.cx.events.listen());
        let mut does = self.machine.does();
        let about = BTreeSet::from([Topic::from(ALTERED)]);
        let mut measured = tokio::time::interval(MEASURED);
        measured.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ticks = BTreeMap::new();
        let mut looks = Instant::now();
        while !*stop.borrow_and_update() {
            if looks <= Instant::now() {
                due.told();
                does.borrow_and_update();
                looks = Instant::now() + LOOKED;
                match self.look(&mut went, &mut living, &begun_by, &altered).await {
                    Ok(true) => looks = Instant::now() + REST,
                    Ok(false) => {
                        let next = went
                            .values()
                            .flat_map(|went| [went.again, went.waits.map(|waits| waits.until)]);
                        let next = next.flatten().filter(|at| *at > Instant::now()).min();
                        looks = next.map_or(looks, |at| looks.min(at));
                    }
                    Err(error) => tracing::warn!(%error, "programs beside this one"),
                }
            }
            let sooner = Instant::now() + REST;
            tokio::select! {
                _ = stop.changed() => {}
                () = tokio::time::sleep_until(looks.into()) => {}
                _ = due.next() => looks = looks.min(sooner),
                _ = does.changed() => looks = Instant::now(),
                () = altered.notified() => looks = Instant::now(),
                said = heard.recv() => match said {
                    Ok(said) if !said.is_about(&about) => {}
                    Ok(_) | Err(RecvError::Lagged(_)) => looks = Instant::now(),
                    Err(RecvError::Closed) => {}
                },
                Some(gone) = living.join_next() => {
                    self.gone(gone, &mut went);
                    looks = looks.min(sooner);
                }
                _ = measured.tick(), if !living.is_empty() => self.measure(&mut ticks),
            }
        }
        self.ends(&mut went, &mut living, &mut ticks, over).await;
    }

    async fn ends(
        &self,
        went: &mut BTreeMap<&'static str, Went>,
        living: &mut JoinSet<Gone>,
        ticks: &mut BTreeMap<i32, u64>,
        mut over: watch::Receiver<bool>,
    ) {
        let (lanes, mut doing) = (self.queue.lanes(), self.queue.doing());
        let mut measured = tokio::time::interval(MEASURED);
        let mut is_over = false;
        loop {
            let under_way = doing.borrow_and_update().clone();
            let at_it = |of: &Beside| {
                let mut its = lanes.iter().filter(|(_, lane)| *lane == of.lane());
                its.any(|(name, _)| under_way.contains_key(name))
            };
            if living.is_empty() && !self.all.iter().any(at_it) {
                return;
            }
            for beside in self.all.iter().filter(|one| is_over || !at_it(one)) {
                for one in self.there.all().get(beside.name).into_iter().flatten() {
                    if is_over {
                        one.hand_back();
                    } else if one.state() != State::Closing {
                        one.close();
                    }
                }
            }
            let gone = tokio::select! {
                Some(gone) = living.join_next() => Some(gone),
                Ok(()) = doing.changed() => None,
                Ok(()) = over.changed(), if !is_over => {
                    is_over = *over.borrow_and_update();
                    None
                }
                _ = measured.tick(), if !living.is_empty() => {
                    self.measure(ticks);
                    None
                }
            };
            if let Some(gone) = gone {
                self.gone(gone, went);
                if let Err(error) = self.machine.tells(&self.cx).await {
                    tracing::warn!(%error, "it is not told that a program beside this one is closed");
                }
            }
        }
    }

    fn gone(
        &self,
        gone: std::result::Result<Gone, tokio::task::JoinError>,
        went: &mut BTreeMap<&'static str, Went>,
    ) {
        let Gone {
            program,
            one,
            ended,
        } = match gone {
            Ok(gone) => gone,
            Err(error) => {
                tracing::error!(%error, "what kept a program beside this one");
                return;
            }
        };
        if let Some(all) = self.there.all().get_mut(program) {
            all.retain(|other| !Arc::ptr_eq(other, &one));
        }
        if let Ended::Failed(why, was_well) = ended {
            let went = went.entry(program).or_default();
            went.came_to_nothing(why, was_well);
            tracing::error!(
                program,
                failed = went.failed,
                why = went.why,
                "a program beside this one came to nothing"
            );
        } else {
            tracing::info!(program, "a program beside this one is closed");
        }
        self.tell(went);
    }

    fn tell(&self, went: &BTreeMap<&'static str, Went>) {
        for beside in self.all.iter() {
            let ones = self
                .there
                .all()
                .get(beside.name)
                .cloned()
                .unwrap_or_default();
            let of = |state| ones.iter().filter(|one| one.state() == state).count();
            let (ready, beginning) = (of(State::Ready), of(State::Beginning));
            let in_hand = ones.iter().map(|one| one.in_hand()).sum();
            let went = went.get(beside.name);
            let fits = self.fits(beside);
            self.machine.set_program(beside.name, |here| {
                here.held = ones.len();
                here.holds = ones.len() as u64 * beside.memory;
                here.ready = ready;
                here.beginning = beginning;
                here.in_hand = in_hand;
                here.places = ready * beside.at_once;
                here.fits = fits;
                here.held_back = went.is_some_and(Went::held_back);
                here.failed = went.map_or(0, |went| went.failed);
                here.why = went.and_then(|went| went.why.clone());
            });
        }
    }

    fn fits(&self, beside: &Beside) -> bool {
        let there = self.there.all();
        let of = |one: &Beside| there.get(one.name).map_or(0, Vec::len) as u64;
        let taken: u64 = self.all.iter().map(|one| of(one) * one.memory).sum();
        taken.saturating_add(beside.memory) <= self.machine.does().borrow().memory
    }

    /// The room is the machine's, whichever of its runs has it: one that takes over, and the one before it, share it.
    fn waits(&self, beside: &Beside, runs: &[Run]) -> bool {
        let mine = runs.iter().find(|one| one.row.run == self.machine.run);
        let mine = mine.map(|one| (one.row.started_at, one.row.run));
        let is_twin = |one: &&Run| {
            one.row.here && one.row.name == self.machine.name && one.row.run != self.machine.run
        };
        let twins: Vec<&Run> = runs.iter().filter(is_twin).collect();
        let later = |one: &&Run| Some((one.row.started_at, one.row.run)) > mine;
        if twins.iter().any(later) {
            return true;
        }
        let there = self.there.all();
        let of = |one: &Beside| there.get(one.name).map_or(0, Vec::len);
        let held = |one: &&Run| one.report.programs.get(beside.name).map_or(0, |of| of.held);
        let held = of(beside) + twins.iter().map(held).sum::<usize>();
        let does = self.machine.does();
        let does = does.borrow();
        if held >= does.programs.get(beside.name).map_or(0, |span| span.most) {
            return true;
        }
        let theirs = twins.iter().flat_map(|one| one.report.programs.values());
        let theirs: u64 = theirs.map(|of| of.holds).sum();
        let ours: u64 = self.all.iter().map(|one| of(one) as u64 * one.memory).sum();
        !twins.is_empty() && theirs + ours + beside.memory > does.memory
    }

    fn measure(&self, ticks: &mut BTreeMap<i32, u64>) {
        let all = self.there.all().clone();
        let groups: Vec<_> = all.values().flatten().map(|one| one.group).collect();
        let used = used(&groups);
        for beside in self.all.iter() {
            for one in all.get(beside.name).into_iter().flatten() {
                let of = used.get(&one.group.as_raw_nonzero().get());
                let holds = of.copied().unwrap_or_default().memory;
                if holds > beside.memory {
                    one.end(format!(
                        "it held {holds} bytes of memory, and may hold {}",
                        beside.memory
                    ));
                }
            }
        }
        let more = used.iter().map(|(group, used)| {
            let before = ticks.get(group).copied().unwrap_or_default();
            used.ticks.saturating_sub(before)
        });
        let machine = &self.machine;
        machine
            .ticks_of_programs
            .fetch_add(more.sum(), Ordering::Relaxed);
        let memory = used.values().map(|used| used.memory).sum();
        machine.memory_of_programs.store(memory, Ordering::Relaxed);
        *ticks = used
            .iter()
            .map(|(group, used)| (*group, used.ticks))
            .collect();
    }

    async fn world(&self) -> Result<World> {
        let mut ask = Batch::default();
        ask.read("machines", RUNS, Vec::new());
        ask.read("machines", ORDERS, Vec::new());
        let db = self.cx.write.get().await?;
        read(ask.alone(&db).await?)
    }

    async fn look(
        &self,
        went: &mut BTreeMap<&'static str, Went>,
        living: &mut JoinSet<Gone>,
        begun_by: &str,
        altered: &Arc<Notify>,
    ) -> Result<bool> {
        let world = self.world().await?;
        let mut more = false;
        for beside in &*self.all {
            let went_so_far = went.entry(beside.name).or_default();
            let order = world.orders.get(beside.name);
            let pressed = order.map_or(0, |order| order.pressed);
            if went_so_far
                .pressed
                .replace(pressed)
                .is_some_and(|was| was != pressed)
            {
                went_so_far.failed = 0;
                went_so_far.again = None;
            }
            let load = self.queue.load(&self.cx, beside.lane()).await?;
            let runs = order.map_or(beside.runs, |order| order.runs(beside.runs));
            let by_hand = order.and_then(|order| order.by_hand);
            let idle = Duration::from_secs(u64::try_from(runs.idle).unwrap_or(1));
            let spare = |one: &Arc<One>| one.idle().is_some_and(|been| been >= idle);
            let ones = self
                .there
                .all()
                .get(beside.name)
                .cloned()
                .unwrap_or_default();
            let (held_back, spares) = (
                went_so_far.held_back(),
                ones.iter().filter(|one| spare(one)).count(),
            );
            let waits = self.waits(beside, &world.runs);
            self.machine.set_program(beside.name, |here| {
                here.waits = waits;
                here.spare = spares;
                here.held_back = held_back;
            });
            let of = |state| ones.iter().filter(|one| one.state() == state).count();
            let (ready, beginning) = (of(State::Ready), of(State::Beginning));
            let there = seen(&world.runs, beside, self.machine.run, |one| {
                one.there = ready + beginning;
                one.beginning = beginning;
            });
            let places: usize = there
                .iter()
                .map(|one| (one.there - one.beginning) * beside.at_once)
                .sum();
            let piled = went_so_far.piled(load, places, beside.piles_within);
            let now = self.cx.zone.to_datetime(self.cx.now()).time();
            let asked = Asked {
                on: runs.is_on(by_hand, now, load.due > 0 || load.doing > 0),
                lingers: runs.waits_for_idle(by_hand),
                due: load.due > 0,
                piled,
            };
            self.tell(went);
            let mine = |runs: &[Run]| {
                let here = self.machine.program(beside.name);
                let span = self
                    .machine
                    .does()
                    .borrow()
                    .programs
                    .get(beside.name)
                    .copied();
                let waits = self.waits(beside, runs);
                let all = seen(runs, beside, self.machine.run, |one| {
                    one.there = here.there();
                    one.beginning = here.beginning;
                    one.spare = here.spare;
                    one.span = span.unwrap_or_default();
                    one.able = here.able() && !waits;
                    one.failing = here.failing();
                });
                step(self.machine.run, &all, asked)
            };
            if mine(&world.runs) == Step::Nothing {
                continue;
            }
            more |= self
                .takes_step(beside, mine, spare, went, living, begun_by, altered)
                .await?;
        }
        Ok(more)
    }

    #[allow(clippy::too_many_arguments, reason = "what one look has in its hands")]
    async fn takes_step(
        &self,
        beside: &Beside,
        decides: impl Fn(&[Run]) -> Step,
        spare: impl Fn(&Arc<One>) -> bool,
        went: &mut BTreeMap<&'static str, Went>,
        living: &mut JoinSet<Gone>,
        begun_by: &str,
        altered: &Arc<Notify>,
    ) -> Result<bool> {
        let tx = roka_database::Tx::begin(&self.cx.write, Mode::Write).await?;
        let mut before = Batch::default();
        let lock = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";
        for at in [beside.name, &format!("on {}", self.machine.name)] {
            before.read("machines", lock, vec![Box::new(format!("{ALIVE} {at}"))]);
        }
        tx.send(before).await?;
        let runs = Ask {
            sql: RUNS,
            with: &[],
            rows: true,
        };
        let mut got = tx.ask(Batch::default(), runs).await?;
        let runs = runs_of(got.pop())?;
        let step = decides(&runs);
        let ones = self
            .there
            .all()
            .get(beside.name)
            .cloned()
            .unwrap_or_default();
        let open = |one: &&Arc<One>| one.state() != State::Closing;
        match step {
            Step::Nothing => {}
            Step::Begin => {
                clear_left(begun_by);
                match begin(beside, &self.settings, begun_by, self.there.altered.clone()) {
                    Ok(new) => {
                        let one = new.one();
                        self.there
                            .all()
                            .entry(beside.name)
                            .or_default()
                            .push(one.clone());
                        let (program, altered) = (beside.name, altered.clone());
                        living.spawn(async move {
                            let ended = new.lives(|| altered.notify_one()).await;
                            Gone {
                                program,
                                one,
                                ended,
                            }
                        });
                        tracing::info!(program, "a program beside this one is begun");
                    }
                    Err(error) => {
                        let went = went.entry(beside.name).or_default();
                        let why = format!("{error:#}");
                        tracing::error!(
                            program = beside.name,
                            why,
                            "a program beside this one cannot be begun"
                        );
                        went.came_to_nothing(why, Duration::ZERO);
                    }
                }
            }
            Step::CloseSpare => {
                if let Some(one) = ones.iter().filter(open).find(|one| spare(one)) {
                    one.close();
                }
            }
            Step::Close => {
                let least_busy = ones.iter().filter(open).min_by_key(|one| one.in_hand());
                if let Some(one) = least_busy {
                    one.close();
                }
            }
        }
        self.tell(went);
        let mut says = Batch::default();
        self.machine.say_in(&self.cx, &mut says)?;
        tx.commit(says).await?;
        Ok(step != Step::Nothing)
    }
}

fn runs_of(got: Option<Got>) -> Result<Vec<Run>> {
    let rows = got.map(Got::rows).unwrap_or_default();
    let rows = rows.iter().map(|row| Ok(Run::of(Row::read(row)?)));
    rows.collect()
}

fn read(mut got: Vec<Got>) -> Result<World> {
    let orders = got.pop().map(Got::rows).unwrap_or_default();
    let orders = orders.iter().map(|row| {
        let order = Order::read(row)?;
        Ok((order.name.clone(), order))
    });
    Ok(World {
        orders: orders.collect::<Result<_>>()?,
        runs: runs_of(got.pop())?,
    })
}

fn seen(runs: &[Run], beside: &Beside, me: Uuid, mine: impl Fn(&mut Seen)) -> Vec<Seen> {
    let stay = runs.iter().filter(|one| one.stays() || one.row.run == me);
    let each = stay.map(|one| {
        let here = one.report.programs.get(beside.name);
        let here = here.cloned().unwrap_or_default();
        let span = |of: &Does| of.programs.get(beside.name).copied();
        let mut seen = Seen {
            run: one.row.run,
            name: one.row.name.clone(),
            span: span(&one.does).unwrap_or(Span::default()),
            there: here.there(),
            beginning: here.beginning,
            spare: here.spare,
            able: here.able() && !here.waits,
            failing: here.failing(),
        };
        if seen.run == me {
            mine(&mut seen);
        }
        seen
    });
    each.collect()
}

fn me() -> String {
    let id = std::process::id();
    format!("{id}.{}", begun_at(id).unwrap_or_default())
}

fn begun_at(id: u32) -> Option<String> {
    let said = std::fs::read_to_string(format!("/proc/{id}/stat")).ok()?;
    let (_, rest) = said.rsplit_once(')')?;
    rest.split_whitespace().nth(19).map(str::to_owned)
}

fn clear_left(me: &str) {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return;
    };
    let word = format!("{BEGUN_BY}=");
    for one in processes.flatten() {
        let Ok(told) = std::fs::read(one.path().join("environ")) else {
            continue;
        };
        let by = told
            .split(|b| *b == 0)
            .filter_map(|one| std::str::from_utf8(one).ok())
            .find_map(|one| one.strip_prefix(&word));
        let Some(by) = by.filter(|by| *by != me) else {
            continue;
        };
        let Some((id, at)) = by.split_once('.') else {
            continue;
        };
        let lives = id.parse().ok().and_then(begun_at);
        if lives.as_deref() == Some(at) {
            continue;
        }
        let id = one.file_name().to_string_lossy().parse::<i32>().ok();
        if let Some(left) = id.and_then(rustix::process::Pid::from_raw) {
            tracing::warn!(
                process = id,
                "a program beside one that is no more is ended"
            );
            let _ = rustix::process::kill_process(left, rustix::process::Signal::KILL);
        }
    }
}
