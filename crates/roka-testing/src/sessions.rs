use std::sync::{Arc, Mutex};

use jiff::SignedDuration;

use crate::owner::Owner;

pub struct Sessions {
    owner: Arc<Owner>,
    behind: Mutex<SignedDuration>,
}

impl Sessions {
    pub fn of(owner: Arc<Owner>) -> Self {
        Self {
            owner,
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
        let db = self.owner.connection().await;
        db.execute(sql, &[&by.as_secs_f64()]).await.unwrap();
    }
}
