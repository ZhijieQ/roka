use std::{
    collections::HashMap,
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
    time::timeout,
};
use tokio_postgres::{Client, Config, Row, Statement, types::ToSql};

use crate::{
    Error,
    measure::{Named, Whose},
    tls::Tls,
};

const KEPT: usize = 500;
const RESTS: Duration = Duration::from_mins(10);

/// Connections that are lent out: no more at once than it was made for. It is one, however often it is cloned.
#[derive(Clone)]
pub struct Pool(Arc<Connections>);

struct Connections {
    config: Config,
    tls: Tls,
    whose: Whose,
    wait: Duration,
    most: usize,
    places: Arc<Semaphore>,
    idle: Mutex<Vec<(Instant, Arc<Db>)>>,
    rests: Mutex<Duration>,
    waiting: AtomicUsize,
}

/// How the connections of a pool stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub most: usize,
    pub used: usize,
    pub idle: usize,
    pub waiting: usize,
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.status().fmt(f)
    }
}

struct Counted<'a>(&'a AtomicUsize);
impl<'a> Counted<'a> {
    fn on(it: &'a AtomicUsize) -> Self {
        it.fetch_add(1, Ordering::AcqRel);
        Self(it)
    }
}
impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Pool {
    pub(crate) fn new(config: Config, tls: Tls, whose: Whose, most: usize, wait: Duration) -> Self {
        Self(Arc::new(Connections {
            config,
            tls,
            whose,
            wait,
            most,
            places: Arc::new(Semaphore::new(most)),
            idle: Mutex::default(),
            rests: Mutex::new(RESTS),
            waiting: AtomicUsize::new(0),
        }))
    }

    pub fn status(&self) -> Status {
        let all = &self.0;
        Status {
            most: all.most,
            used: all.most - all.places.available_permits().min(all.most),
            idle: self
                .idle()
                .iter()
                .filter(|(_, db)| !db.client.is_closed())
                .count(),
            waiting: all.waiting.load(Ordering::Acquire),
        }
    }

    /// A connection of one's own, until it is dropped: one that is idle, a new one, or, where all are lent out, the next that comes
    /// back, in the order they were asked for.
    pub async fn get(&self) -> Result<Connection, Error> {
        match self.at_once() {
            Some(there) => Ok(there),
            None => self.waited_for().await,
        }
    }

    /// Lends out no more, and lets go of all that are idle; of the others as they come back.
    pub fn close(&self) {
        self.0.places.close();
        self.idle().clear();
    }

    fn at_once(&self) -> Option<Connection> {
        let place = self.0.places.clone().try_acquire_owned().ok()?;
        self.idle_one().map(|db| self.lend(db, place))
    }

    fn waited_for(&self) -> BoxFuture<'_, Result<Connection, Error>> {
        Box::pin(async move {
            let all = &self.0;
            let place = {
                let _waits = Counted::on(&all.waiting);
                timeout(all.wait, all.places.clone().acquire_owned()).await
            };
            let place = place.map_err(|_| Error::Busy(all.most, all.wait))?;
            let place = place
                .map_err(|_| Error::Wrong("the program lets go of the database".to_owned()))?;
            if let Some(db) = self.idle_one() {
                return Ok(self.lend(db, place));
            }
            let made = timeout(all.wait, Db::open(&all.config, &all.tls, all.whose)).await;
            let made = made.map_err(|_| Error::Unreached(all.wait))?;
            Ok(self.lend(Arc::new(made.map_err(Error::Connect)?), place))
        })
    }

    fn lend(&self, db: Arc<Db>, place: OwnedSemaphorePermit) -> Connection {
        Connection {
            db,
            pool: self.clone(),
            place: Some(place),
            taken: false,
        }
    }

    fn idle_one(&self) -> Option<Arc<Db>> {
        let mut idle = self.idle();
        while let Some((_, db)) = idle.pop() {
            if !db.client.is_closed() {
                return Some(db);
            }
        }
        None
    }

    fn back(&self, db: Arc<Db>) {
        let mut idle = self.idle();
        if !self.0.places.is_closed() {
            idle.push((Instant::now(), db));
        }
        let rests = *self.rests();
        let old = idle.partition_point(|(since, _)| since.elapsed() >= rests);
        let old: Vec<_> = idle.drain(..old).collect();
        drop(idle);
        drop(old);
    }

    /// Another time than ten minutes after which one that nobody needs is closed.
    #[doc(hidden)]
    pub fn rests_for(&self, long: Duration) {
        *self.rests() = long;
    }
    fn rests(&self) -> MutexGuard<'_, Duration> {
        self.0.rests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn idle(&self) -> MutexGuard<'_, Vec<(Instant, Arc<Db>)>> {
        self.0.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A connection lent out by a [`Pool`], until it is dropped: then it goes back.
