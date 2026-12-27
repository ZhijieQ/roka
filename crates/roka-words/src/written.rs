//! What goes into a text and is written another way in each language, or by another clock for each reader: a moment, a time of day, a
//! day, an amount. It is kept as what it is, and written when it is known who reads it, as the pages write it. How a language writes
//! them is a text too (`roka.format.…`): whoever adds a language says it there.

use std::collections::HashMap;

use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use roka_core::{ByZone, Id, Resource, Zone};
use roka_values::Money;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::{Text, Words};

/// Whom something is said to: his language, and the clock he goes by.
#[derive(Clone, Debug)]
pub struct To<'a> {
    pub language: &'a str,
    pub zone: Zone,
}

/// Somebody of whom only the language is known: a moment is said by UTC, and says so.
impl<'a> From<&'a str> for To<'a> {
    fn from(language: &'a str) -> Self {
        let zone = Zone {
            zone: TimeZone::UTC,
            by: ByZone::System,
        };
        Self { language, zone }
    }
}

const MOMENT: &str = "$moment";
const HOUR: &str = "$hour";
const DAY: &str = "$day";
const MONEY: &str = "$money";
const CALLED: &str = "$called";
const TEXT: &str = "$text";

/// What is said where somebody or something has no name any more.
const NAMELESS: &str = "roka.nameless";

/// The record a value names ([`Text::called`]).
fn record(value: &Json) -> Option<(String, Uuid)> {
    let it = value.get(CALLED)?;
    let id = it.get("id")?.as_str()?.parse().ok()?;
    Some((it.get("kind")?.as_str()?.to_owned(), id))
}

impl Text {
    /// A moment that goes into a text, by the clock of who reads it: 2 December 2026, 19:21.
    pub fn moment(at: Timestamp) -> Json {
        json!({MOMENT: at})
    }
    /// The time of day of a moment, by the clock of who reads it: 19:21.
    pub fn hour(at: Timestamp) -> Json {
        json!({HOUR: at})
    }
    /// A day that goes into a text: the same one for everybody.
    pub fn day(day: Date) -> Json {
        json!({DAY: day})
    }
    /// An amount that goes into a text: €1,478.80.
    pub fn money(money: &Money) -> Json {
        json!({MONEY: money})
    }
    /// What a record is called ([`Resource::label`]) at the moment it is said, not when it was written: whoever has another name since goes
    /// by that, whoever has none any more by none. Where notices are said ([`Text::with_names`]); whether the reader sees that record is not
    /// asked, for whoever writes this tells him of it.
    pub fn called<T: Resource>(id: Id<T>) -> Json {
        json!({CALLED: {"kind": T::NAME, "id": id}})
    }
    /// Another text that goes into this one, in the language of who reads it.
    pub fn within(text: &Self) -> Json {
        json!({TEXT: text})
    }

    /// The records it names, each by its kind and id.
    pub fn names(&self) -> Vec<(String, Uuid)> {
        let Self::Words { with, .. } = self else {
            return Vec::new();
        };
        let within = with.values().filter_map(inner);
        let within = within.flat_map(|text| text.names());
        with.values().filter_map(record).chain(within).collect()
    }
    /// The same with what those are called.
    #[must_use]
    pub fn with_names(self, called: &HashMap<(String, Uuid), String>) -> Self {
        let Self::Words { key, with } = self else {
            return self;
        };
        let each = with.into_iter().map(|(name, value)| {
            let it = record(&value).and_then(|one| called.get(&one));
            let value = match (it, inner(&value)) {
                (Some(it), _) => json!(it),
                (None, Some(text)) => Self::within(&text.with_names(called)),
                (None, None) => value,
            };
            (name, value)
        });
        Self::Words {
            key,
            with: each.collect(),
        }
    }
}

/// The text that goes into another ([`Text::within`]).
pub(crate) fn inner(value: &Json) -> Option<Text> {
    serde_json::from_value(value.get(TEXT)?.clone()).ok()
}

impl Words {
    /// What goes into a text, as whoever it is said to reads it.
    pub(crate) fn written(&self, to: &To<'_>, with: &Map<String, Json>) -> Map<String, Json> {
        with.iter()
            .map(|(name, value)| {
                let written = self
                    .write(to, value)
                    .map_or_else(|| value.clone(), Json::String);
                (name.clone(), written)
            })
            .collect()
    }

