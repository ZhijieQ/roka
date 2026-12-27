//! When work is done: the days of the week that are worked and the hours of a day (settings, [`WORK_WEEK`] and [`WORK_HOURS`]), but
//! for the days that were filled in (a day off, a day of rest that is worked, a day with hours of its own). Each place may have its
//! own week, hours, days and clock; what it has none of it takes from the nearest it is within, and from what counts for all. No
//! country's holidays are in it, and nothing is fetched from anywhere: the people who run the system fill them in.

use std::{collections::BTreeMap, sync::Arc};

use jiff::{
    SignedDuration, Timestamp, ToSpan as _,
    civil::{Date, DateTime, Time, Weekday},
    tz::TimeZone,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PlaceAt, Reader, Result, Setting, SettingGroup, memory::InMemory};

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

const WORKING_TIME: SettingGroup = SettingGroup::new("working_time", "Working time");

/// Which days of the week are worked, for all or in one place.
pub const WORK_WEEK: Setting<Vec<WeekDay>> = Setting::new(
    "work_days.week",
    "The days of the week that are worked",
    || {
        use WeekDay::{Friday, Monday, Thursday, Tuesday, Wednesday};
        vec![Monday, Tuesday, Wednesday, Thursday, Friday]
    },
)
.fits(|week| !week.is_empty())
.in_group(WORKING_TIME);

/// A stretch of a day that is worked. One that ends no later than it begins ends on the next day (a night): from midnight to
/// midnight is all of the day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, crate::Schema)]
pub struct Stretch {
    pub from: Time,
    pub to: Time,
}

/// One of the usual stretches of a day: a pause at noon makes two of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, crate::Schema)]
pub struct WorkHours {
    pub from: Time,
    /// No later than `from`: on the next day.
    pub to: Time,
    /// Only on these days of the week, which then go by none that says no day; nothing: on every other that is worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<Vec<WeekDay>>,
}

/// From when to when a day is worked, for all or in one place.
pub const WORK_HOURS: Setting<Vec<WorkHours>> = Setting::new(
    "work_days.hours",
    "The hours of a day that are worked",
    || {
        vec![WorkHours {
            from: Time::constant(9, 0, 0, 0),
            to: Time::constant(18, 0, 0, 0),
            days: None,
        }]
    },
)
.fits(|hours| {
    let midnight = Time::midnight();
    hours.iter().any(|one| one.days.is_none())
        && hours.iter().all(|one| {
            (one.from != one.to || one.from == midnight)
                && one.days.as_ref().is_none_or(|days| !days.is_empty())
        })
})
.in_group(WORKING_TIME);

/// A day that was filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilledDay {
    pub works: bool,
    /// Its own hours, where it has not the usual ones (half a day).
    pub hours: Option<Vec<Stretch>>,
}

/// The days filled in for each place, and for all.
type Filled = BTreeMap<Option<(String, Uuid)>, BTreeMap<Date, FilledDay>>;

/// By which clock the places of a kind go: SQL that gives the name of its zone for the place `$1`, or nothing where it has none.
#[derive(Default)]
pub struct Clocks(pub BTreeMap<&'static str, &'static str>);

/// The days filled in, for all and for places, read from the database when one was changed.
#[derive(Default)]
pub struct WorkDays(InMemory<Filled>);

#[derive(crate::Record)]
struct Row {
    day: Date,
    working: bool,
    hours: Option<serde_json::Value>,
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
                "SELECT day, working, hours, place_kind, place_id FROM roka.work_day",
                &[],
            )
            .await?;
        let mut days = Filled::new();
        for row in rows {
            let at = row.place_kind.zip(row.place_id);
            let hours = row.hours.map(serde_json::from_value).transpose()?;
            let works = row.working;
            let one = FilledDay { works, hours };
            days.entry(at).or_default().insert(row.day, one);
        }
        Ok(self.0.keep_of(db, days))
    }
}