pub struct Connection {
    db: Arc<Db>,
    pool: Pool,
    place: Option<OwnedSemaphorePermit>,
    taken: bool,
}

impl Connection {
    /// Out of the pool for good: for what is held as long as the connection is (a lock of the session). It ends with what this gives.
    pub fn take(mut self) -> Arc<Db> {
        self.taken = true;
        self.db.clone()
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").finish_non_exhaustive()
    }
}

impl Deref for Connection {
    type Target = Db;
    fn deref(&self) -> &Db {
        &self.db
    }
}

const SOON: Duration = Duration::from_millis(100);
const LEAVES: Duration = Duration::from_secs(5);

impl Drop for Connection {
    fn drop(&mut self) {
        if self.taken || self.db.client.is_closed() {
            return;
        }
        let db = self.db.clone();
        if !db.left.swap(false, Ordering::AcqRel) {
            self.pool.back(db);
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (pool, place) = (self.pool.clone(), self.place.take());
        runtime.spawn(async move {
            let _place = place;
            let mut answered = std::pin::pin!(db.client.batch_execute(""));
            if let Ok(all) = timeout(SOON, &mut answered).await {
                if all.is_ok() {
                    pool.back(db.clone());
                }
                return;
            }
            let leave = db.client.cancel_token();
            let _ = timeout(LEAVES, leave.cancel_query(pool.0.tls.clone())).await;
            let _ = timeout(LEAVES, answered).await;
        });
    }
}

/// A connection to the database and what it has prepared.
pub struct Db {
    client: Client,
    pub(crate) whose: Whose,
    task: JoinHandle<()>,
    prepared: Mutex<Prepared>,
    left: AtomicBool,
}

impl Db {
    async fn open(config: &Config, tls: &Tls, whose: Whose) -> Result<Self, tokio_postgres::Error> {
        let (client, connection) = config.connect(tls.clone()).await?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self {
            client,
            whose,
            task,
            prepared: Mutex::default(),
            left: AtomicBool::new(false),
        })
    }

    pub(crate) async fn prepared(&self, sql: &str) -> Result<Ready, tokio_postgres::Error> {
        if let Some(there) = self.kept().get(sql) {
            return Ok(there);
        }
        let new = Ready {
            statement: self.client.prepare(sql).await?,
            named: Named::of(sql),
            planned_anew: sql.contains(TYPED),
        };
        self.kept().put(sql, &new);
        Ok(new)
    }

    pub(crate) async fn read(
        &self,
        sql: &str,
        ready: &Ready,
        with: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, tokio_postgres::Error> {
        if !ready.planned_anew {
            return self.client.query(&ready.statement, with).await;
        }
        let types = ready.statement.params().iter().cloned();
        let with: Vec<_> = with.iter().copied().zip(types).collect();
        self.client.query_typed(sql, &with).await
    }

    pub(crate) fn went_wrong(&self, sql: &str, error: &tokio_postgres::Error) {
        if crate::is_another_table(error) {
            self.kept().all.remove(sql);
        }
    }

    pub(crate) fn trip(&self) {
        if self.whose.source.is_none() {
            crate::measure::trip();
        }
    }

    pub(crate) fn asking(&self) -> Asking<'_> {
        Asking {
            db: self,
            answered: false,
        }
    }

    fn kept(&self) -> MutexGuard<'_, Prepared> {
        self.prepared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Asking<'a> {
    db: &'a Db,
    answered: bool,
}
impl Asking<'_> {
    pub(crate) fn answered(mut self) {
        self.answered = true;
    }
}
impl Drop for Asking<'_> {
    fn drop(&mut self) {
        if !self.answered {
            self.db.left.store(true, Ordering::Release);
        }
    }
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").finish_non_exhaustive()
    }
}

impl Deref for Db {
    type Target = Client;
    fn deref(&self) -> &Client {
        &self.client
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone)]
pub(crate) struct Ready {
    pub statement: Statement,
    pub named: Named,
    pub planned_anew: bool,
}

const TYPED: &str = "roka.wanted_pairs(";

#[derive(Default)]
struct Prepared {
    all: HashMap<String, (Ready, u64)>,
    uses: u64,
}

impl Prepared {
    fn get(&mut self, sql: &str) -> Option<Ready> {
        let (there, used) = self.all.get_mut(sql)?;
        self.uses += 1;
        *used = self.uses;
        Some(there.clone())
    }

    fn put(&mut self, sql: &str, new: &Ready) {
        if self.all.len() >= KEPT
            && let Some(oldest) = self.all.iter().min_by_key(|(_, (_, used))| *used)
        {
            let oldest = oldest.0.clone();
            self.all.remove(&oldest);
        }
        self.uses += 1;
        self.all.insert(sql.to_owned(), (new.clone(), self.uses));
    }
}
