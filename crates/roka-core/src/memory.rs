//! A small table every instance keeps whole in its memory: the settings, the working days, which place is within which. It is read
//! anew after a change, and kept only where whoever read it began to look after the change: one that began before it sees the
//! database as it was then.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// What is kept in memory is no older than this, whatever becomes of the word that it changed: an instance that is killed right
/// after a commit tells nobody.
pub const OLDEST: Duration = Duration::from_mins(5);

pub(crate) struct InMemory<T>(Arc<Mutex<State<T>>>);

struct State<T> {
    /// As the database was from this moment on.
    kept: Option<(Instant, Arc<T>)>,
    changed: Option<Instant>,
}

impl<T> Default for InMemory<T> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            kept: None,
            changed: None,
        })))
    }
}

impl<T> InMemory<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something was changed: what is kept counts no more, nor what is read by who began before.
    pub fn changed(&self) {
        self.state().changed = Some(Instant::now());
    }

    /// What is kept, if nothing was changed since it was read.
    pub fn get(&self) -> Option<Arc<T>> {
        let state = self.state();
        let (from, kept) = state.kept.as_ref()?;
        let counts = state.changed.is_none_or(|changed| *from > changed) && from.elapsed() < OLDEST;
        counts.then(|| kept.clone())
    }

    /// What was kept last, changed since or not: for who has just made sure that it counts.
    pub fn last(&self) -> Option<Arc<T>> {
        self.state().kept.as_ref().map(|(_, kept)| kept.clone())
    }

    /// Keeps what `db` read: in a transaction once that is committed, for until then it may hold what is undone.
    pub fn keep_of(&self, db: &crate::Reader, read: T) -> Arc<T>
    where
        T: Send + Sync + 'static,
    {
        let read = Arc::new(read);
        let (here, from, kept) = (Self(self.0.clone()), db.began(), read.clone());
        db.once_true(move || here.put(from, kept));
        read
    }

    /// Keeps what was read by who sees the database as it was at `from` or later; none: as it was at some time nobody knows (a
    /// copy that follows it).
    pub fn keep(&self, from: Option<Instant>, read: T) -> Arc<T> {
        let read = Arc::new(read);
        self.put(from, read.clone());
        read
    }

    fn put(&self, from: Option<Instant>, read: Arc<T>) {
        let mut state = self.state();
        if let Some(from) = from
            && state.changed.is_none_or(|changed| from > changed)
            && state.kept.as_ref().is_none_or(|(kept, _)| from > *kept)
        {
            state.kept = Some((from, read));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_read_before_a_change_or_on_a_copy_is_for_who_read_it_alone() {
        let kept = InMemory::default();
        let before = Instant::now();
        assert_eq!(*kept.keep(None, 1), 1);
        assert_eq!(kept.get(), None);
        kept.keep(Some(before), 2);
        assert_eq!(kept.get().as_deref(), Some(&2));
        kept.changed();
        assert_eq!(kept.get(), None);
        assert_eq!(*kept.keep(Some(before), 3), 3);
        assert_eq!(kept.get(), None);
        let after = Instant::now() + Duration::from_millis(1);
        kept.keep(Some(after), 4);
        // Who began earlier and is done later does not put back what it saw.
        kept.keep(after.checked_sub(Duration::from_micros(1)), 5);
        assert_eq!(kept.get().as_deref(), Some(&4));
    }

    #[test]
    fn nothing_is_kept_for_longer_than_a_lost_word_may_cost() {
        let kept = InMemory::default();
        kept.keep(Instant::now().checked_sub(OLDEST), 1);
        assert_eq!(kept.get(), None);
    }
}
