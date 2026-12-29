//! The connections of a program, kept open and lent out one after the other, each with the statements it has prepared.
//!
//! What asks the database is written once, behind functions that give a boxed future: an `async` function is compiled anew in each
//! place that waits for it, and connecting and preparing are large.

use std::{
    collections::HashMap,
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::future::BoxFuture;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
    time::timeout,
};
use tokio_postgres::{Client, Config, Statement};

use crate::{
    Error,
    measure::{Named, Whose},
    tls::Tls,
};

/// So many statements stay prepared on a connection. How many different ones there are has no bound: a list narrowed by any of
/// its fields is another statement for each choice of them, and what the database keeps of each is some hundred KB.
const KEPT: usize = 500;

/// Connections that are lent out: no more at once than it was made for. It is one, however often it is cloned.
#[derive(Clone)]
pub struct Pool(Arc<Connections>);

struct Connections {
    config: Config,
    tls: Tls,
    whose: Whose,
    /// How long is waited for one to come free, and for one to be made.
    wait: Duration,
    most: usize,
    /// Who has one of these may have a connection.
    places: Arc<Semaphore>,
    /// Open and lent to nobody: the one used last goes first, for it has the most prepared, and what it needs is at hand.
    idle: Mutex<Vec<Arc<Db>>>,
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
        // Its address holds a password.
        self.status().fmt(f)
    }
}

/// Counts one more for as long as it is there: whoever waits may give up.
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
                .filter(|db| !db.client.is_closed())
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
        // One without a connection is given back, and asked for again by who makes one.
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
        // One that was cut off meanwhile goes.
        while let Some(db) = idle.pop() {
            if !db.client.is_closed() {
                return Some(db);
            }
        }
        None
    }

    fn back(&self, db: Arc<Db>) {
        let mut idle = self.idle();
        if !self.0.places.is_closed() {
            idle.push(db);
        }
    }

    fn idle(&self) -> MutexGuard<'_, Vec<Arc<Db>>> {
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

/// What somebody asked and did not wait for is given so long to be answered, before the database is told to leave it.
const SOON: Duration = Duration::from_millis(100);
/// How long the database may take to leave it.
const LEAVES: Duration = Duration::from_secs(5);

impl Drop for Connection {
    fn drop(&mut self) {
        if self.taken || self.db.client.is_closed() {
            return;
        }
        // Its place is free only after this.
        let db = self.db.clone();
        if !db.left.swap(false, Ordering::AcqRel) {
            self.pool.back(db);
            return;
        }
        // Whoever asked last went away before he was answered, and the database is still at it: whoever had this connection next
        // would wait for that. Its place stays taken meanwhile.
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
            // It is not lent out again: that it should leave what it is at is not answered, and might yet reach it at the next.
        });
    }
}

/// A connection to the database and what it has prepared.
pub struct Db {
    client: Client,
    pub(crate) whose: Whose,
    task: JoinHandle<()>,
    prepared: Mutex<Prepared>,
    /// Something was asked on it, and whoever asked went away before the answer.
    left: AtomicBool,
}

impl Db {
    async fn open(config: &Config, tls: &Tls, whose: Whose) -> Result<Self, tokio_postgres::Error> {
        let (client, connection) = config.connect(tls.clone()).await?;
        // What breaks it is told to whoever asks the client next.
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

    /// The statement for this text: prepared the first time on a connection, and again once so many others were used since.
    pub(crate) async fn prepared(&self, sql: &str) -> Result<Ready, tokio_postgres::Error> {
        if let Some(there) = self.kept().get(sql) {
            return Ok(there);
        }
        let new = Ready {
            statement: self.client.prepare(sql).await?,
            named: Named::of(sql),
        };
        self.kept().put(sql, &new);
        Ok(new)
    }

    /// Whether a statement went wrong because a table is another than when it was prepared: it is prepared anew the next time.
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

    /// For as long as something is asked and not answered.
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

/// Dropped before it is told that the answer came, it marks the connection.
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
        // It would otherwise stay until what it was asked last is answered.
        self.task.abort();
    }
}

#[derive(Clone)]
pub(crate) struct Ready {
    pub statement: Statement,
    pub named: Named,
}

/// Statements by their text, with when each was used last.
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

    /// The one that was not used for longest makes room: the database is told so once nobody uses it any more.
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
