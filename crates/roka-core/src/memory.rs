//! Small tables every instance keeps whole in its memory: the settings, the working days, which place is within which. Each has a
//! mark in the database (`roka.in_memory`), and whoever alters one of them has its mark become another in the same transaction. Every
//! request reads the marks before it answers anything, in the statement that says who asks, and what is in memory counts only under
//! the mark that stands there: so what was altered counts from the next request on, in every instance. No word has to arrive for it.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use roka_database::Batch;
use uuid::Uuid;

use crate::{
    BOUNDS_CHANGED, Context, PLACES_CHANGED, Reader, Result, SETTINGS_CHANGED, Topic,
    WORK_DAYS_CHANGED,
};

/// What is kept in memory is no older than this, also where somebody altered the tables with SQL and said nothing of it.
pub const OLDEST: Duration = Duration::from_mins(5);

/// What has a mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    /// What the system as a whole may be used for ([`crate::Bounds`]).
    Bounds,
    /// Which place is within which ([`crate::Places`]).
    Places,
    Settings,
    WorkDays,
}

impl Memory {
    /// In the order of [`Marks::COLUMN`].
    const ALL: [Self; 4] = [Self::Bounds, Self::Places, Self::Settings, Self::WorkDays];

    /// What is told when it is altered: with it the mark becomes another.
    const fn topic(self) -> &'static str {
        match self {
            Self::Bounds => BOUNDS_CHANGED,
            Self::Places => PLACES_CHANGED,
            Self::Settings => SETTINGS_CHANGED,
            Self::WorkDays => WORK_DAYS_CHANGED,
        }
    }
    const fn column(self) -> &'static str {
        match self {
            Self::Bounds => "bounds",
            Self::Places => "places",
            Self::Settings => "settings",
            Self::WorkDays => "work_days",
        }
    }
}

/// The marks as they stood at some moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks([Uuid; Memory::ALL.len()]);

impl Marks {
    /// All of them as one column, for a statement that asks something else as well.
    pub const COLUMN: &str =
        "(SELECT ARRAY[bounds, places, settings, work_days] FROM roka.in_memory)";
    const ALONE: &str = "SELECT ARRAY[bounds, places, settings, work_days] FROM roka.in_memory";

    /// Out of the [`Marks::COLUMN`] of a row, which is its `at`th.
    pub fn read(row: &tokio_postgres::Row, at: usize) -> Result<Self> {
        let all: Vec<Uuid> = row.try_get(at)?;
        let all = all.try_into();
        Ok(Self(all.map_err(|_| {
            anyhow::anyhow!("roka.in_memory has other marks than this program")
        })?))
    }
    fn alone(rows: &[tokio_postgres::Row]) -> Result<Self> {
        let row = rows.first();
        Self::read(
            row.ok_or_else(|| anyhow::anyhow!("roka.in_memory is empty"))?,
            0,
        )
    }
    pub fn of(&self, what: Memory) -> Uuid {
        let [bounds, places, settings, work_days] = self.0;
        match what {
            Memory::Bounds => bounds,
            Memory::Places => places,
            Memory::Settings => settings,
            Memory::WorkDays => work_days,
        }
    }

    /// Has those become others that these topics tell of, if there are any: with the commit, for until it all wait who alter the same.
    pub(crate) fn become_others(topics: &BTreeSet<Topic>, last: &mut Batch) -> bool {
        let altered: Vec<_> = Memory::ALL
            .iter()
            .filter(|what| topics.contains(&Topic::from(what.topic())))
            .map(|what| format!("{} = gen_random_uuid()", what.column()))
            .collect();
        if altered.is_empty() {
            return false;
        }
        let sql = format!("UPDATE roka.in_memory SET {}", altered.join(", "));
        last.change("what is kept in memory", Some(1), sql, Vec::new());
        true
    }
}

impl Context {
    /// As they stand now.
    pub(crate) async fn marks(&self) -> Result<Marks> {
        let db = self.write.get().await?;
        Marks::alone(&roka_database::rows(&db, Marks::ALONE, &[]).await?)
    }
}

/// The marks a request goes by: those that stood in the database as it was asked who it is. Once it has altered something itself they
/// count no more, and whatever it does then reads them anew.
#[derive(Clone, Debug, Default)]
pub struct Seen(Arc<Mutex<Option<Marks>>>);

