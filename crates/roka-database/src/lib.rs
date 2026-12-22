//! Opens the database, makes its logins, and brings its tables to what the program needs.

mod measure;
mod migrate;
mod open;
mod pool;
mod roles;
mod tx;

pub use measure::{rows, trips, watch};
pub use migrate::{File, KEPT, Set, behind, migrate, ran};
pub use open::{listen, login_of, open, open_copy, single, single_at};
pub use pool::{Connection, Pool};
pub use roles::make;
pub use tx::{Ask, Batch, Got, Mode, Param, Tx, sure};

pub use tokio_postgres::Client;

/// What went wrong with the database, and while doing what.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{doing}: {}", said(source))]
    Database {
        doing: String,
        source: tokio_postgres::Error,
    },
    #[error("{0}")]
    Pool(#[from] pool::PoolError),
    #[error("{0}")]
    Wrong(String),
}

/// What PostgreSQL says is wrong: its code and its words, but not the detail, in which are the values of the row.
fn said(e: &tokio_postgres::Error) -> String {
    e.as_db_error().map_or_else(
        || e.to_string(),
        |db| format!("{} ({})", db.message(), db.code().code()),
    )
}

impl Error {
    /// What PostgreSQL said, if it did.
    pub fn db(&self) -> Option<&tokio_postgres::error::DbError> {
        match self {
            Self::Database { source, .. } | Self::Pool(pool::PoolError::Backend(source)) => {
                source.as_db_error()
            }
            Self::Pool(_) | Self::Wrong(_) => None,
        }
    }

    /// The code PostgreSQL gave it, if it did.
    pub fn code(&self) -> Option<&tokio_postgres::error::SqlState> {
        self.db().map(tokio_postgres::error::DbError::code)
    }

    /// Whether it could not be reached, or went away meanwhile: it may answer again in a moment, or another in its place.
    pub fn is_away(&self) -> bool {
        match self {
            Self::Database { source, .. } => is_away(source),
            Self::Pool(_) => true,
            Self::Wrong(_) => false,
        }
    }
}

/// The same for an error of the connection itself.
pub fn is_away(error: &tokio_postgres::Error) -> bool {
    use std::error::Error as _;
    use tokio_postgres::error::SqlState;
    match error.code() {
        // It is stopping, has crashed, is starting; or it is one that follows another now, and cannot be written.
        Some(code) => [
            SqlState::ADMIN_SHUTDOWN,
            SqlState::CRASH_SHUTDOWN,
            SqlState::CANNOT_CONNECT_NOW,
            SqlState::READ_ONLY_SQL_TRANSACTION,
        ]
        .contains(code),
        None => error.is_closed() || error.source().is_some_and(|e| e.is::<std::io::Error>()),
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Says what was being done when the database refused: its own words alone do not.
pub(crate) trait Doing<T> {
    fn doing(self, what: impl FnOnce() -> String) -> Result<T>;
}

impl<T> Doing<T> for std::result::Result<T, tokio_postgres::Error> {
    fn doing(self, what: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|source| Error::Database {
            doing: what(),
            source,
        })
    }
}
