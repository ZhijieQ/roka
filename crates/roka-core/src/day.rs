//! From when to when a day goes.

use std::ops::Range;

use jiff::{Timestamp, civil::Date, tz::TimeZone};

use crate::Reader;

/// The moments of a day in a time zone: from its first on, up to the first of the next and not that one. Where the clocks are
/// changed it is an hour shorter or longer, and in some places it begins at one. Of a month: from the start of its first day to
/// the end of its last.
pub fn day_in(day: Date, zone: &TimeZone) -> Range<Timestamp> {
    let begins = |day: Option<Date>| Some(day?.to_zoned_datetime(zone.clone()).ok()?.timestamp());
    begins(Some(day)).unwrap_or(Timestamp::MIN)
        ..begins(day.tomorrow().ok()).unwrap_or(Timestamp::MAX)
}

impl Reader {
    /// What day it is by the clock of the system (`APP_TIME_ZONE`). By that of a place:
    /// `db.calendar(Some(STORE.at(id))).await?.there(db.now()).date()`.
    pub fn today(&self) -> Date {
        self.context().zone.to_datetime(self.now()).date()
    }
    /// The moments of a day as the system counts them (`APP_TIME_ZONE`): `Order::placed_at.is_within(db.day(today))`.
    pub fn day(&self, day: Date) -> Range<Timestamp> {
        day_in(day, &self.context().zone)
    }
}

#[cfg(test)]
mod tests {
    use jiff::{civil::date, tz::TimeZone};

    use super::day_in;

    #[test]
    fn a_day_is_as_long_as_the_clocks_make_it() {
        for (zone, day, begins, hours) in [
            ("UTC", date(2026, 3, 29), "2026-03-29T00:00:00Z", 24),
            (
                "Asia/Shanghai",
                date(2026, 3, 1),
                "2026-02-28T16:00:00Z",
                24,
            ),
            // The clocks go on an hour, and back.
            (
                "Europe/Berlin",
                date(2026, 3, 29),
                "2026-03-28T23:00:00Z",
                23,
            ),
            (
                "Europe/Berlin",
                date(2026, 10, 25),
                "2026-10-24T22:00:00Z",
                25,
            ),
            // At midnight itself: the day begins at one.
            (
                "Africa/Cairo",
                date(2026, 4, 24),
                "2026-04-23T22:00:00Z",
                23,
            ),
            // The hour after midnight comes twice: the day begins with the first.
            (
                "America/Havana",
                date(2026, 11, 1),
                "2026-11-01T04:00:00Z",
                25,
            ),
        ] {
            let zone = TimeZone::get(zone).unwrap();
            let it = day_in(day, &zone);
            assert_eq!(it.start.to_string(), begins, "{zone:?}");
            assert_eq!(
                it.end.duration_since(it.start).as_hours(),
                hours,
                "{zone:?}"
            );
            assert_eq!(it.end, day_in(day.tomorrow().unwrap(), &zone).start);
        }
    }
}
