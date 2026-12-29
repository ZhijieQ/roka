//! Values read too often from the database, kept in each instance: the same key asked for at once is read once and the others wait
//! for it; changed, it is forgotten here at once and, once the change is committed, in every instance. It is not for what decides
//! (may he, the price, the stock): that is read from the database as it is now, and so is who may see what.
//!
//! What is too much for the memory of one instance, or too dear for each to read by itself, is kept in a service beside them as
//! well (APP_CACHE_URL, one that speaks as Redis does).

mod kept;
#[cfg(feature = "redis")]
mod shared;
#[cfg(not(feature = "redis"))]
#[path = "alone.rs"]
mod shared;

pub use shared::Shared;

use std::{
    any::{Any, TypeId},
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use futures_util::future::{BoxFuture, join_all};
use opentelemetry::{KeyValue, global, metrics::Counter};
use roka_core::{OLDEST, Reader, Result, Said, Topic, Tx};
use serde::{Serialize, de::DeserializeOwned};
use shared::{Far, Found};

static HITS: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.cache.hits")
        .with_unit("{value}")
        .with_description("values found kept, by cache")
        .build()
});
static MISSES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.cache.misses")
        .with_unit("{value}")
        .with_description("values read, by cache")
        .build()
});

/// One kind of values kept, by key: `struct PublishedCount; impl Cached for PublishedCount { … }`.
pub trait Cached: Send + Sync + 'static {
    type Value: Clone + Serialize + DeserializeOwned + Send + Sync + 'static;
    /// The same in every instance; told to the others when something is to be forgotten.
    const NAME: &'static str;
    /// So many at most; the least used go first.
    const MOST: usize = 10_000;
    /// Kept in the service beside the instances as well, for so long at most: should a word be lost, what is there is no older.
    const SHARED_FOR: Option<Duration> = None;
}

/// All the caches of a system: each is made when it is first asked for.
#[derive(Default)]
pub struct Caches {
    service: Shared,
    made: Mutex<HashMap<TypeId, Made>>,
}

/// One that was made, as it is asked for and as it is told what to forget.
struct Made {
    asked: Arc<dyn Any + Send + Sync>,
    told: Arc<dyn Told>,
}

impl Caches {
    pub fn new(service: Shared) -> Self {
        Self {
            service,
            made: Mutex::default(),
        }
    }

    fn made(&self) -> MutexGuard<'_, HashMap<TypeId, Made>> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of<C: Cached>(&self) -> Arc<ValuesOf<C>> {
        let mut made = self.made();
        let one = made.entry(TypeId::of::<C>()).or_insert_with(|| {
            let kept = Arc::new(ValuesOf::<C>::new(&self.service));
            Made {
                asked: kept.clone(),
                told: kept,
            }
        });
        one.asked
            .clone()
            .downcast()
            .unwrap_or_else(|_| Arc::new(ValuesOf::new(&self.service)))
    }

    /// Forgets what any instance says is to be forgotten, and all of it when something may have been missed. Whoever is told of
    /// the same change is told after this: what he then reads is as it is now.
    pub async fn hear(&self, said: &Said) {
        let all: Vec<_> = self.made().values().map(|one| one.told.clone()).collect();
        join_all(all.iter().map(|one| one.hear(said))).await;
    }
}

trait Told: Send + Sync {
    fn hear<'a>(&'a self, said: &'a Said) -> BoxFuture<'a, ()>;
}

impl<C: Cached> Told for ValuesOf<C> {
    fn hear<'a>(&'a self, said: &'a Said) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            match said {
                Said::Anything => self.let_go("").await,
                Said::Changed(topics) => {
                    let begins = topic(C::NAME, "");
                    for one in topics.iter() {
                        if let Some(key) = one.as_str().strip_prefix(begins.as_str()) {
                            self.let_go(key).await;
                        }
                    }
                }
            }
        })
    }
}

