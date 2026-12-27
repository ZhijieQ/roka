use std::{
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use redis::{
    AsyncConnectionConfig, Client, FromRedisValue, RedisResult, Script, ScriptInvocation,
    aio::MultiplexedConnection,
};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{sync::Notify, task::JoinSet, time::timeout};
use uuid::Uuid;

/// A service that keeps values for every program, and speaks as Redis does: Redis, Valkey and others. It is asked within a
/// tenth of a second or left alone: without it everything is read from the database, as if nothing were kept.
#[derive(Clone, Default)]
pub struct Shared(Option<Arc<Service>>);

struct Service {
    line: Arc<Line>,
    /// Before every key: whose they are, so that systems on one service do not meet.
    whose: String,
    /// Connects, and connects anew; it ends with the service.
    _connects: JoinSet<()>,
}

/// The connection, while there is one. Who asks never makes it: it is made beside the requests.
#[derive(Default)]
struct Line {
    open: Mutex<Option<MultiplexedConnection>>,
    broken: Notify,
}

const WITHIN: Duration = Duration::from_millis(100);
/// How long one attempt to connect may take: nobody but the start of the program waits for it.
const CONNECTS: Duration = Duration::from_secs(1);
const AWAY: Duration = Duration::from_secs(1);

impl Shared {
    /// At an address such as `redis://:password@cache:6379/0`, with TLS `rediss://`; none: there is none. Each deployment has one,
    /// or a numbered database in it, to itself. It need not be there yet: it is tried once, for a second at most, and then again
    /// and again beside the requests.
    /// `whose` comes before every key: the systems that share a service each have their own (the name of the database does).
    pub async fn open(url: Option<&str>, whose: &str) -> anyhow::Result<Self> {
        let Some(url) = url else {
            return Ok(Self::default());
        };
        // An error says only that it has been set before, to the same.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        // The address holds a password: the error must not show it.
        let client = Client::open(url)
            .map_err(|_| anyhow::anyhow!("cache: not an address such as redis://cache:6379"))?;
        let line = Arc::new(Line::default());
        let there = line.connect(&client).await;
        let mut connects = JoinSet::new();
        connects.spawn(line.clone().stay_connected(client, there));
        Ok(Self(Some(Arc::new(Service {
            line,
            whose: whose.to_owned(),
            _connects: connects,
        }))))
    }
}

fn silent(error: &dyn std::fmt::Display) {
    tracing::warn!(%error, "the cache beside the programs does not answer");
}

impl Line {
    fn open(&self) -> MutexGuard<'_, Option<MultiplexedConnection>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn connect(&self, client: &Client) -> RedisResult<()> {
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(CONNECTS))
            .set_response_timeout(Some(WITHIN));
        let made = client.get_multiplexed_async_connection_with_config(&config);
        let made = made.await?;
        *self.open() = Some(made);
        Ok(())
    }

    /// Says once that it is not there, however often it is tried.
    async fn stay_connected(self: Arc<Self>, client: Client, first: RedisResult<()>) {
        if let Err(error) = &first {
            silent(error);
        }
        let mut there = first.is_ok();
        loop {
            if there {
                self.broken.notified().await;
            }
            tokio::time::sleep(AWAY).await;
            there = self.connect(&client).await.is_ok();
        }
    }
}

impl Service {
    /// What it answers; none when it does not.
    async fn ask<T: FromRedisValue>(&self, what: &ScriptInvocation<'_>) -> Option<T> {
        let mut connection = self.line.open().clone()?;
        let error = match timeout(WITHIN, what.invoke_async(&mut connection)).await {
            Ok(Ok(answer)) => return Some(answer),
            Ok(Err(error)) => error.to_string(),
            Err(late) => late.to_string(),
        };
        if self.line.open().take().is_some() {
            silent(&error);
            self.line.broken.notify_one();
        }
        None
    }
}

