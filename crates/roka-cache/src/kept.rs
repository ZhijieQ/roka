//! Values kept in the memory of one instance: so many at most, each for so long, and each read once for all who ask for it at once.
//!
//! What goes when there is no more room is found as SIEVE does it: a hand goes from the oldest to the newest, lets stay what was
//! asked for since it came by last, and takes the first that was not. What is asked for once goes soon, and a value found is only
//! marked: nothing is moved.

use std::{
    collections::HashMap,
    hash::{BuildHasher as _, RandomState},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use roka_core::{Error, Result};
use tokio::sync::OnceCell;

pub(crate) struct Kept<V> {
    parts: Vec<Mutex<Part<V>>>,
    hasher: RandomState,
    /// So many in each part.
    most: usize,
    lasts: Duration,
}

/// From so many on they are in parts, each with its lock.
const LARGE: usize = 1024;
const PARTS: usize = 16;

struct Part<V> {
    at: HashMap<Arc<str>, usize>,
    all: Vec<Option<One<V>>>,
    free: Vec<usize>,
    oldest: Option<usize>,
    newest: Option<usize>,
    hand: Option<usize>,
    /// What is being read just now, by key.
    under_way: HashMap<Arc<str>, Arc<Reading<V>>>,
    /// When something was forgotten last: who began to look at the database before sees what was before.
    forgot: Option<Instant>,
}

struct One<V> {
    key: Arc<str>,
    value: Arc<V>,
    since: Instant,
    /// Asked for since the hand came by last.
    asked: bool,
    older: Option<usize>,
    newer: Option<usize>,
}

/// One value that is read for all who ask for it meanwhile.
struct Reading<V> {
    begun: Instant,
    came: OnceCell<std::result::Result<Arc<V>, Shared>>,
}

/// Why it could not be read, for each who waited for it: as it is, so that each can tell what it was (the database is away).
#[derive(Clone, Debug)]
enum Shared {
    Refused(Box<roka_core::Refusal>),
    Failed(Arc<anyhow::Error>),
}

#[derive(Debug)]
struct Together(Arc<anyhow::Error>);
impl std::fmt::Display for Together {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a value to be kept was not read")
    }
}
impl std::error::Error for Together {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        let error: &anyhow::Error = &self.0;
        let error: &(dyn std::error::Error + Send + Sync) = error.as_ref();
        Some(error)
    }
}

impl Shared {
    fn of(error: Error) -> Self {
        match error {
            Error::Refused(no) => Self::Refused(no),
            Error::Failed(error) => Self::Failed(Arc::new(error)),
        }
    }
    fn back(self) -> Error {
        match self {
            Self::Refused(no) => Error::Refused(no),
            Self::Failed(error) => anyhow::Error::new(Together(error)).into(),
        }
    }
}

enum Found<V> {
    Kept(Arc<V>),
    Reading(Arc<Reading<V>>),
    /// What he reads may be what was before: it is for him alone.
    Alone,
}

impl<V> Kept<V> {
    pub(crate) fn new(most: usize, lasts: Duration) -> Self {
        let parts = if most < LARGE { 1 } else { PARTS };
        Self {
            parts: (0..parts).map(|_| Mutex::new(Part::new())).collect(),
            hasher: RandomState::new(),
            most: most.div_ceil(parts).max(1),
            lasts,
        }
    }

    fn part(&self, key: &str) -> MutexGuard<'_, Part<V>> {
        let nth = self.hasher.hash_one(key) as usize % self.parts.len();
        lock(&self.parts[nth])
    }

    /// Forgets a key, an empty one all of it; what is being read of it just now is not kept.
    pub(crate) fn forget(&self, key: &str) {
        let now = Instant::now();
        if key.is_empty() {
            for part in &self.parts {
                *lock(part) = Part {
                    forgot: Some(now),
                    ..Part::new()
                };
            }
            return;
        }
        let mut part = self.part(key);
        part.forgot = Some(now);
        part.under_way.remove(key);
        if let Some(nth) = part.at.get(key).copied() {
            part.take(nth);
        }
    }

    fn find(&self, key: &str, from: Option<Instant>) -> Found<V> {
        let mut part = self.part(key);
        if let Some(nth) = part.at.get(key).copied()
            && let Some(one) = &mut part.all[nth]
        {
            if one.since.elapsed() < self.lasts {
                one.asked = true;
                return Found::Kept(one.value.clone());
            }
            part.take(nth);
        }
        if !from.is_some_and(|from| part.forgot.is_none_or(|forgot| from > forgot)) {
            return Found::Alone;
        }
        if let Some(reading) = part.under_way.get(key) {
            return Found::Reading(reading.clone());
        }
        let reading = Arc::new(Reading {
            begun: Instant::now(),
            came: OnceCell::new(),
        });
        part.under_way.insert(key.into(), reading.clone());
        Found::Reading(reading)
    }

    /// The value of a key: kept, being read just now by another, or read. `from`: since when the database is as who asks sees it.
    /// Says too whether it was there.
    pub(crate) async fn get<Fut: Future<Output = Result<V>>>(
        &self,
        key: &str,
        from: Option<Instant>,
        read: impl Fn() -> Fut,
    ) -> (Result<Arc<V>>, bool) {
        let reading = match self.find(key, from) {
            Found::Kept(value) => return (Ok(value), true),
            Found::Alone => return (read().await.map(Arc::new), false),
            Found::Reading(reading) => reading,
        };
        let waits = Waits {
            kept: self,
            key,
            reading,
        };
        // Where who reads it goes away, the next of those who wait reads it.
        let read = async { read().await.map(Arc::new).map_err(Shared::of) };
        let came = waits.reading.came.get_or_init(|| read).await.clone();
        (came.map_err(Shared::back), false)
    }
}

