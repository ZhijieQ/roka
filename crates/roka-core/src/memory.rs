use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use roka_database::Batch;
use uuid::Uuid;

use crate::{
    BOUNDS_CHANGED, Context, PLACES_CHANGED, RIGHTS_CHANGED, Reader, Result, SETTINGS_CHANGED,
    Topic, Tx, WORK_DAYS_CHANGED, error::ToldToAll,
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
    /// Who holds what ([`crate::Rights`]): its mark the database makes another by itself, whoever alters it.
    Rights,
    /// What is in each role: the same of its mark.
    Roles,
    Settings,
    WorkDays,
}

impl Memory {
    const ALL: [Self; 6] = [
        Self::Bounds,
        Self::Places,
        Self::Rights,
        Self::Roles,
        Self::Settings,
        Self::WorkDays,
    ];

    const fn topic(self) -> &'static str {
        match self {
            Self::Bounds => BOUNDS_CHANGED,
            Self::Places => PLACES_CHANGED,
            Self::Rights | Self::Roles => RIGHTS_CHANGED,
            Self::Settings => SETTINGS_CHANGED,
            Self::WorkDays => WORK_DAYS_CHANGED,
        }
    }
    const fn is_marked_by_itself(self) -> bool {
        matches!(self, Self::Rights | Self::Roles)
    }
    pub(crate) fn is_told(self, topics: &BTreeSet<Topic>) -> bool {
        let told = |topic: &Topic| topic.as_str().split('/').next() == Some(self.topic());
        topics.iter().any(told)
    }
    const fn column(self) -> &'static str {
        match self {
            Self::Bounds => "bounds",
            Self::Places => "places",
            Self::Rights => "rights",
            Self::Roles => "roles",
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
        "(SELECT ARRAY[bounds, places, rights, roles, settings, work_days] FROM roka.in_memory)";
    const ALONE: &str =
        "SELECT ARRAY[bounds, places, rights, roles, settings, work_days] FROM roka.in_memory";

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
        let [bounds, places, rights, roles, settings, work_days] = self.0;
        match what {
            Memory::Bounds => bounds,
            Memory::Places => places,
            Memory::Rights => rights,
            Memory::Roles => roles,
            Memory::Settings => settings,
            Memory::WorkDays => work_days,
        }
    }

    pub(crate) fn become_others(topics: &BTreeSet<Topic>, last: &mut Batch) -> bool {
        let altered = Memory::ALL.into_iter().filter(|what| what.is_told(topics));
        let (by_itself, altered): (Vec<_>, Vec<_>) =
            altered.partition(|what| what.is_marked_by_itself());
        if altered.is_empty() {
            return !by_itself.is_empty();
        }
        Self::are_others(altered, last);
        true
    }
    fn are_others(altered: impl IntoIterator<Item = Memory>, last: &mut Batch) {
        let altered: Vec<_> = altered
            .into_iter()
            .map(|what| format!("{} = gen_random_uuid()", what.column()))
            .collect();
        let sql = format!("UPDATE roka.in_memory SET {}", altered.join(", "));
        last.change("what is kept in memory", Some(1), sql, Vec::new());
    }
}

impl Tx {
    /// All that is kept in memory was altered, or may have been, in ways that say nothing of it: every mark becomes another.
    #[doc(hidden)]
    pub fn altered_all_in_memory(&self) {
        let seen = self.caller().seen.clone();
        self.with_commit(|last| {
            Marks::are_others(Memory::ALL, last);
            last.after(move || {
                if let Some(seen) = seen {
                    seen.are_over();
                }
            });
        });
    }
}

impl Context {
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
#[doc(hidden)]
pub struct InMemory<T> {
    kept: Arc<Mutex<Option<Kept<T>>>>,
    turn: tokio::sync::Mutex<Option<(Instant, ToldToAll)>>,
}

struct Kept<T> {
    mark: Uuid,
    since: Instant,
    it: Arc<T>,
}

impl<T> Default for InMemory<T> {
    fn default() -> Self {
        Self {
            kept: Arc::default(),
            turn: tokio::sync::Mutex::default(),
        }
    }
}

impl<T> InMemory<T> {
    pub(crate) fn get(&self, mark: Uuid) -> Option<Arc<T>> {
        let state = locked(&self.kept);
        let kept = state.as_ref()?;
        (kept.mark == mark && kept.since.elapsed() < OLDEST).then(|| kept.it.clone())
    }

