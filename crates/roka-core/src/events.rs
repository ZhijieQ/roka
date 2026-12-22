//! Tells that something has changed, so that whoever looks at it looks again: never what has changed. It is told once the change
//! is committed, gathered for a moment, and by each instance for all that it did: a NOTIFY within the transactions themselves
//! would have each of them wait for the one before it to be committed. What an instance was still to tell when it was killed is
//! lost: what others keep in memory is read anew after a while all the same ([`crate::OLDEST`]).

use std::{
    collections::BTreeSet,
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

/// Nobody sees the difference.
const GATHERED: Duration = Duration::from_millis(100);
/// How long it waits where the database cannot be told.
const AGAIN: Duration = Duration::from_secs(1);
/// More than this at once are not told one by one: whoever looks at anything looks again.
const MOST: usize = 2000;
/// PostgreSQL takes less than 8000 bytes in one.
const LONGEST: usize = 7000;

/// What can change: all of a kind (`order`), or one of them (`order/<id>`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Topic(String);

impl Topic {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }
    pub fn of(kind: &str, id: Uuid) -> Self {
        Self(format!("{kind}/{id}"))
    }
    pub fn as_str(&self) -> &str {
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
            Self::Changed(topics) => !topics.is_disjoint(watched),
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
    /// What the other instances tell reaches this one.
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
        let _ = self.0.heard.send(said); // nobody may be listening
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

    /// Tells what is gathered now: what is left of it as the program stops, too. What could not be told stays gathered.
    pub async fn tell_gathered(&self, pool: &Pool) -> Result<()> {
        let all = std::mem::take(&mut *self.gathered());
        // Told while others were waited for, it is gone already. Nothing is no word, which every instance would take for
        // "anything may have changed".
        if all.is_empty() {
            return Ok(());
        }
        let sent = send(pool, &all).await;
        if sent.is_err() {
            self.gathered().extend(all);
        }
        sent
    }
}

async fn send(pool: &Pool, all: &BTreeSet<Topic>) -> Result<()> {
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
    // Not counted among the trips of requests: it is the background's, a tenth of a second after them.
    let db = pool.get().await.map_err(roka_database::Error::from)?;
    for word in words {
        db.execute("SELECT pg_notify($1, $2)", &[&CHANNEL, &word])
            .await?;
    }
    Ok(())
}