/// The calendar of a place, or of all, as it is now.
#[derive(Clone, Debug, PartialEq)]
pub struct Calendar {
    /// By which clock its hours and days go.
    pub zone: TimeZone,
    pub week: Vec<WeekDay>,
    pub hours: Vec<WorkHours>,
    /// The days that are not as the week has them, or are filled in all the same.
    pub filled: BTreeMap<Date, FilledDay>,
}

/// Further than this nobody looks for a working day: a calendar with none in ten years is filled in wrong.
const FURTHEST: i32 = 3660;

impl Calendar {
    /// Whether a day is worked, by what was filled in, else by the week.
    pub fn works(&self, day: Date) -> bool {
        let by_week = || self.week.iter().any(|w| w.is(day.weekday()));
        self.filled
            .get(&day)
            .map_or_else(by_week, |filled| filled.works)
    }

    /// The day that is the `n`th working day after `from`, counted from the next day; `from` itself where `n` is nought. None:
    /// there is none within ten years.
    pub fn after(&self, from: Date, n: u32) -> Option<Date> {
        self.nth(from, n, Date::tomorrow)
    }
    /// The day that is the `n`th working day before `to`, counted from the day before it; `to` itself where `n` is nought. None, as for
    /// [`Calendar::after`].
    pub fn before(&self, to: Date, n: u32) -> Option<Date> {
        self.nth(to, n, Date::yesterday)
    }
    fn nth(&self, from: Date, n: u32, next: fn(Date) -> Result<Date, jiff::Error>) -> Option<Date> {
        let mut day = from;
        let mut left = n;
        let mut looked = 0;
        while left > 0 {
            day = next(day).ok()?;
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

    /// What day and time it is there.
    pub fn there(&self, at: Timestamp) -> DateTime {
        self.zone.to_datetime(at)
    }

    /// The same time of the day on the `n`th working day after this moment's, by the clock there. None, as for [`Calendar::after`].
    pub fn days_after(&self, from: Timestamp, n: u32) -> Option<Timestamp> {
        let there = self.there(from);
        Some(self.moment(self.after(there.date(), n)?.to_datetime(there.time())))
    }

    /// The same time of the day on the `n`th working day before this moment's, by the clock there: when somebody is to be reminded of what
    /// ends then. None, as for [`Calendar::after`].
    pub fn days_before(&self, to: Timestamp, n: u32) -> Option<Timestamp> {
        let there = self.there(to);
        Some(self.moment(self.before(there.date(), n)?.to_datetime(there.time())))
    }

    /// This time of the day on the `n`th working day after this moment's; where `n` is nought, on this very day while that is a
    /// working day and it is still to come, and else on the next one. Always later than `from`. None, as for [`Calendar::after`].
    pub fn days_after_until(&self, from: Timestamp, n: u32, clock: Time) -> Option<Timestamp> {
        let today = self.there(from).date();
        let on = |day: Date| self.moment(day.to_datetime(clock));
        if n == 0 && self.works(today) && on(today) > from {
            return Some(on(today));
        }
        Some(on(self.after(today, n.max(1))?))
    }

    /// How many working days there are after this moment's day up to that of a later one, that one with them.
    pub fn days_between(&self, from: Timestamp, to: Timestamp) -> u32 {
        let (first, last) = (self.there(from).date(), self.there(to).date());
        first.tomorrow().map_or(0, |next| self.days(next, last))
    }

    /// How many working days there are from the first of these days to the last, both with them: how long somebody is away. None where the
    /// last is before the first.
    pub fn days(&self, first: Date, last: Date) -> u32 {
        let days = first.series(1.day()).take_while(|day| *day <= last);
        let worked = days.filter(|day| self.works(*day)).count();
        u32::try_from(worked).unwrap_or(u32::MAX)
    }

    /// When so much time was worked after `from`: outside the hours that are worked none passes. Where the last of it ends with a
    /// stretch, it is that moment, not the next that is worked. None: there is not so much within ten years.
    pub fn hours_after(&self, from: Timestamp, long: SignedDuration) -> Option<Timestamp> {
        let mut left = long;
        if !left.is_positive() {
            return Some(from);
        }
        for (begins, ends) in self.stretches(from)? {
            let here = ends.duration_since(begins);
            if left <= here {
                return Some(begins + left);
            }
            left -= here;
        }
        None
    }

    /// The moment from which on so much time is worked until `to`: outside the hours that are worked none passes. Where the first of it
    /// begins with a stretch, it is that moment, not the end of the one before. None: there was not so much within ten years.
    pub fn hours_before(&self, to: Timestamp, long: SignedDuration) -> Option<Timestamp> {
        if !long.is_positive() {
            return Some(to);
        }
        // Mostly within days; what is looked for further back is looked for from there.
        let mut days = 8;
        loop {
            let from = to.checked_sub(SignedDuration::from_hours(24 * i64::from(days)));
            let worked: Vec<_> = self.worked(from.ok()?, to).collect();
            let mut left = long;
            for (begins, ends) in worked.into_iter().rev() {
                let here = ends.duration_since(begins);
                if left <= here {
                    return Some(ends - left);
                }
                left -= here;
            }
            if days == FURTHEST {
                return None;
            }
            days = (days * 8).min(FURTHEST);
        }
    }

    /// How much time was worked from one moment to a later one; none where it is not later.
    pub fn worked_between(&self, from: Timestamp, to: Timestamp) -> SignedDuration {
        self.worked(from, to)
            .map(|(begins, ends)| ends.duration_since(begins))
            .sum()
    }
    /// The stretches that are worked from one moment to a later one.
    fn worked(
        &self,
        from: Timestamp,
        to: Timestamp,
    ) -> impl Iterator<Item = (Timestamp, Timestamp)> + '_ {
        let all = self.stretches(from).into_iter().flatten();
        all.take_while(move |(begins, _)| *begins < to)
            .map(move |(begins, ends)| (begins, ends.min(to)))
    }

    /// Whether this moment is one that is worked.
    pub fn is_open(&self, at: Timestamp) -> bool {
        let first = self.stretches(at).and_then(|mut all| all.next());
        first.is_some_and(|(begins, _)| begins == at)
    }

    /// The stretches that are worked from this moment on, in their order, none within another, for ten years; the first is cut off
    /// at `from`. None at the end of time.
    fn stretches(
        &self,
        from: Timestamp,
    ) -> Option<impl Iterator<Item = (Timestamp, Timestamp)> + '_> {
        // What began the day before may still go on (a night).
        let mut day = self.there(from).date().yesterday().ok()?;
        let days = std::iter::from_fn(move || {
            let this = day;
            day = day.tomorrow().ok()?;
            Some(this)
        });
        let mut upto = from;
        let each = days
            .take(usize::try_from(FURTHEST).unwrap_or_default())
            .flat_map(|day| self.of_day(day));
        Some(each.filter_map(move |(begins, ends)| {
            let begins = begins.max(upto);
            (begins < ends).then(|| {
                upto = ends;
                (begins, ends)
            })
        }))
    }