    fn write(&self, to: &To<'_>, value: &Json) -> Option<String> {
        let (what, value) = value.as_object().filter(|o| o.len() == 1)?.iter().next()?;
        let read = value.as_str();
        match what.as_str() {
            MOMENT => Some(self.moment(to, read?.parse().ok()?)),
            HOUR => Some(self.hour(to, read?.parse().ok()?)),
            DAY => Some(self.day(to.language, read?.parse().ok()?)),
            MONEY => serde_json::from_value(value.clone())
                .ok()
                .map(|money| self.money(to.language, &money)),
            CALLED => Some(self.say(to.language, NAMELESS, &Map::new())),
            TEXT => serde_json::from_value::<Text>(value.clone())
                .ok()
                .map(|text| text.say(self, to.clone())),
            // Only what sends it on its way opens it first.
            roka_core::SEALED => Some(roka_core::HIDDEN.to_owned()),
            _ => None,
        }
    }

    fn format(&self, language: &str, name: &str, with: &[(&str, String)]) -> String {
        let with = with
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Json::String(value.clone())))
            .collect();
        self.say(language, &format!("roka.format.{name}"), &with)
    }

    /// A moment as he reads it, where it does not go into a text of a key but onto a sheet, into a table: 2 December 2026, 19:21.
    pub fn moment(&self, to: &To<'_>, at: Timestamp) -> String {
        let here = at.to_zoned_datetime(to.zone.zone.clone());
        let (day, hour) = (self.day(to.language, here.date()), self.clock(to, &here));
        let said = self.format(to.language, "moment", &[("day", day), ("hour", hour)]);
        self.elsewhere(to, &here, said)
    }

    /// The time of day of a moment, as he reads it: 19:21.
    pub fn hour(&self, to: &To<'_>, at: Timestamp) -> String {
        let here = at.to_zoned_datetime(to.zone.zone.clone());
        self.elsewhere(to, &here, self.clock(to, &here))
    }

    fn clock(&self, to: &To<'_>, here: &ZonedDateTime) -> String {
        let (hour, minute) = (here.hour(), here.minute());
        let half = if hour < 12 { "am" } else { "pm" };
        self.format(
            to.language,
            "hour",
            &[
                ("hour", format!("{hour:02}")),
                ("hour12", ((hour + 11) % 12 + 1).to_string()),
                ("minute", format!("{minute:02}")),
                ("half", self.format(to.language, half, &[])),
            ],
        )
    }

    /// Where it is not his own clock, as far as is known, he is told which it is.
    fn elsewhere(&self, to: &To<'_>, here: &ZonedDateTime, said: String) -> String {
        if to.zone.by != ByZone::System {
            return said;
        }
        let zone = from_utc(here.offset().seconds());
        self.format(to.language, "elsewhere", &[("said", said), ("zone", zone)])
    }

    /// A day as a language writes it: 2 December 2026.
    pub fn day(&self, language: &str, day: Date) -> String {
        let months = self.format(language, "months", &[]);
        let name = months
            .split('|')
            .nth(usize::from(day.month().unsigned_abs()) - 1);
        self.format(
            language,
            "day",
            &[
                ("year", day.year().to_string()),
                ("month", name.unwrap_or_default().to_owned()),
                ("day", day.day().to_string()),
            ],
        )
    }

    /// An amount as the pages write it: its sign (or its code, where the language has no sign for it), and its digits by threes.
    pub fn money(&self, language: &str, money: &Money) -> String {
        let plain = money.text();
        let digits = plain.strip_prefix('-');
        let minus = if digits.is_some() { "-" } else { "" };
        let digits = digits.unwrap_or(&plain);
        let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
        let mut number = String::new();
        for (nth, digit) in whole.chars().enumerate() {
            if nth > 0 && (whole.len() - nth).is_multiple_of(3) {
                number.push_str(&self.format(language, "thousands", &[]));
            }
            number.push(digit);
        }
        if !part.is_empty() {
            number.push_str(&self.format(language, "point", &[]));
            number.push_str(part);
        }
        let signs = self.format(language, "signs", &[]);
        let sign = signs
            .split('|')
            .find_map(|one| {
                one.split_once(' ')
                    .filter(|(code, _)| *code == money.currency)
            })
            .map_or_else(
                || format!("{}\u{a0}", money.currency),
                |(_, sign)| sign.to_owned(),
            );
        self.format(
            language,
            "money",
            &[
                ("minus", minus.to_owned()),
                ("sign", sign),
                ("number", number),
            ],
        )
    }
}

