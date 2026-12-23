use std::{future::Future, ops::Deref, sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};

use crate::{AtWork, Context, Result, When};

type Work = Arc<dyn Fn(Due) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// Something that is done again and again while the system runs, by one instance at a time.
#[derive(Clone)]
pub struct Round {
    pub name: &'static str,
    pub when: When,
    /// So many times that were missed are made up for, each by itself; none: all of them by the last.
    pub each_missed: Option<usize>,
    work: Work,
}

impl std::fmt::Debug for Round {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Round")
            .field("name", &self.name)
            .field("when", &self.when)
            .finish_non_exhaustive()
    }
}

/// One of its times, in the hands of what does it: which one it is, and all of [`AtWork`].
#[derive(Clone, Debug)]
pub struct Due {
    at: Timestamp,
    day: Date,
    work: AtWork,
}

impl Due {
    /// When it was due. Where the system was down then, or it did not go well at first, that is some time ago: what is worked out for
    /// a day or a month goes by this, not by now.
    pub fn at(&self) -> Timestamp {
        self.at
    }
    /// The day it was due, in the time zone of the deployment.
    pub fn day(&self) -> Date {
        self.day
    }
}

impl Deref for Due {
    type Target = AtWork;
    fn deref(&self) -> &AtWork {
        &self.work
    }
}

impl Round {
    /// Every so long, the first time at once; by the clock of the system, and so never two at a time.
    pub fn every<F, Fut>(every: Duration, name: &'static str, work: F) -> Self
    where
        F: Fn(Due) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self::at(When::Every(every), name, work)
    }

    /// By the calendar: `When::Daily(time)` in the time zone of the deployment, `When::WorkingDays(time)` on the days the firm works.
    pub fn at<F, Fut>(when: When, name: &'static str, work: F) -> Self
    where
        F: Fn(Due) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            name,
            when,
            each_missed: None,
            work: Arc::new(move |due| Box::pin(work(due))),
        }
    }

    /// Each of its times is done by itself and in their order, also those missed while the system was down, `most` of them at the
    /// most: for what belongs to its day (the takings of a day, a report). One that goes wrong is tried until it goes well, and those
    /// after it wait for it. Without this the times that were missed are made up for by one, the last.
    #[must_use]
    pub fn each_missed(mut self, most: usize) -> Self {
        self.each_missed = Some(most.max(1));
        self
    }

    /// Its time after this one.
    pub fn after(&self, due: Timestamp, zone: &TimeZone) -> Timestamp {
        self.when.next(due, zone)
    }

    /// Those of its times that have come since `due`, that one too, so many of the last as are made up for (else [`MOST`]); and how many
    /// there were before these.
    pub fn since(
        &self,
        due: Timestamp,
        now: Timestamp,
        zone: &TimeZone,
    ) -> (Vec<Timestamp>, usize) {
        let most = self.each_missed.unwrap_or(MOST);
        let (mut first, mut left) = (due, 0);
        if let When::Every(every) = self.when {
            // Every few seconds, and down for a week: not one by one.
            let every = SignedDuration::try_from(every).unwrap_or(SignedDuration::from_hours(1));
            let gone = now.duration_since(due).as_millis() / every.as_millis().max(1);
            let over = gone
                .saturating_sub(i128::try_from(most).unwrap_or(i128::MAX) - 1)
                .max(0);
            left = usize::try_from(over).unwrap_or(usize::MAX);
            let by = i32::try_from(over).unwrap_or(i32::MAX);
            first = every.checked_mul(by).map_or(now, |by| due + by);
        }
        let mut all = std::collections::VecDeque::from([first]);
        let mut next = self.after(first, zone);
        while next <= now {
            all.push_back(next);
            if all.len() > most {
                all.pop_front();
                left += 1;
            }
            next = self.after(next, zone);
        }
        (all.into(), left)
    }

    /// Does it for this one of its times.
    pub async fn go(&self, cx: &Context, due: Timestamp) -> Result<()> {
        let day = cx.zone.to_datetime(due).date();
        let work = AtWork::new(cx, self.name, self.name);
        (self.work)(Due { at: due, day, work }).await
    }
}

/// As far as it is looked back for a day the firm works.
const MOST: usize = 31;
