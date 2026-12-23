use std::{
    collections::HashMap,
    hash::{BuildHasher, Hash, RandomState},
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::lock;

/// So much a second for each, and so much at once: a bucket that leaks (GCRA). Of each only the moment is kept at which his is
/// empty again, and that only until it has come. In memory, by each instance for itself: enough to stop what runs away, no quota.
#[derive(Debug)]
pub struct Rates<K> {
    parts: Vec<Mutex<Part<K>>>,
    by: RandomState,
    /// How long one takes to leak out, in nanoseconds; and how much is in a full bucket, in the same.
    each: u64,
    full: u64,
    began: Instant,
}

#[derive(Debug)]
struct Part<K> {
    /// When the bucket of each is empty, in nanoseconds since the beginning.
    empty_at: HashMap<K, u64>,
    tidy_at: u64,
}

/// So that they are not in each other's way.
const PARTS: usize = 64;
/// How often those are let go whose bucket is empty: nothing is lost by it. One part is gone through at a time, by whoever comes to
/// it then.
const TIDY: u64 = 10_000_000_000;

impl<K: Hash + Eq + Clone> Rates<K> {
    pub fn new(a_second: u32, at_once: u32) -> Self {
        let each = 1_000_000_000 / u64::from(a_second.max(1));
        let part = || {
            Mutex::new(Part {
                empty_at: HashMap::new(),
                tidy_at: TIDY,
            })
        };
        Self {
            parts: (0..PARTS).map(|_| part()).collect(),
            by: RandomState::new(),
            each,
            full: each.saturating_mul(u64::from(at_once.max(1))),
            began: Instant::now(),
        }
    }

    /// Puts so many in the bucket of one, all or none: how long until there is room where there is none. More at once than ever
    /// fit are let through, for no wait would help.
    pub fn take(&self, one: &K, many: u32) -> Result<(), Duration> {
        self.take_at(self.now(), one, many)
    }

    /// Whether there is room for one more.
    pub fn has_room(&self, one: &K) -> bool {
        let empty_at = lock(self.part(one)).empty_at.get(one).copied();
        empty_at.is_none_or(|at| at + self.each <= self.now() + self.full)
    }

    /// Of how many something is kept.
    pub fn len(&self) -> usize {
        self.parts.iter().map(|p| lock(p).empty_at.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn now(&self) -> u64 {
        u64::try_from(self.began.elapsed().as_nanos()).unwrap_or(u64::MAX / 2)
    }

    fn part(&self, one: &K) -> &Mutex<Part<K>> {
        let at = usize::try_from(self.by.hash_one(one) >> 58).unwrap_or_default();
        &self.parts[at % PARTS]
    }

    fn take_at(&self, now: u64, one: &K, many: u32) -> Result<(), Duration> {
        let more = self.each * u64::from(many);
        if more > self.full {
            return Ok(());
        }
        let mut part = lock(self.part(one));
        if now >= part.tidy_at {
            part.tidy_at = now + TIDY;
            part.empty_at.retain(|_, at| *at > now);
            part.empty_at.shrink_to_fit();
        }
        match part.empty_at.get_mut(one) {
            Some(at) => {
                let next = (*at).max(now) + more;
                if let Some(over) = next.checked_sub(now + self.full).filter(|o| *o > 0) {
                    return Err(Duration::from_nanos(over));
                }
                *at = next;
            }
            None => {
                part.empty_at.insert(one.clone(), now + more);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where it is not as it should be"
)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    #[test]
    fn so_many_at_once_and_then_as_they_leak_out() {
        let rates = Rates::new(10, 5);
        for _ in 0..5 {
            rates.take_at(0, &"a", 1).unwrap();
        }
        assert_eq!(rates.take_at(0, &"a", 1), Err(Duration::from_millis(100)));
        rates.take_at(0, &"b", 5).unwrap();
        // One has leaked out; two at once have to wait for another.
        let later = SECOND / 10;
        assert_eq!(
            rates.take_at(later, &"a", 2),
            Err(Duration::from_millis(100))
        );
        rates.take_at(later, &"a", 1).unwrap();
        // However long nobody came, no more than so many at once.
        rates.take_at(100 * SECOND, &"a", 5).unwrap();
        assert!(rates.take_at(100 * SECOND, &"a", 1).is_err());
        rates.take_at(0, &"c", 6).unwrap();
    }

    #[test]
    fn those_whose_bucket_is_empty_are_let_go_of() {
        let rates = Rates::new(1000, 1);
        for n in 0..10_000 {
            rates.take_at(0, &n, 1).unwrap();
        }
        assert_eq!(rates.len(), 10_000);
        // Each part is tidied by the first who comes to it.
        for n in 0..1000 {
            rates.take_at(TIDY, &n, 1).unwrap();
        }
        assert_eq!(rates.len(), 1000);
    }

    #[test]
    fn whether_there_is_room_takes_none() {
        let rates = Rates::new(1, 2);
        assert!(rates.has_room(&1));
        rates.take(&1, 1).unwrap();
        assert!(rates.has_room(&1) && rates.has_room(&1));
        rates.take(&1, 1).unwrap();
        assert!(!rates.has_room(&1));
    }
}