    /// As it is for who has seen this mark in the database: what is kept, or what `read` finds from now on.
    pub async fn as_marked(
        &self,
        mark: Uuid,
        read: impl AsyncFnOnce() -> Result<T>,
    ) -> Result<Arc<T>> {
        if let Some(kept) = self.get(mark) {
            return Ok(kept);
        }
        let came = Instant::now();
        let mut turn = self.turn.lock().await;
        if let Some(kept) = self.get(mark) {
            return Ok(kept);
        }
        if let Some((_, why)) = turn.as_ref().filter(|(ended, _)| *ended >= came) {
            return Err(why.again());
        }
        *turn = None;
        let since = Instant::now();
        match read().await {
            Ok(it) => {
                let it = Arc::new(it);
                keep(&self.kept, mark, since, it.clone());
                Ok(it)
            }
            Err(error) => {
                let why = ToldToAll::from(error);
                let told = why.again();
                *turn = Some((Instant::now(), why));
                Err(told)
            }
        }
    }
}

fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

fn keep<T>(kept: &Mutex<Option<Kept<T>>>, mark: Uuid, since: Instant, it: Arc<T>) {
    *locked(kept) = Some(Kept { mark, since, it });
}

impl Reader {
    async fn marks(&self) -> Result<Marks> {
        if let Some(marks) = self.own_marks() {
            return Ok(marks);
        }
        let marks = Marks::alone(&self.rows_as_they_are(Marks::ALONE, &[]).await?)?;
        self.keep_marks(marks);
        Ok(marks)
    }

    /// The mark of one of them as this goes by it, for who keeps in memory by himself what is told by its topic.
    pub async fn mark_of(&self, what: Memory) -> Result<Uuid> {
        Ok(self.marks().await?.of(what))
    }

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
    pub(crate) fn keep_in<T: Send + Sync + 'static>(
        &self,
        kept: &InMemory<T>,
        mark: Uuid,
        since: Instant,
        it: Arc<T>,
    ) {
        let kept = kept.kept.clone();
        self.once_true(move || keep(&kept, mark, since, it));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_counts_under_another_mark_nor_for_longer_than_the_longest() {
        let (kept, mark) = (InMemory::default(), Uuid::from_u128(1));
        keep(&kept.kept, mark, Instant::now(), Arc::new(1));
        assert_eq!(kept.get(mark), Some(Arc::new(1)));
        assert_eq!(kept.get(Uuid::from_u128(2)), None);
        let long_ago = Instant::now().checked_sub(OLDEST).unwrap();
        keep(&kept.kept, mark, long_ago, Arc::new(1));
        assert_eq!(kept.get(mark), None);
    }

    #[tokio::test]
    async fn who_waited_hears_why_it_was_not_read_and_who_comes_later_has_it_read() {
        let (kept, mark) = (InMemory::<i32>::default(), Uuid::from_u128(1));
        let tried = std::cell::Cell::new(0);
        let begun = Instant::now();
        let asks = || async {
            let read = async || {
                tried.set(tried.get() + 1);
                tokio::time::sleep(Duration::from_millis(100)).await;
                Err(anyhow::anyhow!("the database is away").into())
            };
            let no = kept.as_marked(mark, read).await.unwrap_err();
            (format!("{:#}", no.into_anyhow()), begun.elapsed())
        };
        let (one, two, three, four, five) = tokio::join!(asks(), asks(), asks(), asks(), asks());
        let all = [one, two, three, four, five];
        eprintln!("told after {:?}", all.each_ref().map(|(_, after)| after));
        assert!(
            all.iter()
                .all(|(why, _)| why.contains("the database is away"))
        );
        assert_eq!(tried.get(), 1);
        assert_eq!(
            kept.as_marked(mark, async || Ok(7)).await.unwrap(),
            Arc::new(7)
        );
    }

    #[test]
    fn a_mark_becomes_another_with_what_tells_of_it() {
        let mut last = Batch::default();
        let told = |topic: &str| BTreeSet::from([Topic::from(topic)]);
        assert!(!Marks::become_others(&told("order"), &mut last) && last.is_empty());
        assert!(Marks::become_others(&told(PLACES_CHANGED), &mut last) && !last.is_empty());
    }
}