/// The values of one kind.
struct ValuesOf<C: Cached> {
    kept: kept::Kept<C::Value>,
    far: Option<Far<C::Value>>,
}

impl<C: Cached> ValuesOf<C> {
    fn new(service: &Shared) -> Self {
        // No older than this whatever becomes of a word: an instance killed right after a commit tells nobody.
        let oldest = C::SHARED_FOR.map_or(OLDEST, |keeps| keeps.min(OLDEST));
        Self {
            kept: kept::Kept::new(C::MOST, oldest),
            far: C::SHARED_FOR.and_then(|keeps| Far::new(service, C::NAME, keeps)),
        }
    }

    async fn let_go(&self, key: &str) {
        self.kept.forget(key);
        if let Some(far) = &self.far {
            far.forget(key).await;
            // What was fetched from there meanwhile may be what was before.
            self.kept.forget(key);
        }
    }

    /// What the service has of a key, else as read, which the service then has too.
    async fn fetch<F, Fut>(&self, key: &str, read: &F) -> Result<C::Value>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<C::Value>>,
    {
        let Some(far) = &self.far else {
            return read().await;
        };
        match far.find(key).await {
            Found::Kept(value) => Ok(value),
            Found::Away => read().await,
            Found::Not(lease) => {
                let value = read().await?;
                far.keep(key, &lease, &value).await;
                Ok(value)
            }
        }
    }

    /// `from`: since when the database is as who asks sees it ([`Reader::sees_from`]).
    async fn get<F, Fut>(&self, key: &str, from: Option<Instant>, read: F) -> Result<C::Value>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<C::Value>>,
    {
        let fetch = || self.fetch(key, &read);
        let (value, was_kept) = self.kept.get(key, from, fetch).await;
        let name = [KeyValue::new("cache", C::NAME)];
        if was_kept { &HITS } else { &MISSES }.add(1, &name);
        value.map(Arc::unwrap_or_clone)
    }
}

/// The topic by which instances tell each other what to forget: of one key, or all of a cache.
fn topic(name: &str, key: &str) -> Topic {
    Topic::new(format!("cache.{name}/{key}"))
}

/// A key by what it is told as, which it is kept under: any text may be one.
fn key_of(key: &str) -> Cow<'_, str> {
    Topic::part(key)
}

pub trait Cache {
    /// The value of a key: kept, or read once for all who ask for it at once.
    fn cached<C: Cached, F, Fut>(
        &self,
        key: &str,
        read: F,
    ) -> impl Future<Output = Result<C::Value>> + Send
    where
        F: Fn() -> Fut + Send + Sync,
        Fut: Future<Output = Result<C::Value>> + Send;
}

impl Cache for Reader {
    async fn cached<C: Cached, F, Fut>(&self, key: &str, read: F) -> Result<C::Value>
    where
        F: Fn() -> Fut + Send + Sync,
        Fut: Future<Output = Result<C::Value>> + Send,
    {
        // Changed in this very transaction, and said to be forgotten: what is kept is what was before.
        if self.has_changed(|| topic(C::NAME, key)) || self.has_changed(|| topic(C::NAME, "")) {
            return read().await;
        }
        let caches: Arc<Caches> = self.shared()?;
        let values = caches.of::<C>();
        values.get(&key_of(key), self.sees_from(), read).await
    }
}

pub trait Forget {
    /// Says, with what changes what a key is, that every instance forgets it once that is committed; an empty key, all of it.
    /// Whoever changed it finds it forgotten here and in the service beside the instances; the others hear of it a moment later.
    fn forget<C: Cached>(&self, key: &str) -> Result<()>;
}

impl Forget for Tx {
    fn forget<C: Cached>(&self, key: &str) -> Result<()> {
        let caches: Arc<Caches> = self.shared()?;
        let kept = caches.of::<C>();
        self.changed(topic(C::NAME, key));
        let key = key_of(key).into_owned();
        self.after_commit_waiting(move || async move { kept.let_go(&key).await });
        Ok(())
    }
}