/// Finds a value, or leaves the mark of who is going to load it. KEYS: the value, the age of the cache. ARGV: the mark, how long
/// it stands. A cache has an age: all in it that was kept in another is no longer there. One whose age was thrown out begins a
/// new one, so that nothing of before comes back.
static FIND: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
local age = redis.call('GET', KEYS[2])
if not age then
  age = ARGV[1]
  redis.call('SET', KEYS[2], age)
end
local kept = redis.call('HMGET', KEYS[1], 'age', 'value')
if kept[1] == age and kept[2] then return kept[2] end
redis.call('DEL', KEYS[1])
redis.call('HSET', KEYS[1], 'age', age, 'mark', ARGV[1])
redis.call('PEXPIRE', KEYS[1], ARGV[2])
return false",
    )
});

/// Keeps what was loaded, if the mark still stands: forgotten meanwhile, what was loaded may be what was before. ARGV: the mark,
/// the value, how long it is kept.
static KEEP: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"
local there = redis.call('HMGET', KEYS[1], 'age', 'mark')
if there[2] ~= ARGV[1] or there[1] ~= redis.call('GET', KEYS[2]) then return 0 end
redis.call('HDEL', KEYS[1], 'mark')
redis.call('HSET', KEYS[1], 'value', ARGV[2])
redis.call('PEXPIRE', KEYS[1], ARGV[3])
return 1",
    )
});

/// Forgets a value, and with it the marks of those who are loading it.
static FORGET: LazyLock<Script> =
    LazyLock::new(|| Script::new("return redis.call('DEL', KEYS[1])"));

/// Forgets all of a cache: a new age begins.
static ANEW: LazyLock<Script> =
    LazyLock::new(|| Script::new("redis.call('SET', KEYS[1], ARGV[1]) return 1"));

/// How long who loads a value may take and still have it kept.
const LOADS: Duration = Duration::from_secs(30);

/// The part of one cache that is in the service.
pub(crate) struct Far<V> {
    service: Arc<Service>,
    name: &'static str,
    keeps: Duration,
    /// Something could not be forgotten there: all of it is, before anything is taken from there again.
    owed: AtomicBool,
    read: fn(&[u8]) -> Option<V>,
    write: fn(&V) -> Option<Vec<u8>>,
}

pub(crate) enum Found<V> {
    Kept(V),
    /// With the mark under which it may be kept once it is loaded.
    Not(String),
    Away,
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

impl<V> Far<V> {
    pub(crate) fn new(service: &Shared, name: &'static str, keeps: Duration) -> Option<Self>
    where
        V: Serialize + DeserializeOwned,
    {
        Some(Self {
            service: service.0.clone()?,
            name,
            keeps,
            owed: AtomicBool::new(false),
            // What another version of the program wrote in another shape cannot be read, and goes.
            read: |bytes| serde_json::from_slice(bytes).ok(),
            write: |value| serde_json::to_vec(value).ok(),
        })
    }

    fn at(&self, key: &str) -> String {
        format!("{}/{}:{key}", self.service.whose, self.name)
    }
    /// No key is called so: those have a colon after the name.
    fn age(&self) -> String {
        format!("{}/{}/age", self.service.whose, self.name)
    }

    pub(crate) async fn find(&self, key: &str) -> Found<V> {
        if self.owed.load(Ordering::SeqCst) && !self.anew().await {
            return Found::Away;
        }
        let mark = Uuid::new_v4().to_string();
        let mut ask = FIND.key(self.at(key));
        ask.key(self.age()).arg(&mark).arg(millis(LOADS));
        let found: Option<Option<Vec<u8>>> = self.service.ask(&ask).await;
        match found {
            None => Found::Away,
            Some(None) => Found::Not(mark),
            Some(Some(bytes)) => match (self.read)(&bytes) {
                Some(value) => Found::Kept(value),
                None => {
                    self.forget(key).await;
                    Found::Away
                }
            },
        }
    }

    pub(crate) async fn keep(&self, key: &str, mark: &str, value: &V) {
        let Some(bytes) = (self.write)(value) else {
            return;
        };
        let mut ask = KEEP.key(self.at(key));
        ask.key(self.age())
            .arg(mark)
            .arg(bytes)
            .arg(millis(self.keeps));
        let _: Option<u8> = self.service.ask(&ask).await;
    }

    /// Forgets a key; an empty one, all of it.
    pub(crate) async fn forget(&self, key: &str) {
        if key.is_empty() {
            self.anew().await;
            return;
        }
        let forgot: Option<u8> = self.service.ask(&FORGET.key(self.at(key))).await;
        if forgot.is_none() {
            self.owed.store(true, Ordering::SeqCst);
        }
    }

    async fn anew(&self) -> bool {
        // Put back if it fails; what comes to be owed meanwhile stays so.
        self.owed.store(false, Ordering::SeqCst);
        let mut ask = ANEW.key(self.age());
        ask.arg(Uuid::new_v4().to_string());
        let begun: Option<u8> = self.service.ask(&ask).await;
        if begun.is_none() {
            self.owed.store(true, Ordering::SeqCst);
        }
        begun.is_some()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test stops where it is wrong")]
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
    };

    use super::*;

    async fn there() -> (TcpListener, String) {
        let there = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}", there.local_addr().unwrap());
        (there, url)
    }

