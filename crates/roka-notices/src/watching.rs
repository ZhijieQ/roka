use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::future::try_join_all;
use jiff::tz::TimeZone;
use roka_core::{
    Account, Action, Context, Error, Id, PLACES_CHANGED, Params, Reader, Record, Result, Said,
    SentLive, Topic, WayTo, told_how,
};
use roka_web::{Condition, Reminding};
use tokio::{
    sync::{
        Notify, OnceCell,
        broadcast::{
            Receiver,
            error::{RecvError, TryRecvError},
        },
    },
    time::Instant,
};
use uuid::Uuid;

use crate::{
    Reminders,
    holding::{Holding, Ids, others},
    standing::{self, For, MOST, Mark, STANDING, held, whose},
};

pub(crate) const WOKEN: &str = "reminded";
pub(crate) const WATCH: &str = "notices.watch";
const FEW: usize = 500;
const APART: Duration = Duration::from_secs(1);
const REST: u32 = 4;
const SETTLES: Duration = Duration::from_secs(65);
pub(crate) const PAIRS: usize = 50_000;

pub(crate) fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub(crate) enum Again {
    These(BTreeSet<Uuid>),
    All,
}
impl Again {
    pub(crate) fn and(&mut self, more: Self) {
        match (&mut *self, more) {
            (Self::These(ids), Self::These(more)) => ids.extend(more),
            (Self::These(_), Self::All) => *self = Self::All,
            (Self::All, _) => {}
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Has {
    pub(crate) ids: HashMap<Uuid, Mark>,
    pub(crate) more: bool,
}

#[derive(Default)]
struct Page {
    asks: bool,
    has: HashMap<&'static str, Has>,
    zone: Option<TimeZone>,
    again: HashMap<&'static str, Again>,
}
impl Page {
    fn looks_again(&mut self, name: &'static str, at: Again) {
        match self.again.entry(name) {
            std::collections::hash_map::Entry::Occupied(mut before) => before.get_mut().and(at),
            std::collections::hash_map::Entry::Vacant(none) => {
                none.insert(at);
            }
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Looking(pub(crate) Arc<All>);

#[derive(Default)]
pub(crate) struct All {
    pages: Mutex<Pages>,
    next: AtomicU64,
    closed: Notify,
    opened: Notify,
    learned: OnceCell<Learned>,
    pub(crate) holding: Holding,
}
#[derive(Default)]
struct Pages {
    open: HashMap<u64, (Id<Account>, Arc<Mutex<Page>>)>,
    watched: bool,
    from: Option<Receiver<Said>>,
}

#[derive(Default)]
struct Learned {
    of: HashMap<&'static str, Learns>,
    alone: HashMap<&'static str, BTreeSet<&'static str>>,
    clocks: BTreeSet<&'static str>,
}
struct Learns {
    by: HashMap<&'static str, By>,
    words: HashMap<&'static str, Vec<WayTo>>,
    unsaid: Option<BTreeSet<&'static str>>,
}
impl Learns {
    fn is_told_of(&self, topic: &Topic) -> bool {
        let kind = topic.as_str().split(['/', '.']).next().unwrap_or_default();
        let is_unsaid = |unsaid: &BTreeSet<_>| unsaid.contains(kind);
        !self.unsaid.as_ref().is_none_or(is_unsaid)
            && (self.by.contains_key(kind) || self.words.contains_key(kind))
    }
}

pub(crate) struct Chosen {
    pub(crate) asks: &'static str,
    pub(crate) again: Option<&'static str>,
    pub(crate) kinds: BTreeSet<&'static str>,
    pub(crate) unsaid: BTreeSet<&'static str>,
}

struct By {
    itself: bool,
    ways: Vec<WayTo>,
    unsaid: Unsaid,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unsaid {
    Nothing,
    Holds,
    Whose,
}

pub(crate) struct Open {
    all: Looking,
    no: u64,
    page: Arc<Mutex<Page>>,
}
impl Drop for Open {
    fn drop(&mut self) {
        locked(&self.all.0.pages).open.remove(&self.no);
        self.all.0.closed.notify_one();
    }
}
impl Open {
    pub(crate) fn begins(&self) -> HashMap<&'static str, Again> {
        let mut page = locked(&self.page);
        page.asks = true;
        std::mem::take(&mut page.again)
    }
    pub(crate) fn has(&self, has: HashMap<&'static str, Has>, zone: Option<TimeZone>) {
        let mut page = locked(&self.page);
        (page.asks, page.has) = (false, has);
        page.zone = zone.or(page.zone.take());
    }
    pub(crate) fn topic(&self) -> Topic {
        Topic::new(format!("{WOKEN}/{}", self.no))
    }
}

#[derive(Default)]
struct Told {
    ids: BTreeSet<Uuid>,
    was: BTreeMap<String, BTreeSet<Uuid>>,
    any: bool,
}

#[derive(Default)]
struct Heard {
    kinds: HashMap<String, Told>,
    standing: HashMap<String, Told>,
    missed: bool,
    holds: BTreeSet<&'static str>,
    whole: BTreeSet<&'static str>,
}
impl Heard {
    fn takes(&mut self, topics: &BTreeSet<Topic>) {
        let mut bare = Vec::new();
        for topic in topics {
            let Some((name, which)) = topic.as_str().split_once('/') else {
                bare.push(topic.as_str());
                continue;
            };
            if name == STANDING {
                let (name, id) = which.split_once(':').unwrap_or((which, ""));
                let told = self.standing.entry(name.to_owned()).or_default();
                match id.parse::<Uuid>() {
                    Ok(id) => told.ids.extend([id]),
                    Err(_) => told.any = true,
                }
                continue;
            }
            let (kind, field) = name.split_once('.').unwrap_or((name, ""));
            let told = self.kinds.entry(kind.to_owned()).or_default();
            match (which.parse::<Uuid>(), field) {
                (Ok(id), "") => told.ids.extend([id]),
                (Ok(id), field) => told.was.entry(field.to_owned()).or_default().extend([id]),
                (Err(_), _) => told.any = true,
            }
        }
        for kind in bare {
            self.missed |= kind == PLACES_CHANGED;
            let told = self.kinds.entry(kind.to_owned()).or_default();
            told.any |= told.ids.is_empty();
        }
    }
    fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.standing.is_empty() && !self.missed
    }
    fn waits(&self) -> bool {
        !(self.holds.is_empty() && self.whole.is_empty())
    }
}

#[derive(Default)]
struct Concerned {
    themselves: BTreeSet<Uuid>,
    concerned: BTreeSet<Uuid>,
}

impl Looking {
    pub(crate) async fn tells_of(&self, cx: &Context, one: &Reminding) -> Result<bool> {
        let learned = self.0.learned.get_or_try_init(|| learn(cx)).await?;
        Ok(learned.of.contains_key(one.name))
    }
    pub(crate) async fn chosen(&self, cx: &Context, one: &Reminding) -> Result<Chosen> {
        let learned = self.0.learned.get_or_try_init(|| learn(cx)).await?;
        Ok(match learned.of.get(one.name) {
            Some(its) => {
                let of = |which: Unsaid| {
                    let all = its.by.iter().filter(move |(_, by)| by.unsaid == which);
                    all.map(|(kind, _)| *kind).collect::<BTreeSet<_>>()
                };
                let (holds, whose) = (of(Unsaid::Holds), of(Unsaid::Whose));
                Chosen {
                    asks: "reminders.together",
                    again: Some(match (whose.is_empty(), holds.is_empty()) {
                        (false, _) => "reminders.whole",
                        (true, false) => "reminders.turned",
                        (true, true) => "reminders.changed",
                    }),
                    kinds: its.by.keys().copied().collect(),
                    unsaid: holds.union(&whose).copied().collect(),
                }
            }
            None => Chosen {
                asks: "reminders.alone",
                again: None,
                kinds: learned.alone.get(one.name).cloned().unwrap_or_default(),
                unsaid: BTreeSet::new(),
            },
        })
    }
    pub(crate) fn untold(&self, one: &Reminding, of: BTreeSet<Topic>) -> BTreeSet<Topic> {
        let learned = self.0.learned.get().and_then(|all| all.of.get(one.name));
        let is_told = |topic: &Topic| learned.is_some_and(|its| its.is_told_of(topic));
        of.into_iter().filter(|topic| !is_told(topic)).collect()
    }

    pub(crate) fn open(&self, cx: &Context, account: Id<Account>) -> Open {
        let no = self.0.next.fetch_add(1, Ordering::Relaxed);
        let page: Arc<Mutex<Page>> = Arc::default();
        let mut pages = locked(&self.0.pages);
        pages.open.insert(no, (account, page.clone()));
        if !std::mem::replace(&mut pages.watched, true) {
            self.0.holding.begins();
            pages.from = Some(cx.events.listen());
            self.0.opened.notify_one();
        }
        drop(pages);
        let all = self.clone();
        Open { all, no, page }
    }

    pub(crate) async fn watches(&self, cx: &Context) {
        loop {
            self.0.opened.notified().await;
            let from = locked(&self.0.pages).from.take();
            if let Some(from) = from {
                self.watch(cx, from).await;
            }
        }
    }
    async fn watch(&self, cx: &Context, mut from: Receiver<Said>) {
        let (mut heard, mut rests) = (Heard::default(), Instant::now());
        let (mut were, mut settles) = (Were::new(), Instant::now() + SETTLES);
        loop {
            {
                let mut pages = locked(&self.0.pages);
                if pages.open.is_empty() {
                    pages.watched = false;
                    self.0.holding.ends();
                    return;
                }
            }
            tokio::select! {
                () = tokio::time::sleep_until(rests), if heard.waits() => {}
                () = tokio::time::sleep_until(settles) => {
                    settles = Instant::now() + SETTLES;
                    match self.unsettled(cx).await {
                        Ok(all) => all.into_iter().for_each(|(name, ids)| {
                            heard.standing.entry(name.to_owned()).or_default().ids.extend(ids);
                        }),
                        Err(error) => tracing::warn!(%error, "what holds could not be compared with what was noted"),
                    }
                }
                () = self.0.closed.notified() => continue,
                said = from.recv() => match said {
                    Ok(said) => heard.hears(&said),
                    Err(RecvError::Lagged(_)) => heard.missed = true,
                    Err(RecvError::Closed) => return,
                },
            }
            loop {
                match from.try_recv() {
                    Ok(said) => heard.hears(&said),
                    Err(TryRecvError::Lagged(_)) => heard.missed = true,
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            let rested = Instant::now() >= rests;
            if heard.is_empty() && !(rested && heard.waits()) {
                continue;
            }
            let since = Instant::now();
            let looked = self.look(cx, &mut heard, rested, &mut were).await;
            let looked = looked.unwrap_or_else(|error| {
                tracing::warn!(%error, "whose what has changed is cannot be told: all look again");
                (heard, were) = (Heard::default(), Were::new());
                self.wakes_all(cx);
                true
            });
            if looked {
                rests = Instant::now() + APART.max(since.elapsed() * REST);
            }
        }
    }

    async fn look(
        &self,
        cx: &Context,
        heard: &mut Heard,
        rested: bool,
        were: &mut Were,
    ) -> Result<bool> {
        let holding = &self.0.holding;
        let learned = self.0.learned.get_or_try_init(|| learn(cx)).await?;
        let reminders = cx.shared::<Reminders>()?;
        let (kinds, standing) = (
            std::mem::take(&mut heard.kinds),
            std::mem::take(&mut heard.standing),
        );
        let missed = std::mem::take(&mut heard.missed);
        if missed {
            for name in learned.of.keys() {
                holding.touches(name);
                heard.whole.insert(name);
            }
        }
        let waits = |heard: &Heard, name| heard.whole.contains(name) || heard.holds.contains(name);
        let concerns = |one: &&Reminding| {
            learned.of.get(one.name).is_some_and(|by| {
                standing.contains_key(one.name)
                    || by.by.keys().any(|kind| kinds.contains_key(*kind))
                    || rested && waits(heard, one.name)
            })
        };
        let told: Vec<&Reminding> = reminders.0.iter().filter(concerns).collect();
        self.says_anew(cx, learned, &kinds, missed).await?;
        self.tells_the_time(cx, learned, &kinds, missed).await?;
        if told.is_empty() {
            return Ok(false);
        }
        let mut before = HashMap::new();
        for one in &told {
            let (ids, lost) = holding.touches(one.name);
            let was = were.entry(one.name).or_default();
            was.lost |= lost;
            was.unknown |= ids.is_none() && was.sets.is_empty();
            was.sets.extend(ids.clone());
            before.insert(one.name, ids);
        }
        let there: Vec<_> = {
            let pages = locked(&self.0.pages);
            let there: BTreeSet<_> = pages.open.values().map(|(account, _)| *account).collect();
            there.into_iter().collect()
        };
        let db = Reader::begin_for_many(cx, Action::new(WATCH), Some(&there)).await?;
        for one in &told {
            let its = &mut were.entry(one.name).or_default().its;
            if let Some(told) = standing.get(one.name) {
                its.concerned.extend(&told.ids);
                if told.any {
                    heard.whole.insert(one.name);
                }
            }
            for (kind, by) in &learned.of[one.name].by {
                let Some(told) = kinds.get(*kind) else {
                    continue;
                };
                match by.unsaid {
                    _ if told.any => heard.whole.extend([one.name]),
                    Unsaid::Whose => heard.whole.extend([one.name]),
                    Unsaid::Holds => heard.holds.extend([one.name]),
                    Unsaid::Nothing => {}
                }
                if by.itself {
                    its.themselves.extend(&told.ids);
                }
                match found(&db, one, &by.ways, told).await? {
                    Some(ids) => its.concerned.extend(ids),
                    None => heard.whole.extend([one.name]),
                }
            }
            if its.themselves.len() + its.concerned.len() > FEW {
                heard.whole.insert(one.name);
            }
        }
        let (whole, holds) = match rested {
            true => (
                std::mem::take(&mut heard.whole),
                std::mem::take(&mut heard.holds),
            ),
            false => Default::default(),
        };
        let anew = told.iter().map(|one| async {
            let is_whole = whole.contains(one.name) || holds.contains(one.name);
            let these = &were[one.name].its;
            let these: Vec<_> = these.themselves.union(&these.concerned).copied().collect();
            Ok::<_, Error>(match is_whole {
                true => (*one, Some(held(&db, one, None).await?), these),
                false if these.is_empty() || waits(heard, one.name) => (*one, None, these),
                false => (*one, Some(held(&db, one, Some(&these)).await?), these),
            })
        });
        let (mut woken, mut asked) = (BTreeSet::new(), Vec::new());
        for (one, now, these) in try_join_all(anew).await? {
            let name = one.name;
            let Some(now) = now else {
                if !waits(heard, name) {
                    let was = were.remove(name);
                    before[name]
                        .iter()
                        .for_each(|ids| holding.is(name, ids.clone()));
                    if was.is_some_and(|was| was.lost) {
                        holding.loses(name);
                    }
                }
                continue;
            };
            let was = were.remove(name).unwrap_or_default();
            let is_whole = whole.contains(name);
            if is_whole || holds.contains(name) {
                holding.is(name, now.clone());
                if is_whole || was.lost || was.unknown {
                    match now.len() * there.len() > PAIRS {
                        true => self.wakes(|it| it == name, &mut woken),
                        false => asked.push((one, now, None)),
                    }
                    continue;
                }
                let mut its = was.its;
                for set in &was.sets {
                    its.concerned.extend(others(set, &now));
                }
                let is_its = |id: &&Uuid| its.themselves.contains(id) || its.concerned.contains(id);
                let these = now.iter().filter(is_its).copied().collect();
                asked.push((one, Arc::new(these), Some(its)));
                continue;
            }
            if let Some(Some(before)) = before.get(name) {
                let kept = before.iter().filter(|id| these.binary_search(id).is_err());
                let mut all: Vec<_> = kept.chain(&*now).copied().collect();
                all.sort_unstable();
                holding.is(name, Arc::new(all));
            }
            if was.lost {
                holding.loses(name);
            }
            asked.push((one, now, Some(was.its)));
        }
        let each = asked.iter().map(|(one, held, some)| async {
            match held.is_empty() {
                true => Ok(Some(Vec::new())),
                false => whose(&db, one, held, some.is_none()).await,
            }
        });
        let came = try_join_all(each).await?;
        for ((one, _, some), theirs) in asked.iter().zip(came) {
            match theirs {
                Some(theirs) => self.compares(one.name, some.as_ref(), theirs, &mut woken),
                None => self.wakes(|it| it == one.name, &mut woken),
            }
        }
        if !woken.is_empty() {
            cx.events.hear(Said::Changed(Arc::new(woken)));
        }
        Ok(!(whole.is_empty() && holds.is_empty()))
    }

    async fn says_anew(
        &self,
        cx: &Context,
        learned: &Learned,
        kinds: &HashMap<String, Told>,
        missed: bool,
    ) -> Result<()> {
        let reminders = cx.shared::<Reminders>()?;
        let of = reminders.0.iter().filter_map(|one| {
            let its = learned.of.get(one.name)?.words.iter();
            let its = its.filter_map(|(kind, ways)| Some((ways, kinds.get(*kind)?)));
            let its: Vec<_> = its.collect();
            (missed || !its.is_empty()).then_some((one, its))
        });
        let of: Vec<_> = of.collect();
        if of.is_empty() {
            return Ok(());
        }
        let db = Reader::begin_for_many(cx, Action::new(WATCH), Some(&[])).await?;
        let mut woken = BTreeSet::new();
        for (one, its) in &of {
            let mut ids = (!missed).then(BTreeSet::new);
            for (ways, told) in its {
                let these = match told.any {
                    true => None,
                    false => found(&db, one, ways, told).await?,
                };
                ids = ids.zip(these).map(|(mut ids, these)| {
                    ids.extend(these);
                    ids
                });
            }
            for (no, (_, page)) in &locked(&self.0.pages).open {
                let mut page = locked(page);
                let has = page.has.get(one.name).map(|has| &has.ids);
                let again = match (&ids, has) {
                    (Some(ids), _) if page.asks => Again::These(ids.clone()),
                    (None, _) if page.asks => Again::All,
                    (_, None) => continue,
                    (Some(ids), Some(has)) => {
                        let his = ids.iter().filter(|id| has.contains_key(id));
                        Again::These(his.copied().collect())
                    }
                    (None, Some(has)) => Again::These(has.keys().copied().collect()),
                };
                if matches!(&again, Again::These(ids) if ids.is_empty()) {
                    continue;
                }
                page.looks_again(one.name, again);
                woken.insert(Topic::new(format!("{WOKEN}/{no}")));
            }
        }
        if !woken.is_empty() {
            cx.events.hear(Said::Changed(Arc::new(woken)));
        }
        Ok(())
    }

    async fn tells_the_time(
        &self,
        cx: &Context,
        learned: &Learned,
        kinds: &HashMap<String, Told>,
        missed: bool,
    ) -> Result<()> {
        let mut clocks = learned.clocks.iter();
        if !clocks.any(|kind| missed || kinds.contains_key(*kind)) {
            return Ok(());
        }
        let db = Reader::begin_for_many(cx, Action::new(WATCH), Some(&[])).await?;
        let there: HashSet<_> = {
            let pages = locked(&self.0.pages);
            pages.open.values().map(|(account, _)| *account).collect()
        };
        let there: Vec<_> = there.into_iter().collect();
        let zones = db.zones_of(&there).await?.into_iter().map(|zone| zone.zone);
        let zones: HashMap<_, _> = there.into_iter().zip(zones).collect();
        let mut others = BTreeSet::new();
        for (account, page) in locked(&self.0.pages).open.values() {
            let page = locked(page);
            let is_other =
                page.asks || page.zone.is_some() && page.zone.as_ref() != zones.get(account);
            if zones.contains_key(account) && is_other {
                others.insert(told_how(*account));
            }
        }
        if !others.is_empty() {
            cx.events.hear(Said::Changed(Arc::new(others)));
        }
        Ok(())
    }

    async fn unsettled(&self, cx: &Context) -> Result<Vec<(&'static str, BTreeSet<Uuid>)>> {
        let known = self.0.holding.all();
        if known.is_empty() {
            return Ok(Vec::new());
        }
        let db = Reader::begin_for_many(cx, Action::new(WATCH), Some(&[])).await?;
        let noted = standing::noted(&db).await?;
        let each = known.into_iter().map(|(name, ids)| {
            let noted = noted.get(name).map_or(&[][..], Vec::as_slice);
            (name, others(&ids, noted))
        });
        Ok(each.filter(|(_, ids)| !ids.is_empty()).collect())
    }

    fn compares(
        &self,
        name: &'static str,
        some: Option<&Concerned>,
        theirs: Vec<For>,
        woken: &mut BTreeSet<Topic>,
    ) {
        let mut now: HashMap<Id<Account>, HashMap<Uuid, Mark>> = HashMap::new();
        for one in theirs {
            let his = now.entry(one.account_id).or_default();
            his.insert(one.id, one.mark());
        }
        let (none, has_none) = (HashMap::new(), Has::default());
        for (no, (account, page)) in &locked(&self.0.pages).open {
            let mut page = locked(page);
            let (his, has) = (
                now.get(account).unwrap_or(&none),
                page.has.get(name).unwrap_or(&has_none),
            );
            let again = match some {
                Some(some) => {
                    let is_other = |id: &&Uuid| page.asks || his.get(id) != has.ids.get(id);
                    let concerned = some.concerned.iter().filter(is_other);
                    let there = |id: &&Uuid| his.contains_key(id) || has.ids.contains_key(id);
                    let themselves = some.themselves.iter().filter(|id| page.asks || there(id));
                    Again::These(themselves.chain(concerned).copied().collect())
                }
                None if page.asks || has.more || his.len() > MOST => {
                    let alike = his.len() > MOST && has.more;
                    let had = has
                        .ids
                        .iter()
                        .filter(|(id, mark)| his.get(id) == Some(mark));
                    match !page.asks && alike && had.count() == has.ids.len() {
                        true => continue,
                        false => Again::All,
                    }
                }
                None => {
                    let all = his.keys().chain(has.ids.keys());
                    let others = all.filter(|id| his.get(id) != has.ids.get(id));
                    Again::These(others.copied().collect())
                }
            };
            if matches!(&again, Again::These(ids) if ids.is_empty()) {
                continue;
            }
            page.looks_again(name, again);
            woken.insert(Topic::new(format!("{WOKEN}/{no}")));
        }
    }

    fn wakes(&self, which: impl Fn(&str) -> bool, woken: &mut BTreeSet<Topic>) {
        let learned = self.0.learned.get();
        let names = learned.into_iter().flat_map(|all| all.of.keys());
        let names: Vec<_> = names.copied().filter(|name| which(name)).collect();
        for (no, (_, page)) in &locked(&self.0.pages).open {
            let mut page = locked(page);
            names
                .iter()
                .for_each(|name| page.looks_again(name, Again::All));
            woken.insert(Topic::new(format!("{WOKEN}/{no}")));
        }
    }
    fn wakes_all(&self, cx: &Context) {
        let mut woken = BTreeSet::new();
        self.wakes(|_| true, &mut woken);
        cx.events.hear(Said::Changed(Arc::new(woken)));
    }
}

type Were = HashMap<&'static str, Was>;
#[derive(Default)]
struct Was {
    sets: Vec<Ids>,
    lost: bool,
    unknown: bool,
    its: Concerned,
}

impl Heard {
    fn hears(&mut self, said: &Said) {
        match said {
            Said::Changed(topics) => self.takes(topics),
            Said::Anything => self.missed = true,
        }
    }
}

#[derive(Record)]
struct Its {
    id: Uuid,
}

async fn found(
    db: &Reader,
    one: &Reminding,
    ways: &[WayTo],
    told: &Told,
) -> Result<Option<Vec<Uuid>>> {
    let mut asks = Vec::new();
    let ids: Vec<Uuid> = told.ids.iter().copied().collect();
    for way in ways {
        let mut from = format!("{} AS row_0", one.table);
        let last = way.len();
        for (nth, (table, theirs, mine)) in way.iter().enumerate() {
            let n = nth + 1;
            if n == last
                && let Some(was) = told.was.get(*theirs)
            {
                let was: Vec<Uuid> = was.iter().copied().collect();
                asks.push((format!("{from} WHERE row_{nth}.{mine} = ANY ($1)"), was));
            }
            from.push_str(&format!(
                " JOIN {table} AS row_{n} ON row_{n}.{theirs} = row_{nth}.{mine}"
            ));
        }
        if !ids.is_empty() {
            asks.push((
                format!("{from} WHERE row_{last}.id = ANY ($1)"),
                ids.clone(),
            ));
        }
    }
    let whole = db.unchecked("which records are to be looked at, by their ids alone");
    let each = asks.iter().map(|(from, with)| {
        let whole = &whole;
        let sql = format!("SELECT row_0.id FROM {from} LIMIT {}", FEW + 1);
        async move { whole.all::<Its>(&sql, &[with]).await }
    });
    let mut all = Vec::new();
    for some in try_join_all(each).await? {
        if some.len() > FEW {
            return Ok(None);
        }
        all.extend(some.into_iter().map(|one| one.id));
    }
    Ok(Some(all))
}

async fn learn(cx: &Context) -> Result<Learned> {
    let mut action = Action::new(WATCH);
    action.live = Some(Arc::new(SentLive::default()));
    let db = Reader::begin_for_many(cx, action, None).await?;
    let mut all = Learned {
        clocks: db.zones_hang_on()?,
        ..Learned::default()
    };
    for one in &cx.shared::<Reminders>()?.0 {
        let asks = async {
            held(&db, one, Some(&[])).await?;
            whose(&db, one, &[], false).await
        };
        let (said, watched) = db.watched_by(asks).await;
        said?;
        let kinds = watched
            .iter()
            .filter_map(|topic| cx.kinds.get(topic.as_str()));
        let kinds = kinds.map(|kind| kind.name).chain([one.kind]);
        let (can, _) = db.asked_of_many();
        if !can {
            tracing::debug!(reminder = one.name, "it is asked by each for himself");
            all.alone.insert(one.name, kinds.collect());
            continue;
        }
        let unsaid_in = |conditions: &[Condition], ways: &[WayTo]| -> Result<BTreeSet<_>> {
            for what in conditions {
                one.asks(&db, *what, &mut Params::default())?;
            }
            let (_, blind) = db.asked_of_many();
            let blind = blind.iter().filter_map(|table| db.kind_told(table));
            let ways = ways.iter().flat_map(|way| unsaid_by(&db, one, way));
            Ok(blind.chain(ways).collect())
        };
        let holds = unsaid_in(&[Condition::Holds], &one.holds_by)?;
        let whom = [Condition::Who, Condition::Later, Condition::Seen];
        let whom = unsaid_in(&whom, &one.ways)?;
        one.asks(&db, Condition::Whole, &mut Params::default())?;
        let (is_for_many, blind) = db.asked_of_many();
        let blind = blind.iter().filter_map(|table| db.kind_told(table));
        let ways = one.whole_by.iter().flat_map(|way| unsaid_by(&db, one, way));
        let unsaid: BTreeSet<_> = blind.chain(ways).collect();
        let mut words = HashMap::new();
        for way in one.whole_by.iter().filter(|_| is_for_many) {
            for (nth, (table, ..)) in way.iter().enumerate() {
                let told = db.kind_told(table).filter(|kind| !unsaid.contains(kind));
                if let Some(kind) = told {
                    let ways: &mut Vec<WayTo> = words.entry(kind).or_default();
                    ways.push(way[..=nth].to_vec());
                }
            }
        }
        let unsaid_words = is_for_many.then_some(unsaid);
        let ways = one.ways.iter().chain(&one.holds_by).flatten();
        let ways = ways.filter_map(|(table, ..)| db.kind_told(table));
        let kinds: BTreeSet<_> = kinds
            .chain(ways)
            .chain(holds.iter().chain(&whom).copied())
            .collect();
        let by = |kind: &'static str| {
            let table = cx.kinds.get(kind).map_or("", |kind| kind.table);
            let mut ways = BTreeSet::new();
            for way in one.ways.iter().chain(&one.holds_by) {
                let ends = way.iter().enumerate().filter(|(_, (at, ..))| *at == table);
                ways.extend(ends.map(|(nth, _)| way[..=nth].to_vec()));
            }
            let itself = kind == one.kind;
            let unsaid = match () {
                () if whom.contains(kind) => Unsaid::Whose,
                () if holds.contains(kind) => Unsaid::Holds,
                () if !itself && ways.is_empty() => Unsaid::Whose,
                () => Unsaid::Nothing,
            };
            By {
                itself,
                ways: ways.into_iter().collect(),
                unsaid,
            }
        };
        let its: HashMap<_, _> = kinds.into_iter().map(|kind| (kind, by(kind))).collect();
        let unsaid = its.iter().filter(|(_, by)| by.unsaid != Unsaid::Nothing);
        let unsaid: BTreeMap<_, _> = unsaid.map(|(kind, by)| (*kind, by.unsaid)).collect();
        if !unsaid.is_empty() {
            tracing::debug!(
                reminder = one.name,
                ?unsaid,
                "it is looked at whole when one of these changes: Rule::by_rows says how to find of which records"
            );
        }
        let learns = Learns {
            by: its,
            words,
            unsaid: unsaid_words,
        };
        all.of.insert(one.name, learns);
    }
    Ok(all)
}

fn unsaid_by(db: &Reader, one: &Reminding, way: &WayTo) -> Vec<&'static str> {
    let kinds = &db.context().kinds;
    let mut before = Some(one.kind);
    let mut unsaid = Vec::new();
    for (table, theirs, mine) in way {
        let kind = db.kind_told(table);
        let is_said = match kinds.parts().find(|part| part.table == *table) {
            Some(part) => before == Some(part.of) && *theirs == part.by && *mine == "id",
            None => {
                let points = kind.and_then(|kind| kinds.get(kind));
                let mut points = points.into_iter().flat_map(|kind| (kind.points)());
                *theirs == "id" || points.any(|one| one.field == *theirs)
            }
        };
        if !is_said {
            unsaid.extend(kind);
        }
        before = kind;
    }
    unsaid
}