/// What a clock is ahead of UTC: `UTC+1`, `UTC-3:30`, `UTC`.
fn from_utc(seconds: i32) -> String {
    let (hours, minutes) = (seconds.abs() / 3600, seconds.abs() / 60 % 60);
    let sign = if seconds < 0 { '-' } else { '+' };
    match (hours, minutes) {
        (0, 0) => "UTC".to_owned(),
        (_, 0) => format!("UTC{sign}{hours}"),
        _ => format!("UTC{sign}{hours}:{minutes:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(language: &str, zone: Zone, with: Json) -> String {
        let mut words = Words::new("en");
        words.add("en", &[("x", "{it}")]);
        Text::words("x", json!({"it": with})).say(&words, To { language, zone })
    }
    fn his(zone: &str) -> Zone {
        Zone {
            zone: TimeZone::get(zone).unwrap(),
            by: ByZone::Place,
        }
    }
    fn at(moment: &str) -> Timestamp {
        moment.parse().unwrap()
    }

    #[test]
    fn a_moment_is_said_by_the_clock_and_in_the_language_of_who_reads_it() {
        let late = at("2026-12-22T23:05:00Z");
        for (language, zone, moment, hour) in [
            ("zh", "Europe/Berlin", "2026年12月23日 00:05", "00:05"),
            ("en", "Europe/Berlin", "Dec 23, 2026, 12:05 AM", "12:05 AM"),
            ("en", "America/New_York", "Dec 22, 2026, 6:05 PM", "6:05 PM"),
        ] {
            assert_eq!(said(language, his(zone), Text::moment(late)), moment);
            assert_eq!(said(language, his(zone), Text::hour(late)), hour);
        }
    }

    #[test]
    fn by_a_clock_that_may_not_be_his_it_says_which() {
        let noon = at("2026-12-22T12:00:00Z");
        for (zone, zh, en) in [
            ("Asia/Shanghai", "20:00（UTC+8）", "8:00 PM (UTC+8)"),
            (
                "America/St_Johns",
                "08:30（UTC-3:30）",
                "8:30 AM (UTC-3:30)",
            ),
            ("UTC", "12:00（UTC）", "12:00 PM (UTC)"),
        ] {
            let zone = Zone {
                by: ByZone::System,
                ..his(zone)
            };
            assert_eq!(said("zh", zone.clone(), Text::hour(noon)), zh);
            assert_eq!(said("en", zone, Text::hour(noon)), en);
        }
    }

    #[test]
    fn a_day_and_an_amount_are_written_as_on_the_pages() {
        let day = Text::day("2026-12-02".parse().unwrap());
        assert_eq!(said("zh", his("UTC"), day.clone()), "2026年12月2日");
        assert_eq!(said("en", his("UTC"), day), "Dec 2, 2026");
        for (amount, currency, zh, en) in [
            (147_880, "EUR", "€1,478.80", "€1,478.80"),
            (-5, "USD", "-US$0.05", "-$0.05"),
            (1_234_567, "JPY", "JP¥1,234,567", "¥1,234,567"),
            (100_000, "CHF", "CHF\u{a0}1,000.00", "CHF\u{a0}1,000.00"),
        ] {
            let money = Text::money(&Money::new(amount, currency));
            assert_eq!(said("zh", his("UTC"), money.clone()), zh);
            assert_eq!(said("en", his("UTC"), money), en);
        }
    }

    #[test]
    fn it_is_escaped_in_html_and_what_is_none_of_these_stays_as_it_is() {
        let mut words = Words::new("en");
        words.add(
            "en",
            &[("x", "<b>{it}</b>"), ("roka.format.thousands", "<")],
        );
        let html = |with| Text::words("x", json!({"it": with})).say_html(&words, "en");
        assert_eq!(
            html(Text::money(&Money::new(100_000, "EUR"))),
            "<b>€1&lt;000.00</b>"
        );
        assert_eq!(html(json!({"$moment": 5})), "<b>{\"$moment\":5}</b>");
    }
}
