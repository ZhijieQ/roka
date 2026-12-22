//! When something that is done again and again is due: every so long, or at a time of the day by the calendar of the deployment.

use jiff::{
    SignedDuration, Timestamp, ToSpan,
    civil::{Time, Weekday},
    tz::TimeZone,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// So long after the last time.
    Every(std::time::Duration),
    /// Each day at this time.
    Daily(Time),
    /// Each day the firm works, at this time, by its calendar as it is then ([`crate::Reader::is_working`]).
    WorkingDays(Time),
    /// Each week on this day at this time.
    Weekly(Weekday, Time),
    /// Each month on this day at this time; a day that the month does not have is its last.
    Monthly(i8, Time),
}

impl When {
    /// The first time it is due after `now`, in this time zone. A time the clock skips that day (summer time) is the first after
    /// it; one it has twice, the first of them.
    pub fn next(self, now: Timestamp, zone: &TimeZone) -> Timestamp {
        let here = now.to_zoned_datetime(zone.clone());
        let at = |day: jiff::civil::Date, time: Time| {
            day.to_datetime(time)
                .to_zoned_datetime(zone.clone())
                .map_or(now, |z| z.timestamp())
        };
        let date = here.date();
        let after = |t: Timestamp| t > now;
        match self {
            Self::Every(every) => {
                now + SignedDuration::try_from(every).unwrap_or(SignedDuration::from_hours(1))
            }
            Self::Daily(time) | Self::WorkingDays(time) => {
                let today = at(date, time);
                if after(today) {
                    today
                } else {
                    at(date.tomorrow().unwrap_or(date), time)
                }
            }
            Self::Weekly(weekday, time) => {
                let mut day = date;
                for _ in 0..8 {
                    if day.weekday() == weekday && after(at(day, time)) {
                        return at(day, time);
                    }
                    day = day.tomorrow().unwrap_or(day);
                }
                at(day, time)
            }
            Self::Monthly(nth, time) => {
                let mut first = date.first_of_month();
                for _ in 0..3 {
                    let last = first.last_of_month().day();
                    let day = first
                        .with()
                        .day(nth.clamp(1, last))
                        .build()
                        .unwrap_or(first);
                    if after(at(day, time)) {
                        return at(day, time);
                    }
                    first = first.checked_add(1.month()).unwrap_or(first);
                }
                at(first, time)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_due_by_the_calendar_of_the_zone() {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        let now: Timestamp = "2027-03-27T12:00:00Z".parse().unwrap();
        let three = Time::constant(3, 0, 0, 0);
        // The night the clocks go on: three is the first hour after them.
        assert_eq!(
            When::Daily(three).next(now, &zone).to_string(),
            "2027-03-28T01:00:00Z"
        );
        let two_thirty = Time::constant(2, 30, 0, 0);
        assert_eq!(
            When::Daily(two_thirty).next(now, &zone).to_string(),
            "2027-03-28T01:30:00Z"
        );
        assert_eq!(
            When::Weekly(Weekday::Monday, three)
                .next(now, &zone)
                .to_string(),
            "2027-03-29T01:00:00Z"
        );
        let leap: Timestamp = "2027-02-10T00:00:00Z".parse().unwrap();
        assert_eq!(
            When::Monthly(31, three).next(leap, &zone).to_string(),
            "2027-02-28T02:00:00Z"
        );
        assert_eq!(
            When::Monthly(1, three).next(leap, &zone).to_string(),
            "2027-03-01T02:00:00Z"
        );
    }
}
