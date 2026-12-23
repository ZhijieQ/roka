//! Who may send at once: so many of one person, so many altogether; and where there is no room left, who sends too slowly gives his.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use roka_core::{Account, Id, Refusal};
use tokio::{sync::Notify, time::Instant};

/// So many are taken in at once: a part of each is in memory.
const MOST: usize = 32;
/// And so many of one person.
const MOST_OF_ONE: usize = 4;
/// How long one waits for room to send.
pub(crate) const PATIENCE: Duration = Duration::from_secs(2);
/// Nobody is told to be too slow before he has been at it for so long.
const BEGINS: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(crate) struct Room {
    all: Mutex<Vec<Arc<One>>>,
    left: Notify,
}

struct One {
    who: Id<Account>,
    since: Instant,
    sent: AtomicU64,
    gives_way: Notify,
}

impl One {
    /// Bytes a second, of who has been at it for long enough.
    fn pace(&self) -> Option<u64> {
        let long = self.since.elapsed();
        (long >= BEGINS).then(|| self.sent.load(Ordering::Relaxed) / long.as_secs())
    }
}

/// One who sends; when it is let go of there is room for another.
pub(crate) struct Sending {
    files: Arc<crate::Files>,
    one: Arc<One>,
}

impl Sending {
    /// So many more came; how many altogether.
    pub fn came(&self, more: usize) -> u64 {
        let more = more as u64;
        self.one.sent.fetch_add(more, Ordering::Relaxed) + more
    }
    /// Until he is to give way to others: he was the slowest of all, and there was no room.
    pub async fn gives_way(&self) {
        self.one.gives_way.notified().await;
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        let room = &self.files.room;
        room.all().retain(|one| !Arc::ptr_eq(one, &self.one));
        room.left.notify_waiters();
    }
}

impl Room {
    fn all(&self) -> MutexGuard<'_, Vec<Arc<One>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets him in; or why not.
    fn enter(&self, who: Id<Account>) -> Result<Arc<One>, (u16, &'static str)> {
        let mut all = self.all();
        if all.iter().filter(|one| one.who == who).count() >= MOST_OF_ONE {
            return Err((429, "too_many_at_once"));
        }
        if all.len() >= MOST {
            let slowest = all.iter().filter_map(|one| Some((one.pace()?, one)));
            if let Some((_, slowest)) = slowest.min_by_key(|(pace, _)| *pace) {
                slowest.gives_way.notify_one();
            }
            return Err((503, "busy"));
        }
        let one = Arc::new(One {
            who,
            since: Instant::now(),
            sent: AtomicU64::new(0),
            gives_way: Notify::new(),
        });
        all.push(one.clone());
        Ok(one)
    }
}

/// Waits a little for room to send.
pub(crate) async fn enter(
    files: &Arc<crate::Files>,
    who: Id<Account>,
) -> roka_core::Result<Sending> {
    let until = Instant::now() + PATIENCE;
    loop {
        let mut left = std::pin::pin!(files.room.left.notified());
        left.as_mut().enable();
        match files.room.enter(who) {
            Ok(one) => {
                return Ok(Sending {
                    files: files.clone(),
                    one,
                });
            }
            Err((status, code)) => {
                if tokio::time::timeout_at(until, left).await.is_err() {
                    return Err(Refusal::new(status, code).again_in(PATIENCE).into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[tokio::test(start_paused = true)]
    async fn the_slowest_gives_way_where_there_is_no_room() {
        let folder = tempfile::tempdir().unwrap();
        let files = Arc::new(crate::Files::open(folder.path().to_str().unwrap()).unwrap());
        let who = || Id::<Account>::new(uuid::Uuid::new_v4());
        let mut all = Vec::new();
        for n in 0..MOST {
            let one = enter(&files, who()).await.unwrap();
            one.came(1000 * (n + 1));
            all.push(one);
        }
        // Nobody is slow yet: he waits, and is told to come again.
        let no = enter(&files, who()).await.err().unwrap();
        let no = no.refusal().unwrap();
        assert_eq!((no.status, no.after), (503, Some(PATIENCE)));
        tokio::time::advance(BEGINS).await;
        let slowest = all.remove(0);
        let gives = async {
            slowest.gives_way().await;
            drop(slowest);
        };
        let (new, ()) = tokio::join!(enter(&files, who()), gives);
        assert!(new.is_ok());
        assert!(all[0].one.gives_way.notified().now_or_never().is_none());
    }
}