    /// The stretches of one day, in their order.
    fn of_day(&self, day: Date) -> Vec<(Timestamp, Timestamp)> {
        if !self.works(day) {
            return Vec::new();
        }
        let own = self.filled.get(&day).and_then(|one| one.hours.clone());
        let mut all: Vec<_> = own
            .unwrap_or_else(|| self.usual(day.weekday()))
            .into_iter()
            .map(|one| {
                let last = if one.to <= one.from {
                    day.tomorrow().unwrap_or(day)
                } else {
                    day
                };
                let begins = self.moment(day.to_datetime(one.from));
                // One the clocks have twice is worked both times.
                let ends = self
                    .zone
                    .to_ambiguous_zoned_datetime(last.to_datetime(one.to));
                (
                    begins,
                    ends.later()
                        .map_or(Timestamp::MAX, |zoned| zoned.timestamp()),
                )
            })
            .collect();
        all.sort_unstable();
        all
    }

    /// The hours of a day of the week that was filled in with none of its own.
    fn usual(&self, day: Weekday) -> Vec<Stretch> {
        let named = |one: &&WorkHours| one.days.iter().flatten().any(|d| d.is(day));
        let stretch = |one: &WorkHours| Stretch {
            from: one.from,
            to: one.to,
        };
        let of_it: Vec<_> = self.hours.iter().filter(named).map(stretch).collect();
        if !of_it.is_empty() {
            return of_it;
        }
        let any = self.hours.iter().filter(|one| one.days.is_none());
        any.map(stretch).collect()
    }