    /// It answers every question of a connection until it is told to end, as the service does what a connection begins with.
    async fn answers(there: &TcpListener) -> TcpStream {
        let (mut one, _) = there.accept().await.unwrap();
        let mut asked = [0; 1024];
        let read = one.read(&mut asked).await.unwrap();
        let asked = String::from_utf8_lossy(&asked[..read]);
        let commands = asked.lines().filter(|line| line.starts_with('*')).count();
        one.write_all("+OK\r\n".repeat(commands).as_bytes())
            .await
            .unwrap();
        one
    }

    #[tokio::test]
    async fn who_asks_never_connects_it_is_done_beside_him_late_and_after_a_break_too() {
        let (there, url) = there().await;
        // It closes on whoever comes first: not up yet.
        let (shared, ()) = tokio::join!(Shared::open(Some(&url), "test"), async {
            drop(there.accept().await.unwrap());
        });
        let far = Far::<u32>::new(&shared.unwrap(), "test", LOADS).unwrap();
        assert!(matches!(far.find("one").await, Found::Away));
        let first = answers(&there).await;
        while far.service.line.open().is_none() {
            tokio::task::yield_now().await;
        }
        drop(first);
        assert!(matches!(far.find("one").await, Found::Away));
        answers(&there).await;
    }

    #[tokio::test]
    async fn one_that_has_become_slow_is_waited_for_a_tenth_of_a_second_in_all() {
        let (there, url) = there().await;
        let (shared, mut one) = tokio::join!(Shared::open(Some(&url), "test"), answers(&there));
        let far = Far::<u32>::new(&shared.unwrap(), "test", LOADS).unwrap();
        tokio::time::pause();
        // Each answer is in time, but it has not the script yet, which takes two more.
        tokio::spawn(async move {
            while one.read(&mut [0; 1024]).await.is_ok_and(|read| read > 0) {
                tokio::time::sleep(WITHIN * 4 / 5).await;
                one.write_all(b"-NOSCRIPT not yet\r\n").await.unwrap();
            }
        });
        let begun = tokio::time::Instant::now();
        assert!(matches!(far.find("one").await, Found::Away));
        let waited = begun.elapsed();
        assert!(waited <= WITHIN + Duration::from_millis(5), "{waited:?}");
        // Left alone from then on, until it is connected anew.
        assert!(matches!(far.find("one").await, Found::Away));
        assert_eq!(begun.elapsed(), waited);
    }
}
