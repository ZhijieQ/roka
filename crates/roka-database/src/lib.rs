//! Opens the database, makes its logins, and brings its tables to what the program needs.

mod measure;
mod migrate;
mod open;
mod pool;
mod roles;
mod tls;
mod tx;

pub use measure::{Whose, measured, rows, trips, watch, watch_by};
pub use migrate::{
    Apart, File, Holds, KEPT, Set, Tried, Watches, ahead, behind, migrate, migrate_watched, ran,
    ran_as_in, tried, what_blocks,
};
pub use open::{
    Elsewhere, OpenedElsewhere, listen, login_of, open, open_copy, open_elsewhere, single,
    single_at,
};
pub use pool::{Connection, Pool, Status};
pub use roles::make;
pub use tx::{Ask, Batch, Got, Mode, Param, Tx, sure};

use std::time::Duration;

pub use tokio_postgres::Client;

/// What went wrong with the database, and while doing what.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{doing}: {}", said(source))]
    Database {
        doing: String,
        source: tokio_postgres::Error,
    },
    #[error("connect to the database: {}", said(.0))]
    Connect(#[source] tokio_postgres::Error),
    #[error("none of the {0} connections to the database came free within {1:?}")]
    Busy(usize, Duration),
    #[error("the database does not answer within {0:?}")]
    Unreached(Duration),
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
            Self::Database { source, .. } | Self::Connect(source) => source.as_db_error(),
            Self::Busy(..) | Self::Unreached(_) | Self::Wrong(_) => None,
        }
    }

    /// The code PostgreSQL gave it, if it did.
    pub fn code(&self) -> Option<&tokio_postgres::error::SqlState> {
        self.db().map(tokio_postgres::error::DbError::code)
    }

    /// Whether it goes well when the whole transaction is done once more: two stood in each other's way, or a table became another
    /// under a statement prepared before.
    pub fn is_well_again(&self) -> bool {
        use tokio_postgres::error::SqlState;
        let Self::Database { source, .. } = self else {
            return false;
        };
        let ended = [
            SqlState::T_R_DEADLOCK_DETECTED,
            SqlState::T_R_SERIALIZATION_FAILURE,
        ];
        source.code().is_some_and(|code| ended.contains(code)) || is_another_table(source)
    }

    /// Whether it could not be reached, or went away meanwhile: it may answer again in a moment, or another in its place.
    pub fn is_away(&self) -> bool {
        match self {
            Self::Database { source, .. } => is_away(source),
            Self::Connect(_) | Self::Busy(..) | Self::Unreached(_) => true,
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
        Some(code) => {
            [
                SqlState::ADMIN_SHUTDOWN,
                SqlState::CRASH_SHUTDOWN,
                SqlState::CANNOT_CONNECT_NOW,
                SqlState::READ_ONLY_SQL_TRANSACTION,
            ]
            .contains(code)
                || is_another_table(error)
        }
        None => error.is_closed() || error.source().is_some_and(|e| e.is::<std::io::Error>()),
    }
}

/// A table is another than when the statement was prepared (an upgrade gave it a column): asked again it is prepared anew.
pub(crate) fn is_another_table(error: &tokio_postgres::Error) -> bool {
    // The same code says many other things.
    error.code() == Some(&tokio_postgres::error::SqlState::FEATURE_NOT_SUPPORTED)
        && error
            .as_db_error()
            .is_some_and(|said| said.routine() == Some("RevalidateCachedQuery"))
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