    /// The moment of a day and time there. One the clocks skip is as much later as they do; one they have twice, the first of them.
    fn moment(&self, at: DateTime) -> Timestamp {
        at.to_zoned_datetime(self.zone.clone())
            .map_or(Timestamp::MAX, |zoned| zoned.timestamp())
    }
}

/// What it says of a calendar in which nothing is found.
fn filled_in_wrong(what: impl std::fmt::Display) -> crate::Error {
    anyhow::anyhow!("no {what} within ten years: the calendar is filled in wrong").into()
}

impl Reader {
    /// The calendar as it is now: of a place (its own, else that of the nearest it is within, else what counts for all), or of
    /// all where none is said.
    pub async fn calendar(&self, at: Option<PlaceAt>) -> Result<Calendar> {
        let days: Arc<WorkDays> = self.context().shared()?;
        let days = days.now(self).await?;
        let mut filled = days.get(&None).cloned().unwrap_or_default();
        let mut zone = None;
        if let Some(at) = at {
            let mut near = vec![at.id];
            near.extend(self.context().places.above_in(self, at).await?);
            zone = self.clock_of(at.place.name, &near).await?;
            // The nearest last: it counts before what is further.
            for id in near.into_iter().rev() {
                let here = days.get(&Some((at.place.name.to_owned(), id)));
                filled.extend(here.into_iter().flatten().map(|(d, one)| (*d, one.clone())));
            }
        }
        Ok(Calendar {
            zone: zone.unwrap_or_else(|| self.context().zone.clone()),
            week: self.setting(&WORK_WEEK, at).await?,
            hours: self.setting(&WORK_HOURS, at).await?,
            filled,
        })
    }

    /// The zone of the first of these places that has one.
    async fn clock_of(&self, kind: &str, near: &[Uuid]) -> Result<Option<TimeZone>> {
        let clocks: Arc<Clocks> = self.context().shared()?;
        let Some(sql) = clocks.0.get(kind) else {
            return Ok(None);
        };
        let sql = format!(
            "SELECT ({})::text FROM unnest($1::uuid[]) WITH ORDINALITY AS near (id, nth) ORDER BY near.nth",
            sql.replace("$1", "near.id")
        );
        for row in self.rows_of(&sql, &[&near]).await? {
            // One that is known no more (a list of zones taken back) is none.
            if let Some(name) = row.try_get::<_, Option<String>>(0)?
                && let Ok(zone) = TimeZone::get(&name)
            {
                return Ok(Some(zone));
            }
        }
        Ok(None)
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
        let calendar = self.calendar(at).await?;
        let found = calendar.after(from, n);
        found.ok_or_else(|| filled_in_wrong(format_args!("{n} working days after {from}")))
    }

