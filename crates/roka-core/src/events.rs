use std::{
    borrow::{Borrow, Cow},
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use roka_database::Pool;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};
use uuid::Uuid;

use crate::Result;

/// The channel of PostgreSQL it goes by.
pub const CHANNEL: &str = "roka_changed";

const GATHERED: Duration = Duration::from_millis(100);
const AGAIN: Duration = Duration::from_secs(1);
const MOST: usize = 2000;
const LONGEST: usize = 7000;

const LONGEST_PART: usize = 300;

/// What can change: all of a kind (`order`), or one of them (`order/<id>`); and as it is told, each of them (`order/`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String")]
pub struct Topic(String);

impl From<String> for Topic {
    fn from(name: String) -> Self {
        Self::new(name)
    }
}

impl Topic {
    /// Any name will do, in two parts at the first `/` where it has one: each as [`Topic::part`] has it.
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        if let Some((kind, which)) = name.split_once('/') {
            let (kind, which) = (Self::part(kind), Self::part(which));
            if matches!((&kind, &which), (Cow::Owned(_), _) | (_, Cow::Owned(_))) {
                return Self(format!("{kind}/{which}"));
            }
        } else if let Cow::Owned(part) = Self::part(&name) {
            return Self(part);
        }
        Self(name)
    }
    /// A part of a name as it can be told: one that is too long, or holds what cannot be told, goes by what is worked out of it,
    /// the same in every instance. Two that came out alike would only have somebody look again for nothing.
    pub fn part(name: &str) -> Cow<'_, str> {
        if name.len() <= LONGEST_PART && !name.contains(char::is_control) {
            return Cow::Borrowed(name);
        }
        let out = name
            .bytes()
            .fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |h: u128, b| {
                (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
            });
        Cow::Owned(format!("~{out:032x}"))
    }
    pub fn of(kind: &str, id: Uuid) -> Self {
        Self(format!("{kind}/{id}"))
    }
    /// Each of a kind: some are another, of which it is not said which they are.
    pub fn all_of(kind: &str) -> Self {
        Self(format!("{kind}/"))
    }
    /// What one of a kind named by this field until now, and does not any more: whoever is found by it was another.
    pub fn named_before(kind: &str, field: &str, id: Uuid) -> Self {
        Self(format!("{kind}.{field}/{id}"))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn kind(&self) -> Option<&str> {
        self.0.find('/').map(|at| &self.0[..=at])
    }
}
impl Borrow<str> for Topic {
    fn borrow(&self) -> &str {
        &self.0
    }
}
impl From<&str> for Topic {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

/// What is heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Changed(Arc<BTreeSet<Topic>>),
    /// Anything may have: something was not heard, or it was too much to tell.
    Anything,
}

impl Said {
    /// What came by the channel. Empty words say that listening has begun: what was told before was not heard.
    pub fn of(words: &str) -> Self {
        if words.is_empty() {
            Self::Anything
        } else {
            Self::Changed(Arc::new(words.split('\n').map(Topic::new).collect()))
        }
    }

    pub fn is_about(&self, watched: &BTreeSet<Topic>) -> bool {
        match self {
            Self::Changed(topics) => {
                let whole = |one: &Topic| one.kind().is_some_and(|kind| topics.contains(kind));
                !topics.is_disjoint(watched) || watched.iter().any(whole)
            }
            Self::Anything => true,
        }
    }
}

/// Where changes are told and heard.
#[derive(Clone)]
pub struct Events(Arc<Inner>);

struct Inner {
    gathered: Mutex<BTreeSet<Topic>>,
    some: Notify,
    heard: broadcast::Sender<Said>,
    hears: AtomicBool,
}

impl Default for Events {
    fn default() -> Self {
        Self(Arc::new(Inner {
            gathered: Mutex::default(),
            some: Notify::new(),
            heard: broadcast::Sender::new(1024),
            hears: AtomicBool::new(false),
        }))
    }
}

impl Events {
    fn gathered(&self) -> MutexGuard<'_, BTreeSet<Topic>> {
        self.0
            .gathered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells every instance, this one too. Only for what is committed.
    pub fn tell(&self, topics: impl IntoIterator<Item = Topic>) {
        let mut all = self.gathered();
        all.extend(topics);
        if !all.is_empty() {
            self.0.some.notify_one();
        }
    }

    /// All that is heard from now on.
    pub fn listen(&self) -> broadcast::Receiver<Said> {
        self.0.heard.subscribe()
    }

    /// Passes on what was heard: once what this instance keeps in memory has been seen to.
    pub fn hear(&self, said: Said) {
        if said == Said::Anything {
            self.0.hears.store(true, Ordering::Release);
        }
        let _ = self.0.heard.send(said);
    }

    /// The connection it listened on is lost: what is told from now on is not heard, until it listens again.
    pub fn deaf(&self) {
        self.0.hears.store(false, Ordering::Release);
    }