impl Seen {
    pub fn now(marks: Marks) -> Self {
        Self(Arc::new(Mutex::new(Some(marks))))
    }
    fn state(&self) -> MutexGuard<'_, Option<Marks>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(crate) fn marks(&self) -> Option<Marks> {
        *self.state()
    }
    pub(crate) fn are(&self, marks: Marks) {
        *self.state() = Some(marks);
    }
    pub(crate) fn are_over(&self) {
        *self.state() = None;
    }
}

/// A table as it is kept, under the mark that stood in the database before it was read.
pub(crate) struct InMemory<T>(Arc<Mutex<Option<Kept<T>>>>);

struct Kept<T> {
    mark: Uuid,
    since: Instant,
    it: Arc<T>,
}

impl<T> Default for InMemory<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> InMemory<T> {
    fn state(&self) -> MutexGuard<'_, Option<Kept<T>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is kept, if it was read under this mark.
    pub fn get(&self, mark: Uuid) -> Option<Arc<T>> {
        let state = self.state();
        let kept = state.as_ref()?;
        (kept.mark == mark && kept.since.elapsed() < OLDEST).then(|| kept.it.clone())
    }

    /// Keeps what was read from `since` on, by who had seen this mark before.
    pub fn keep(&self, mark: Uuid, since: Instant, it: Arc<T>) {
        *self.state() = Some(Kept { mark, since, it });
    }
}

impl Reader {
    /// The marks this goes by: those of the request it is for, else as they stand in the database for it.
    async fn marks(&self) -> Result<Marks> {
        if let Some(marks) = self.own_marks() {
            return Ok(marks);
        }
        let marks = Marks::alone(&self.rows_of(Marks::ALONE, &[]).await?)?;
        self.keep_marks(marks);
        Ok(marks)
    }

    /// The mark of one of them as this goes by it, for who keeps in memory by himself what is told by its topic.
    pub async fn mark_of(&self, what: Memory) -> Result<Uuid> {
        Ok(self.marks().await?.of(what))
    }

    /// What is in memory, read anew where it is not as it stands in the database. A transaction that altered it itself sees it as it
    /// left it, and nobody else does until it is committed.
    pub(crate) async fn in_memory<T: Send + Sync + 'static>(
        &self,
        what: Memory,
        kept: &InMemory<T>,
        read: impl AsyncFnOnce(&Self) -> Result<T>,
    ) -> Result<Arc<T>> {
        if self.has_changed(|| Topic::from(what.topic())) {
            return Ok(Arc::new(read(self).await?));
        }
        let mark = self.mark_of(what).await?;
        if let Some(kept) = kept.get(mark) {
            return Ok(kept);
        }
        let since = Instant::now();
        let it = Arc::new(read(self).await?);
        self.keep_in(kept, mark, since, it.clone());
        Ok(it)
    }
    /// Keeps what this has read: in a transaction only once that is committed, for until then it may hold what is undone.
    pub(crate) fn keep_in<T: Send + Sync + 'static>(
        &self,
        kept: &InMemory<T>,
        mark: Uuid,
        since: Instant,
        it: Arc<T>,
    ) {
        let kept = InMemory(kept.0.clone());
        self.once_true(move || kept.keep(mark, since, it));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_counts_under_another_mark_nor_for_longer_than_the_longest() {
        let (kept, mark) = (InMemory::default(), Uuid::from_u128(1));
        kept.keep(mark, Instant::now(), Arc::new(1));
        assert_eq!(kept.get(mark), Some(Arc::new(1)));
        assert_eq!(kept.get(Uuid::from_u128(2)), None);
        let long_ago = Instant::now().checked_sub(OLDEST).unwrap();
        kept.keep(mark, long_ago, Arc::new(1));
        assert_eq!(kept.get(mark), None);
    }

    #[test]
    fn a_mark_becomes_another_with_what_tells_of_it() {
        let mut last = Batch::default();
        let told = |topic: &str| BTreeSet::from([Topic::from(topic)]);
        assert!(!Marks::become_others(&told("order"), &mut last) && last.is_empty());
        assert!(Marks::become_others(&told(PLACES_CHANGED), &mut last) && !last.is_empty());
    }
}