    /// When so much time was worked after a moment in a place, or by what counts for all: outside working hours none passes.
    pub async fn working_hours_after(
        &self,
        from: Timestamp,
        long: SignedDuration,
        at: Option<PlaceAt>,
    ) -> Result<Timestamp> {
        let calendar = self.calendar(at).await?;
        let found = calendar.hours_after(from, long);
        found.ok_or_else(|| filled_in_wrong(format_args!("{long:#} of work after {from}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn usual() -> Calendar {
        Calendar {
            zone: TimeZone::UTC,
            week: (WORK_WEEK.usual)(),
            hours: (WORK_HOURS.usual)(),
            filled: BTreeMap::new(),
        }
    }

    fn all_day(works: bool) -> FilledDay {
        FilledDay { works, hours: None }
    }

    fn stretch(from: i8, to: i8) -> Stretch {
        let at = |hour| Time::constant(hour, 0, 0, 0);
        Stretch {
            from: at(from),
            to: at(to),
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
    fn it_is_counted_back_as_it_is_forward() {
        let mut calendar = usual();
        let back = |calendar: &Calendar, to: i8, n: u32| {
            calendar.before(date(2026, 12, to), n).map(|d| d.day())
        };
        // Monday, Saturday, and none at all.
        assert_eq!(back(&calendar, 21, 2), Some(17));
        assert_eq!(back(&calendar, 26, 1), Some(25));
        assert_eq!(back(&calendar, 21, 0), Some(21));
        calendar.filled.insert(date(2026, 12, 18), all_day(false));
        assert_eq!(back(&calendar, 21, 2), Some(16));
        // Two working days before it ends, at the same time of the day.
        let ends: Timestamp = "2026-12-21T15:30:00Z".parse().unwrap();
        let reminded = calendar.days_before(ends, 2).unwrap();
        assert_eq!(reminded.to_string(), "2026-12-16T15:30:00Z");
        // Two hours of work before ten on Monday: the Thursday before, for Friday is off.
        let ten: Timestamp = "2026-12-21T10:00:00Z".parse().unwrap();
        let begins = calendar.hours_before(ten, SignedDuration::from_hours(2));
        assert_eq!(begins.unwrap().to_string(), "2026-12-17T17:00:00Z");
        assert_eq!(calendar.hours_before(ten, SignedDuration::ZERO), Some(ten));
        // Longer than the days one looks at first.
        let long = SignedDuration::from_hours(9 * 100);
        let begins = calendar.hours_before(ten, long).unwrap();
        assert_eq!(calendar.worked_between(begins, ten), long);
        calendar.week.clear();
        calendar.filled.clear();
        assert_eq!(calendar.hours_before(ten, long), None);
        assert_eq!(calendar.before(date(2026, 12, 21), 1), None);
    }

    #[test]
    fn a_day_off_is_skipped_and_a_weekend_worked_counts() {
        let mut calendar = usual();
        calendar.filled.insert(date(2026, 12, 23), all_day(false));
        assert_eq!(on(&calendar, 22, 2), Some(25));
        calendar.filled.insert(date(2026, 12, 26), all_day(true));
        assert_eq!(on(&calendar, 25, 1), Some(26));
        assert!(!calendar.works(date(2026, 12, 23)));
        assert!(calendar.works(date(2026, 12, 26)));
    }

    #[test]
    fn a_calendar_without_working_days_is_no_endless_search() {
        let mut calendar = usual();
        let mut day = date(2027, 1, 1);
        for _ in 0..=FURTHEST {
            calendar.filled.insert(day, all_day(false));
            day = day.tomorrow().unwrap();
        }
        assert_eq!(calendar.after(date(2026, 12, 31), 1), None);
    }
    /// So many hours of work after a moment, and back again: what was worked between the two is as much.
    fn hours_on(calendar: &Calendar, from: &str, hours: i64) -> String {
        let from: Timestamp = from.parse().unwrap();
        let long = SignedDuration::from_hours(hours);
        let to = calendar.hours_after(from, long).unwrap();
        assert_eq!(calendar.worked_between(from, to), long, "{from} to {to}");
        // Back again it is the same, but for what was not worked at its beginning.
        let back = calendar.hours_before(to, long).unwrap();
        assert!(back >= from, "{to} back to {back}");
        assert_eq!(calendar.worked_between(from, back), SignedDuration::ZERO);
        assert_eq!(calendar.worked_between(back, to), long);
        to.to_string()
    }

    #[test]
    fn hours_are_counted_only_while_work_is_done() {
        let mut calendar = usual();
        // An hour before the end of a Friday: two hours into Monday.
        let friday = "2026-12-18T17:00:00Z";
        assert_eq!(hours_on(&calendar, friday, 3), "2026-12-21T11:00:00Z");
        // What ends with the day ends there, and what begins at night begins with the next.
        assert_eq!(hours_on(&calendar, friday, 1), "2026-12-18T18:00:00Z");
        assert_eq!(
            hours_on(&calendar, "2026-12-18T23:00:00Z", 1),
            "2026-12-21T10:00:00Z"
        );
        // A pause at noon, half a Monday, and a Saturday that is worked.
        let two = |from, to, days: Option<Vec<WeekDay>>| {
            let Stretch { from, to } = stretch(from, to);
            WorkHours { from, to, days }
        };
        calendar.hours = vec![two(9, 12, None), two(13, 18, None)];
        assert_eq!(
            hours_on(&calendar, "2026-12-18T11:00:00Z", 2),
            "2026-12-18T14:00:00Z"
        );
        let half = FilledDay {
            works: true,
            hours: Some(vec![stretch(9, 12)]),
        };
        calendar.filled.insert(date(2026, 12, 21), half);
        assert_eq!(hours_on(&calendar, friday, 5), "2026-12-22T10:00:00Z");
        calendar.filled.insert(date(2026, 12, 19), all_day(true));
        assert_eq!(hours_on(&calendar, friday, 5), "2026-12-19T14:00:00Z");
        // A Friday that has hours of its own has none of the others.
        calendar
            .hours
            .push(two(10, 11, Some(vec![WeekDay::Friday])));
        assert!(!calendar.is_open(friday.parse().unwrap()));
        assert!(calendar.is_open("2026-12-18T10:00:00Z".parse().unwrap()));
        assert!(!calendar.is_open("2026-12-18T11:00:00Z".parse().unwrap()));
    }

    #[test]
    fn a_night_and_stretches_that_overlap_are_counted_once() {
        let mut calendar = usual();
        let night = stretch(22, 6);
        let early = stretch(5, 10);
        calendar.hours = [night, early]
            .map(|Stretch { from, to }| WorkHours {
                from,
                to,
                days: None,
            })
            .to_vec();
        // From Monday ten at night to Tuesday ten in the morning, though both have five to six.
        assert_eq!(
            hours_on(&calendar, "2026-12-21T22:00:00Z", 12),
            "2026-12-22T10:00:00Z"
        );
        // Friday's night goes on into Saturday, which is not worked itself.
        assert_eq!(
            hours_on(&calendar, "2026-12-26T01:00:00Z", 6),
            "2026-12-28T06:00:00Z"
        );
        // From midnight to midnight is all of the day.
        calendar.hours.truncate(1);
        (calendar.hours[0].from, calendar.hours[0].to) = (Time::midnight(), Time::midnight());
        assert_eq!(
            hours_on(&calendar, "2026-12-21T12:00:00Z", 24),
            "2026-12-22T12:00:00Z"
        );
    }

    #[test]
    fn hours_go_by_the_clock_of_the_place_also_where_it_is_changed() {
        let mut calendar = usual();
        calendar.zone = TimeZone::get("Asia/Tokyo").unwrap();
        // Six in the evening there.
        assert_eq!(
            hours_on(&calendar, "2026-12-21T09:00:00Z", 1),
            "2026-12-22T01:00:00Z"
        );
        calendar.zone = TimeZone::get("Europe/Berlin").unwrap();
        calendar.week.push(WeekDay::Sunday);
        calendar.hours[0].from = Time::midnight();
        calendar.hours[0].to = Time::midnight();
        // The day the clocks go on has 23 hours, whatever they show.
        assert_eq!(
            hours_on(&calendar, "2027-03-27T23:00:00Z", 24),
            "2027-03-28T23:00:00Z"
        );
        // Two working days on, at the same time by the clock there.
        let friday: Timestamp = "2027-03-26T09:00:00Z".parse().unwrap();
        let on = calendar.days_after(friday, 2).unwrap();
        assert_eq!(on.to_string(), "2027-03-29T08:00:00Z");
    }

    #[test]
    fn hours_that_are_worked_never_are_no_endless_search() {
        let mut calendar = usual();
        calendar.filled.insert(date(2027, 1, 1), all_day(false));
        calendar.hours.clear();
        let from: Timestamp = "2026-12-21T09:00:00Z".parse().unwrap();
        assert_eq!(
            calendar.hours_after(from, SignedDuration::from_hours(1)),
            None
        );
    }
}