    /// Whether what other instances tell is heard: where it is not, this one may go on with what they changed.
    pub fn hears(&self) -> bool {
        self.0.hears.load(Ordering::Acquire)
    }

    /// Passes on what is gathered, as long as the program runs. What cannot be told now is told a moment later: who does not hear
    /// it goes on with what was before.
    pub async fn run(&self, pool: &Pool) {
        loop {
            self.0.some.notified().await;
            tokio::time::sleep(GATHERED).await;
            if let Err(error) = self.tell_gathered(pool).await {
                tracing::warn!(%error, "what has changed cannot be told; again in a second");
                tokio::time::sleep(AGAIN).await;
                self.0.some.notify_one();
            }
        }
    }

    /// Tells what is gathered now: what is left of it as the program stops, too. What could not be told stays gathered, also where
    /// this is given up half way.
    pub async fn tell_gathered(&self, pool: &Pool) -> Result<()> {
        let mut telling = Telling {
            events: self,
            all: std::mem::take(&mut *self.gathered()),
        };
        if telling.all.is_empty() {
            return Ok(());
        }
        telling.all = told(std::mem::take(&mut telling.all));
        match send(pool, words(&telling.all)).await {
            Err(error) if !error.is_database_away() => {
                tracing::error!(%error, "what has changed cannot be told: all is said to have");
                send(pool, vec![String::new()]).await?;
            }
            sent => sent?,
        }
        telling.all.clear();
        Ok(())
    }
}

struct Telling<'a> {
    events: &'a Events,
    all: BTreeSet<Topic>,
}
impl Drop for Telling<'_> {
    fn drop(&mut self) {
        self.events.gathered().append(&mut self.all);
    }
}

fn told(mut all: BTreeSet<Topic>) -> BTreeSet<Topic> {
    if all.len() <= MOST {
        return all;
    }
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for kind in all.iter().filter_map(Topic::kind) {
        *kinds.entry(kind).or_default() += 1;
    }
    let mut kinds: Vec<_> = kinds.into_iter().map(|(k, n)| (k.to_owned(), n)).collect();
    kinds.sort_by_key(|(_, many)| Reverse(*many));
    for (kind, _) in kinds {
        if all.len() <= MOST {
            break;
        }
        all.retain(|one| one.kind() != Some(&kind));
        all.insert(Topic(kind));
    }
    all
}

fn words(all: &BTreeSet<Topic>) -> Vec<String> {
    let mut words = vec![String::new()];
    if all.len() <= MOST {
        for Topic(topic) in all {
            let last = words.last_mut().filter(|w| w.len() + topic.len() < LONGEST);
            match last {
                Some(last) if last.is_empty() => last.push_str(topic),
                Some(last) => {
                    last.push('\n');
                    last.push_str(topic);
                }
                None => words.push(topic.clone()),
            }
        }
    }
    words
}

async fn send(pool: &Pool, words: Vec<String>) -> Result<()> {
    let db = pool.get().await?;
    let sql = "SELECT pg_notify($1, word) FROM unnest($2::text[]) word";
    db.execute(sql, &[&CHANNEL, &words]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_name_can_be_told_and_is_heard_as_the_same() {
        let long = "x".repeat(9000);
        for name in [
            "order",
            "cache.a/b",
            "two\nlines",
            "a\0b",
            "cache.a/b\0/c",
            &long,
        ] {
            let topic = Topic::new(name);
            let word = words(&BTreeSet::from([topic.clone()])).concat();
            assert!(word.len() < LONGEST && !word.contains('\0'), "{word}");
            assert_eq!(Said::of(&word), Said::Changed(Arc::new([topic].into())));
        }
        assert_ne!(Topic::new("a\0b"), Topic::new("a\0c"));
    }
    #[test]
    fn of_too_many_only_their_kind_is_told_and_nobody_else_hears() {
        let many = |kind: &str, n: usize| -> BTreeSet<Topic> {
            let ids = (0..n).map(|_| Topic::of(kind, Uuid::new_v4()));
            ids.chain([Topic::new(kind)]).collect()
        };
        let mut all = many("row", 30_000);
        let one = all.iter().next_back().cloned().unwrap();
        all.append(&mut many("order", 3));
        let all = told(all);
        assert_eq!(all.len(), 2 + 4);
        let said: Vec<Said> = words(&all).iter().map(|word| Said::of(word)).collect();
        let hears = |watched: Topic| {
            let watched = BTreeSet::from([watched]);
            said.iter().any(|said| said.is_about(&watched))
        };
        assert!(hears(one) && hears(Topic::new("row")) && hears(Topic::new("order")));
        assert!(!hears(Topic::of("order", Uuid::new_v4())) && !hears(Topic::new("rows")));
        assert!(!hears(Topic::new("rows/1")));
    }
}
