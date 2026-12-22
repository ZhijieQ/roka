use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jiff::{Timestamp, Unit};

/// The one time the whole program goes by. It runs with the wall until it is turned; then it stands at the moment it was
/// turned to and moves only when it is turned again, forward, as the clock of a test world does. Only
/// development and tests have one to turn (APP_CLOCK, /api/dev/clock); production goes by the wall.
#[derive(Clone, Debug, Default)]
pub struct Clock(Arc<Mutex<Option<Timestamp>>>);

/// A turn to before now: what was written down would lie ahead of the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the clock is only turned forward")]
pub struct Backward;

impl Clock {
    /// A clock that stands at a moment.
    pub fn at(at: Timestamp) -> Self {
        Self(Arc::new(Mutex::new(Some(kept(at)))))
    }

    fn lock(&self) -> MutexGuard<'_, Option<Timestamp>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn now(&self) -> Timestamp {
        self.lock().unwrap_or_else(|| kept(wall()))
    }

    /// Where the clock stands, if it was turned.
    pub fn stands(&self) -> Option<Timestamp> {
        *self.lock()
    }

    /// Moves the clock on to a moment, never back.
    pub fn turn(&self, to: Timestamp) -> Result<(), Backward> {
        let mut at = self.lock();
        if to < at.unwrap_or_else(wall) {
            return Err(Backward);
        }
        *at = Some(kept(to));
        Ok(())
    }

    /// Lets the clock stand at a moment, earlier or later, as where a test begins its world.
    pub fn set(&self, at: Timestamp) {
        *self.lock() = Some(kept(at));
    }
}

/// As the database keeps it: to the microsecond. What is read back is then what was written.
fn kept(at: Timestamp) -> Timestamp {
    at.round((Unit::Microsecond, 1)).unwrap_or(at)
}
/// The clock on the wall.
#[allow(clippy::disallowed_methods, reason = "this is the program's clock")]
fn wall() -> Timestamp {
    Timestamp::now()
}
