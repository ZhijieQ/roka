use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use jiff::{Timestamp, Unit};
use tokio::sync::watch;

/// The one time the whole program goes by. It runs with the wall until it is turned; then it stands at the moment it was
/// turned to and moves only when it is turned again, forward, as the clock of a test world does. Development
/// may begin with it standing (APP_CLOCK), a test turns it; production goes by the wall.
#[derive(Clone, Debug, Default)]
pub struct Clock(Arc<Face>);

#[derive(Debug, Default)]
struct Face {
    stands: Mutex<Option<Timestamp>>,
    turned: watch::Sender<()>,
}

/// A turn to before now: what was written down would lie ahead of the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the clock is only turned forward")]
pub struct Backward;

impl Clock {
    /// A clock that stands at a moment.
    pub fn at(at: Timestamp) -> Self {
        let clock = Self::default();
        clock.set(at);
        clock
    }

    fn lock(&self) -> MutexGuard<'_, Option<Timestamp>> {
        self.0.stands.lock().unwrap_or_else(PoisonError::into_inner)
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
        drop(at);
        self.0.turned.send_replace(());
        Ok(())
    }

    /// Lets the clock stand at a moment, earlier or later, as where a test begins its world.
    pub fn set(&self, at: Timestamp) {
        *self.lock() = Some(kept(at));
        self.0.turned.send_replace(());
    }

    /// Waits until it says `at`. One that stands gets there when it is turned, and not by waiting.
    pub async fn comes(&self, at: Timestamp) {
        let mut turned = self.0.turned.subscribe();
        loop {
            let left = Duration::try_from(at.duration_since(self.now())).unwrap_or_default();
            if left.is_zero() {
                return;
            }
            let goes_by_itself = self.stands().is_none();
            tokio::select! {
                () = tokio::time::sleep(left + Duration::from_millis(5)), if goes_by_itself => {}
                _ = turned.changed() => {}
            }
        }
    }
}

fn kept(at: Timestamp) -> Timestamp {
    at.round((Unit::Microsecond, 1)).unwrap_or(at)
}
#[allow(clippy::disallowed_methods, reason = "this is the program's clock")]
fn wall() -> Timestamp {
    Timestamp::now()
}
