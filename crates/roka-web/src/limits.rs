//! How much each asks for: how many requests a second, and how many answers sent live at once.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{BuildHasher, RandomState},
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use roka_core::{Caller, Origin, Refusal, Result};
use roka_guard::Rates;
use tokio::sync::oneshot;

/// Whose requests are counted together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Who {
    Account([u8; 16]),
    /// Of IPv6 what one subscriber is given, the first 64 bits.
    Address(IpAddr),
    /// What came from there and proved nothing.
    Wrong(IpAddr),
}

/// How many times as much an address may ask for that stands for a whole office.
const OFFICE: u32 = 5;

impl Who {
    /// Who is counted, and how much of a share one request of his is: somebody by himself uses up his faster than an office does.
    fn of(caller: &Caller) -> (Self, u32) {
        match (caller.key, caller.account) {
            (Some(key), _) => (Self::Account(key.into_bytes()), OFFICE),
            (None, Some(account)) => (Self::Account(account.uuid().into_bytes()), OFFICE),
            (None, None) => (Self::Address(caller.origin.network()), 1),
        }
    }
}

/// So many requests a second each caller may make, and so many at once.
pub(crate) struct Limits {
    rates: Rates<Who>,
    good: Mutex<Good>,
}

/// What proved somebody lately, by a print of it: this span of time and the one before.
struct Good {
    by: RandomState,
    now: HashSet<u64>,
    before: HashSet<u64>,
    since: Instant,
}
const SPAN: Duration = Duration::from_mins(10);

impl Limits {
    pub fn new((rate, burst): (u32, u32)) -> Self {
        Self {
            rates: Rates::new(rate.saturating_mul(OFFICE), burst.saturating_mul(OFFICE)),
            good: Mutex::new(Good {
                by: RandomState::new(),
                now: HashSet::new(),
                before: HashSet::new(),
                since: Instant::now(),
            }),
        }
    }

    /// Counts one request; 429 where there are too many, with when there is room again.
    pub fn take(&self, caller: &Caller) -> Result<()> {
        let (who, weight) = Who::of(caller);
        self.counts(who, weight)
    }

    /// Whether what is shown from there is looked at: where too much came that proved nothing, the database is asked only about
    /// what proved somebody lately, so that one who guesses does not shut out the office he is in.
    pub fn looks_at(&self, origin: &Origin, shown: &str) -> Result<()> {
        let who = Who::Wrong(origin.network());
        if self.rates.has_room(&who) || self.good().has(shown) {
            return Ok(());
        }
        self.counts(who, 1)
    }

    /// What was shown proved somebody.
    pub fn was_right(&self, shown: &str) {
        self.good().keep(shown);
    }

    fn good(&self) -> MutexGuard<'_, Good> {
        self.good.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was shown proved nothing.
    pub fn was_wrong(&self, origin: &Origin) -> Result<()> {
        self.counts(Who::Wrong(origin.network()), 1)
    }

    fn counts(&self, who: Who, weight: u32) -> Result<()> {
        self.rates.take(&who, weight).map_err(|after| {
            Refusal::new(429, "too_many_requests")
                .again_in(after)
                .into()
        })
    }
}

impl Good {
    fn has(&self, shown: &str) -> bool {
        let print = self.by.hash_one(shown);
        self.now.contains(&print) || self.before.contains(&print)
    }
    fn keep(&mut self, shown: &str) {
        if self.since.elapsed() > SPAN {
            self.before = std::mem::take(&mut self.now);
            self.since = Instant::now();
        }
        self.now.insert(self.by.hash_one(shown));
    }
}

/// How many answers one may have sent live to him at once, on this instance; an address stands for an office.
const LIVE_EACH: usize = 40;

/// Who has answers sent live to him. One more than he may have ends the one he has had longest: the page he opened last is the one
/// he looks at.
#[derive(Default)]
pub(crate) struct Lives(Mutex<HashMap<Who, VecDeque<Live>>>);

struct Live {
    id: u64,
    ends: oneshot::Sender<()>,
}

/// One of them, as long as it is sent.
pub(crate) struct Kept {
    lives: Arc<Lives>,
    who: Who,
    id: u64,
}

impl Lives {
    fn all(&self) -> MutexGuard<'_, HashMap<Who, VecDeque<Live>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One more of his, and what says that it is to end for a newer one.
    pub fn one_more(self: &Arc<Self>, caller: &Caller) -> (Kept, oneshot::Receiver<()>) {
        let (who, weight) = Who::of(caller);
        let most = if weight == OFFICE {
            LIVE_EACH
        } else {
            LIVE_EACH * OFFICE as usize
        };
        let (ends, ended) = oneshot::channel();
        let mut all = self.all();
        let his = all.entry(who).or_default();
        let id = his.back().map_or(0, |last| last.id + 1);
        his.push_back(Live { id, ends });
        if his.len() > most
            && let Some(oldest) = his.pop_front()
        {
            let _ = oldest.ends.send(()); // it may just have ended by itself
        }
        let kept = Kept {
            lives: self.clone(),
            who,
            id,
        };
        (kept, ended)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let mut all = self.lives.all();
        if let Some(his) = all.get_mut(&self.who) {
            his.retain(|one| one.id != self.id);
            if his.is_empty() {
                all.remove(&self.who);
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where it is not as it should be"
)]
mod tests {
    use super::*;

    #[test]
    fn one_more_than_he_may_have_ends_the_oldest() {
        let lives = Arc::new(Lives::default());
        let ann = Caller {
            account: Some(uuid::Uuid::from_u128(1).into()),
            ..Caller::default()
        };
        let mut hers: Vec<_> = (0..=LIVE_EACH).map(|_| lives.one_more(&ann)).collect();
        assert!(hers[0].1.try_recv().is_ok(), "the first is over");
        assert!(hers[1].1.try_recv().is_err());
        // Another is none of hers, and an office has room for more.
        let _nobody: Vec<_> = (0..=LIVE_EACH)
            .map(|_| lives.one_more(&Caller::default()))
            .collect();
        assert!(hers[1].1.try_recv().is_err());
        hers.clear();
        assert_eq!(lives.all().len(), 1, "nothing is kept of who has none");
    }
}
