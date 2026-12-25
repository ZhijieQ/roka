//! The clock of a test is turned by days in no time, and nobody was away for that: whoever is signed in stays so, as if he had used
//! the system all the while. A test of what ends unused says that they were away.

use std::sync::Mutex;

use jiff::SignedDuration;

use crate::database_of;

pub struct Sessions {
    database: String,
    /// So long the clock was turned since they were last brought up to it.
    behind: Mutex<SignedDuration>,
}

impl Sessions {
    pub fn of(database: &str) -> Self {
        Self {
            database: database.to_owned(),
            behind: Mutex::default(),
        }
    }
    pub fn fall_behind(&self, by: SignedDuration) {
        *self.behind.lock().unwrap() += by;
    }
    /// Before anybody asks, and before what clears away those that ended.
    pub async fn keep_up(&self) {
        let by = std::mem::take(&mut *self.behind.lock().unwrap());
        if by <= SignedDuration::ZERO {
            return;
        }
        let sql = "UPDATE roka_accounts.session SET begun_at = begun_at + by, seen_at = seen_at + by, confirmed_at = confirmed_at + by, shown_anew_at = shown_anew_at + by FROM (SELECT make_interval(secs => $1) AS by) AS turned WHERE kind IN ('browser', 'device')";
        let address = database_of::address(database_of::OWNS, &self.database);
        let db = roka_database::single(&address).await.unwrap();
        db.execute(sql, &[&by.as_secs_f64()]).await.unwrap();
    }
}
