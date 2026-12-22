//! Which days are worked: those of the week that are (a setting, [`WORK_WEEK`]), but for the days that were filled in (a day off,
//! or a day of rest that is worked). Each place may have its own week and its own days; what it has none of it takes from the
//! nearest it is within, and from what counts for all. No country's holidays are in it, and nothing is fetched from anywhere: the
//! people who run the system fill them in.

use std::{collections::BTreeMap, sync::Arc};

use jiff::civil::{Date, Weekday};
use uuid::Uuid;

use crate::{PlaceAt, Reader, Result, Setting, memory::InMemory};

/// Where it is told that a day was filled in or taken back.
pub const WORK_DAYS_CHANGED: &str = "roka.work_days";

/// A day of the week, `monday` in a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, crate::Choice)]
pub enum WeekDay {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl WeekDay {
    fn is(self, day: Weekday) -> bool {
        self as i8 == day.to_monday_zero_offset()
    }
}

/// Which days of the week are worked, for all or in one place.
pub const WORK_WEEK: Setting<Vec<WeekDay>> = Setting::new(
    "work_days.week",
    "The days of the week that are worked",
    || {
        use WeekDay::{Friday, Monday, Thursday, Tuesday, Wednesday};
        vec![Monday, Tuesday, Wednesday, Thursday, Friday]
    },
)
.fits(|week| !week.is_empty());

/// The days filled in for each place, and for all.
type Filled = BTreeMap<Option<(String, Uuid)>, BTreeMap<Date, bool>>;

/// The days filled in, for all and for places, read from the database when one was changed.
#[derive(Default)]
pub struct WorkDays(InMemory<Filled>);

#[derive(crate::Record)]
struct Row {
    day: Date,
    working: bool,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
}

impl WorkDays {
    /// A day was changed: read anew before it is asked next.
    pub fn changed(&self) {
        self.0.changed();
    }

    async fn now(&self, db: &Reader) -> Result<Arc<Filled>> {
        if let Some(kept) = self.0.get() {
            return Ok(kept);
        }
        let rows: Vec<Row> = db
            .all(
                "SELECT day, working, place_kind, place_id FROM roka.work_day",
                &[],
            )
            .await?;
        let mut days = Filled::new();
        for row in rows {
            let at = row.place_kind.zip(row.place_id);
            days.entry(at).or_default().insert(row.day, row.working);
        }
        Ok(self.0.keep_of(db, days))
    }
}

/// The calendar of a place, or of all, as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calendar {
    pub week: Vec<WeekDay>,
    /// The days that are not as the week has them, or are filled in all the same.
    pub filled: BTreeMap<Date, bool>,
}

/// Further than this nobody looks for a working day: a calendar with none in ten years is filled in wrong.
const FURTHEST: i32 = 3660;

impl Calendar {
    /// Whether a day is worked, by what was filled in, else by the week.
    pub fn works(&self, day: Date) -> bool {
        let by_week = || self.week.iter().any(|w| w.is(day.weekday()));
        self.filled.get(&day).copied().unwrap_or_else(by_week)
    }

    /// The day that is the `n`th working day after `from`, counted from the next day; `from` itself where `n` is nought. None:
    /// there is none within ten years.
    pub fn after(&self, from: Date, n: u32) -> Option<Date> {
        let mut day = from;
        let mut left = n;
        let mut looked = 0;
        while left > 0 {
            day = day.tomorrow().ok()?;
            looked += 1;
            if looked > FURTHEST {
                return None;
            }
            if self.works(day) {
                left -= 1;
            }
        }
        Some(day)
    }
}

impl Reader {
    /// The calendar as it is now: of a place (its own, else that of the nearest it is within, else what counts for all), or of
    /// all where none is said.
    pub async fn calendar(&self, at: Option<PlaceAt>) -> Result<Calendar> {
        let days: Arc<WorkDays> = self.context().shared()?;
        let days = days.now(self).await?;
        let mut filled = days.get(&None).cloned().unwrap_or_default();
        if let Some(at) = at {
            let above = self.context().places.above_in(self, at).await?;
            // The nearest last: it counts before what is further.
            for id in above.into_iter().rev().chain([at.id]) {
                let here = days.get(&Some((at.place.name.to_owned(), id)));
                filled.extend(
                    here.into_iter()
                        .flatten()
                        .map(|(day, works)| (*day, *works)),
                );
            }
        }
        let week = self.setting(&WORK_WEEK, at).await?;
        Ok(Calendar { week, filled })
    }

    /// Whether a day is worked in a place, or by what counts for all, by the calendar as it is now.
    pub async fn is_working(&self, day: Date, at: Option<PlaceAt>) -> Result<bool> {
        Ok(self.calendar(at).await?.works(day))
    }

    /// The `n`th working day after `from` in a place, or by what counts for all, counted from the next day, by the calendar as it
    /// is now: what is written with a record stays as it was when the calendar changes later.
    pub async fn working_days_after(
        &self,
        from: Date,
        n: u32,
        at: Option<PlaceAt>,
    ) -> Result<Date> {
        self.calendar(at).await?.after(from, n).ok_or_else(|| {
            anyhow::anyhow!(
                "no {n} working days within ten years after {from}: the calendar is filled in wrong"
            )
            .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn usual() -> Calendar {
        Calendar {
            week: (WORK_WEEK.usual)(),
            filled: BTreeMap::new(),
        }
    }

    /// The day of December 2026 that is `n` working days after another of it.
    fn on(calendar: &Calendar, from: i8, n: u32) -> Option<i8> {
        calendar.after(date(2026, 12, from), n).map(|d| d.day())
    }

    #[test]
    fn the_week_counts_where_nothing_is_filled_in() {
        let mut calendar = usual();
        // Monday, Friday, Saturday
        assert_eq!(on(&calendar, 21, 2), Some(23));
        assert_eq!(on(&calendar, 25, 2), Some(29));
        assert_eq!(on(&calendar, 26, 2), Some(29));
        assert_eq!(on(&calendar, 21, 0), Some(21));
        // Where Friday and Saturday are the days of rest.
        use WeekDay::{Monday, Sunday, Thursday, Tuesday, Wednesday};
        calendar.week = vec![Sunday, Monday, Tuesday, Wednesday, Thursday];
        assert_eq!(on(&calendar, 24, 1), Some(27));
    }

    #[test]
    fn a_day_off_is_skipped_and_a_weekend_worked_counts() {
        let mut calendar = usual();
        calendar.filled.insert(date(2026, 12, 23), false);
        assert_eq!(on(&calendar, 22, 2), Some(25));
        calendar.filled.insert(date(2026, 12, 26), true);
        assert_eq!(on(&calendar, 25, 1), Some(26));
        assert!(!calendar.works(date(2026, 12, 23)));
        assert!(calendar.works(date(2026, 12, 26)));
    }

    #[test]
    fn a_calendar_without_working_days_is_no_endless_search() {
        let mut calendar = usual();
        let mut day = date(2027, 1, 1);
        for _ in 0..=FURTHEST {
            calendar.filled.insert(day, false);
            day = day.tomorrow().unwrap();
        }
        assert_eq!(calendar.after(date(2026, 12, 31), 1), None);
    }
}
