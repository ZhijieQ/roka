//! Values read too often from the database, kept in each instance: the same key asked for at once is read once and the others wait
//! for it; changed, it is forgotten here at once and, once the change is committed, in every instance. It is not for what decides
//! (may he, the price, the stock): that is read from the database as it is now, and so is who may see what.
//!
//! What is too much for the memory of one instance, or too dear for each to read by itself, is kept in a service beside them as
//! well (APP_CACHE_URL, one that speaks as Redis does).

mod shared;

pub use shared::Shared;

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    marker::PhantomData,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::future::{BoxFuture, join_all};
use opentelemetry::{KeyValue, global, metrics::Counter};
use roka_core::{Error, OLDEST, Reader, Result, Said, Topic, Tx};
use serde::{Serialize, de::DeserializeOwned};
use shared::{Far, Found};

static HITS: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.cache.hits")
        .with_description("values found kept, by cache")
        .build()
});
static MISSES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.cache.misses")
        .with_description("values read, by cache")
        .build()
});

/// One kind of values kept, by key: `struct PublishedCount; impl Cached for PublishedCount { … }`.
pub trait Cached: Send + Sync + 'static {
    type Value: Clone + Serialize + DeserializeOwned + Send + Sync + 'static;
    /// The same in every instance; told to the others when something is to be forgotten.
    const NAME: &'static str;
    /// So many at most; the least used go first.
    const MOST: u64 = 10_000;
    /// Kept in the service beside the instances as well, for so long at most: should a word be lost, what is there is no older.
    const SHARED_FOR: Option<Duration> = None;
}

/// All the caches of a system: each is made when it is first asked for.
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

    fn of<C: Cached>(&self) -> Arc<Kept<C>> {
        let mut made = self.made();
        let one = made.entry(TypeId::of::<C>()).or_insert_with(|| {
            let kept = Arc::new(Kept::<C>::new(&self.service));
            Made {
                asked: kept.clone(),
                told: kept,
            }
        });
        one.asked
            .clone()
            .downcast()
            .unwrap_or_else(|_| Arc::new(Kept::new(&self.service)))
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

impl<C: Cached> Told for Kept<C> {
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
struct Kept<C: Cached> {
    kept: moka::future::Cache<String, (u64, C::Value)>,
    /// Counts what was forgotten: a read that began before cannot keep what it read.
    era: AtomicU64,
    /// When something was forgotten last: who began to look at the database before sees what was before.
    forgot: Mutex<Option<Instant>>,
    far: Option<Far<C::Value>>,
    of: PhantomData<fn() -> C>,
}

impl<C: Cached> Kept<C> {
    fn new(service: &Shared) -> Self {
        // No older than this whatever becomes of a word: an instance killed right after a commit tells nobody.
        let oldest = C::SHARED_FOR.map_or(OLDEST, |keeps| keeps.min(OLDEST));
        let kept = moka::future::Cache::builder()
            .max_capacity(C::MOST)
            .time_to_live(oldest);
        Self {
            kept: kept.build(),
            era: AtomicU64::new(0),
            forgot: Mutex::default(),
            far: C::SHARED_FOR.and_then(|keeps| Far::new(service, C::NAME, keeps)),
            of: PhantomData,
        }
    }

    fn forgot(&self) -> MutexGuard<'_, Option<Instant>> {
        self.forgot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn let_go(&self, key: &str) {
        *self.forgot() = Some(Instant::now());
        self.era.fetch_add(1, Ordering::SeqCst);
        self.let_go_here(key).await;
        if let Some(far) = &self.far {
            far.forget(key).await;
            // What was fetched from there meanwhile may be what was before.
            self.era.fetch_add(1, Ordering::SeqCst);
            self.let_go_here(key).await;
        }
    }

    async fn let_go_here(&self, key: &str) {
        if key.is_empty() {
            self.kept.invalidate_all();
        } else {
            self.kept.invalidate(key).await;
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
        let name = [KeyValue::new("cache", C::NAME)];
        if let Some((_, kept)) = self.kept.get(key).await {
            HITS.add(1, &name);
            return Ok(kept);
        }
        MISSES.add(1, &name);
        let forgot = *self.forgot();
        if !from.is_some_and(|from| forgot.is_none_or(|forgot| from > forgot)) {
            // What he reads may be what was before: it is for him alone.
            return read().await;
        }
        loop {
            let era = self.era.load(Ordering::SeqCst);
            let load = async {
                self.fetch(key, &read)
                    .await
                    .map(|value| (era, value))
                    .map_err(|error| match error.refusal() {
                        Some(no) => Ok(no.clone()),
                        None => Err(error.to_string()),
                    })
            };
            let (began, value) =
                self.kept
                    .try_get_with(key.to_owned(), load)
                    .await
                    .map_err(|why| match &*why {
                        Ok(no) => Error::from(no.clone()),
                        Err(why) => Error::from(anyhow::anyhow!("cache {}: {why}", C::NAME)),
                    })?;
            if self.era.load(Ordering::SeqCst) != began {
                // Something was forgotten while it was read: what it read may be what was before.
                self.kept.invalidate(key).await;
            }
            if began >= era {
                return Ok(value);
            }
        }
    }
}

/// The topic by which instances tell each other what to forget: of one key, or all of a cache.
fn topic(name: &str, key: &str) -> Topic {
    Topic::new(format!("cache.{name}/{key}"))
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
        let caches: Arc<Caches> = self.shared()?;
        caches.of::<C>().get(key, self.sees_from(), read).await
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
        let key = key.to_owned();
        self.changed(topic(C::NAME, &key));
        self.after_commit_waiting(move || async move { kept.let_go(&key).await });
        Ok(())
    }
}