/// One who waits for what is being read. The first who has it keeps it for all, and the last who goes away without it takes it
/// from what is being read.
struct Waits<'a, V> {
    kept: &'a Kept<V>,
    key: &'a str,
    reading: Arc<Reading<V>>,
}

impl<V> Drop for Waits<'_, V> {
    fn drop(&mut self) {
        let mut part = self.kept.part(self.key);
        let ours = part.under_way.get(self.key);
        // Forgotten meanwhile, what was read may be what was before.
        if !ours.is_some_and(|ours| Arc::ptr_eq(ours, &self.reading)) {
            return;
        }
        match self.reading.came.get() {
            Some(Ok(value)) => {
                part.under_way.remove(self.key);
                part.put(self.key, value.clone(), self.reading.begun, self.kept);
            }
            Some(Err(_)) => drop(part.under_way.remove(self.key)),
            None if Arc::strong_count(&self.reading) == 2 => {
                part.under_way.remove(self.key);
            }
            None => {}
        }
    }
}

impl<V> Part<V> {
    fn new() -> Self {
        Self {
            at: HashMap::new(),
            all: Vec::new(),
            free: Vec::new(),
            oldest: None,
            newest: None,
            hand: None,
            under_way: HashMap::new(),
            forgot: None,
        }
    }

    fn one(&mut self, nth: Option<usize>) -> Option<&mut One<V>> {
        self.all.get_mut(nth?)?.as_mut()
    }

    fn put(&mut self, key: &str, value: Arc<V>, since: Instant, kept: &Kept<V>) {
        if let Some(nth) = self.at.get(key).copied() {
            self.take(nth);
        }
        while self.at.len() >= kept.most {
            self.make_room(kept.lasts);
        }
        let key: Arc<str> = key.into();
        let one = Some(One {
            key: key.clone(),
            value,
            since,
            asked: false,
            older: self.newest,
            newer: None,
        });
        let nth = if let Some(nth) = self.free.pop() {
            self.all[nth] = one;
            nth
        } else {
            self.all.push(one);
            self.all.len() - 1
        };
        match self.one(self.newest) {
            Some(before) => before.newer = Some(nth),
            None => self.oldest = Some(nth),
        }
        self.newest = Some(nth);
        self.at.insert(key, nth);
    }

    fn make_room(&mut self, lasts: Duration) {
        let mut at = self.hand.or(self.oldest);
        while let Some(one) = self.one(at)
            && one.asked
            && one.since.elapsed() < lasts
        {
            one.asked = false;
            at = one.newer.or(self.oldest);
        }
        self.hand = at;
        if let Some(nth) = at {
            self.take(nth);
        }
    }

    fn take(&mut self, nth: usize) {
        let Some(one) = self.all[nth].take() else {
            return;
        };
        self.at.remove(&one.key);
        self.free.push(nth);
        match self.one(one.older) {
            Some(older) => older.newer = one.newer,
            None => self.oldest = one.newer,
        }
        match self.one(one.newer) {
            Some(newer) => newer.older = one.older,
            None => self.newest = one.older,
        }
        if self.hand == Some(nth) {
            self.hand = one.newer;
        }
    }
}

fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test stops where it is wrong")]
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const LONG: Duration = Duration::from_mins(1);

    async fn get(kept: &Kept<u32>, key: &str, value: u32) -> u32 {
        let read = || async move { Ok(value) };
        *kept.get(key, Some(Instant::now()), read).await.0.unwrap()
    }
    fn has(kept: &Kept<u32>, key: &str) -> bool {
        kept.part(key).at.contains_key(key)
    }
    /// The chain holds just those that are there, either way.
    fn whole<V>(kept: &Kept<V>) {
        for part in &kept.parts {
            let part = lock(part);
            let (mut there, mut at, mut before) = (0, part.oldest, None);
            while let Some(nth) = at {
                let one = part.all[nth].as_ref().unwrap();
                assert_eq!((one.older, part.at[&one.key]), (before, nth));
                (before, at, there) = (at, one.newer, there + 1);
            }
            assert_eq!((there, before), (part.at.len(), part.newest));
            assert!(there <= kept.most && part.under_way.is_empty());
        }
    }

    #[tokio::test]
    async fn what_is_asked_for_stays_and_what_was_asked_for_once_goes() {
        let kept = Kept::new(3, LONG);
        for key in ["a", "b", "c"] {
            get(&kept, key, 1).await;
        }
        assert_eq!(get(&kept, "a", 2).await, 1);
        for key in ["d", "e", "f", "g"] {
            get(&kept, key, 1).await;
            whole(&kept);
        }
        assert!(has(&kept, "a") && has(&kept, "g") && !has(&kept, "b"));
    }

    #[tokio::test]
    async fn any_order_of_things_leaves_it_whole() {
        let kept = Kept::new(20, LONG);
        let mut at = 1u32;
        for _ in 0..20_000 {
            at = at.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let key = (at >> 16) % 40;
            if at.is_multiple_of(7) {
                kept.forget(&key.to_string());
            } else {
                assert_eq!(get(&kept, &key.to_string(), key).await, key);
            }
        }
        whole(&kept);
        kept.forget("");
        whole(&kept);
        assert_eq!(
            kept.parts.iter().map(|p| lock(p).at.len()).sum::<usize>(),
            0
        );
    }

    #[tokio::test]
    async fn it_goes_when_its_time_is_over() {
        let kept = Kept::new(3, Duration::from_millis(20));
        assert_eq!(get(&kept, "a", 1).await, 1);
        assert_eq!(get(&kept, "a", 2).await, 1);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(get(&kept, "a", 3).await, 3);
    }

    #[tokio::test]
    async fn many_at_once_are_one_reading_and_what_goes_wrong_is_told_to_each_as_it_is() {
        let (kept, times) = (Kept::<u32>::new(3, LONG), AtomicU32::new(0));
        let ask = |fails: bool| {
            let (kept, times) = (&kept, &times);
            kept.get("a", Some(Instant::now()), move || async move {
                times.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                if fails {
                    let gone = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
                    return Err(anyhow::Error::new(gone).into());
                }
                Ok(7)
            })
        };
        for (one, _) in futures_util::future::join_all((0..5).map(|_| ask(true))).await {
            let Err(Error::Failed(error)) = one else {
                panic!("it went well")
            };
            let is_io = |e: &(dyn std::error::Error + 'static)| e.is::<std::io::Error>();
            assert!(error.chain().any(is_io), "{error:#}");
        }
        assert_eq!(times.load(Ordering::SeqCst), 1);
        // It is not kept that it went wrong.
        for (one, _) in futures_util::future::join_all((0..5).map(|_| ask(false))).await {
            assert_eq!(*one.unwrap(), 7);
        }
        assert_eq!(times.load(Ordering::SeqCst), 2);
        whole(&kept);
    }

    #[tokio::test]
    async fn who_reads_it_and_goes_away_leaves_it_to_the_next() {
        let kept = Kept::<u32>::new(3, LONG);
        let now = Some(Instant::now());
        {
            let mut never = std::pin::pin!(kept.get("a", now, std::future::pending));
            assert!(futures_util::poll!(&mut never).is_pending());
            let waits = kept.get("a", now, || async { Ok(2) });
            let mut waits = std::pin::pin!(waits);
            assert!(futures_util::poll!(&mut waits).is_pending());
            assert!(
                futures_util::poll!(std::pin::pin!(kept.get("b", now, std::future::pending)))
                    .is_pending()
            );
        }
        whole(&kept);
        assert_eq!(get(&kept, "a", 3).await, 3);
    }

    #[tokio::test]
    async fn what_was_read_before_it_was_forgotten_is_not_kept() {
        let kept = Kept::<u32>::new(3, LONG);
        let before = Instant::now();
        let (now, goes_on) = tokio::sync::oneshot::channel::<()>();
        let goes_on = Mutex::new(Some(goes_on));
        let old = kept.get("a", Some(before), || {
            let goes_on = lock(&goes_on).take();
            async move {
                goes_on.unwrap().await.unwrap();
                Ok(1)
            }
        });
        let mut old = std::pin::pin!(old);
        assert!(futures_util::poll!(&mut old).is_pending());
        kept.forget("a");
        // Who sees the database as it was before reads for himself.
        assert_eq!(
            *kept
                .get("a", Some(before), || async { Ok(1) })
                .await
                .0
                .unwrap(),
            1
        );
        assert!(!has(&kept, "a"));
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(get(&kept, "a", 2).await, 2);
        now.send(()).unwrap();
        assert_eq!(*old.await.0.unwrap(), 1);
        assert_eq!(get(&kept, "a", 3).await, 2);
        whole(&kept);
    }
}
