//! The connections of a program, kept open and lent out one after the other, each with the statements it has prepared.

use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{Mutex, PoisonError},
};

use deadpool::managed::{self, Metrics, RecycleError, RecycleResult};
use tokio::task::JoinHandle;
use tokio_postgres::{Client, Config, Error, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

/// Connections that are lent out; the one that comes back is given to whoever waits.
pub type Pool = managed::Pool<Manager>;
/// One of them, until it is dropped: then it goes back.
pub type Connection = managed::Object<Manager>;
pub(crate) type PoolError = managed::PoolError<Error>;

/// So many statements stay prepared on a connection. How many different ones there are has no bound: a list narrowed by any of
/// its fields is another statement for each choice of them, and what the database keeps of each is some hundred KB.
const KEPT: usize = 500;

/// Opens connections for a [`Pool`].
pub struct Manager {
    config: Config,
    tls: MakeRustlsConnect,
}

impl Manager {
    pub(crate) fn new(config: Config, tls: MakeRustlsConnect) -> Self {
        Self { config, tls }
    }
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Its address holds a password.
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl managed::Manager for Manager {
    type Type = Db;
    type Error = Error;

    async fn create(&self) -> Result<Db, Error> {
        let (client, connection) = self.config.connect(self.tls.clone()).await?;
        // What breaks it is told to whoever asks the client next.
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Db {
            client,
            task,
            prepared: Mutex::default(),
        })
    }

    async fn recycle(&self, db: &mut Db, _: &Metrics) -> RecycleResult<Error> {
        if db.client.is_closed() {
            return Err(RecycleError::message("the connection is closed"));
        }
        Ok(())
    }
}

/// A connection to the database and what it has prepared.
pub struct Db {
    client: Client,
    task: JoinHandle<()>,
    prepared: Mutex<Prepared>,
}

impl Db {
    /// The statement for this text: prepared the first time on a connection, and again once so many others were used since.
    pub(crate) async fn prepared(&self, sql: &str) -> Result<Statement, Error> {
        if let Some(there) = self.kept().get(sql) {
            return Ok(there);
        }
        let new = self.client.prepare(sql).await?;
        self.kept().put(sql, &new);
        Ok(new)
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Prepared> {
        self.prepared.lock().unwrap_or_else(PoisonError::into_inner)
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

impl DerefMut for Db {
    fn deref_mut(&mut self) -> &mut Client {
        &mut self.client
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // It would otherwise stay until what it was asked last is answered.
        self.task.abort();
    }
}

/// Statements by their text, with when each was used last.
#[derive(Default)]
struct Prepared {
    all: HashMap<String, (Statement, u64)>,
    uses: u64,
}

impl Prepared {
    fn get(&mut self, sql: &str) -> Option<Statement> {
        let (there, used) = self.all.get_mut(sql)?;
        self.uses += 1;
        *used = self.uses;
        Some(there.clone())
    }

    /// The one that was not used for longest makes room: the database is told so once nobody uses it any more.
    fn put(&mut self, sql: &str, new: &Statement) {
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
