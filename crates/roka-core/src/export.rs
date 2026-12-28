//! A list as a file for a spreadsheet (CSV): all that he sees of what he asked for, read a part at a time as it is taken, so that it
//! is never whole in memory and holds no connection while somebody's line is slow.

use std::{borrow::Cow, sync::Arc};

use bytes::Bytes;
use futures_util::stream::{BoxStream, StreamExt, try_unfold};
use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Value as Json, json};

use crate::{
    Action, Caller, Context, Event, Kept, ListQuery, Listing, Outcome, Reader, Refusal, Resource,
    Result, Written, listing::wrong,
};

/// So many rows are read at once.
const PART: i64 = 1000;
/// What of a list has no meaning in a file of all of it.
const OF_PAGES: &[&str] = &[
    "page",
    "page_size",
    "count",
    "limit",
    "cursor",
    "around",
    "group",
    "each",
    "tells",
];

/// A file as it is made: its name and its bytes.
pub struct Exported {
    /// `orders 2026-12-23.csv`.
    pub name: String,
    pub bytes: BoxStream<'static, Result<Bytes>>,
}

/// A column of the file.
struct Column {
    field: &'static str,
    title: String,
    is: Is,
}

#[derive(Clone, Copy)]
enum Is {
    Whole,
    Moment,
    /// The amount of money or of a quantity, and what it is an amount of.
    Amount,
    Of,
}

impl Reader {
    /// All of a list that he sees and asked for, as a file; what the columns are called, and which there are, he says by
    /// `columns=code:Number,placed_at`. More rows than the list allows are refused before anything is sent. That he took it is in the
    /// audit, with how many and by which conditions.
    pub async fn export<T: Resource>(
        &self,
        how: &Arc<Listing<T>>,
        query: &ListQuery,
    ) -> Result<Exported> {
        let Some((name, most)) = how.exported else {
            return Err(Refusal::new(406, "not_exported").into());
        };
        let (mut said, mut asked) = (None, Vec::new());
        for (name, value) in &query.0 {
            match name.as_str() {
                "columns" => said = Some(value.as_str()),
                name if OF_PAGES.contains(&name) => return Err(wrong(name)),
                _ => asked.push((name.clone(), value.clone())),
            }
        }
        let columns = columns(&T::kept(), said).ok_or_else(|| wrong("columns"))?;
        let query = ListQuery(asked);
        let rows = self.count_listed(how, &query, i64::from(most)).await?;
        if rows > i64::from(most) {
            return Err(Refusal::new(422, "export_too_large").into());
        }
        let zone = self.zone_here().await?.zone;
        self.told_of(T::NAME, T::PERSONAL, &query, rows).await?;
        let day = zone.to_datetime(self.now()).date();
        let mut head = "\u{feff}".to_owned();
        line(&mut head, columns.iter().map(|c| c.title.clone()));
        let making = Making {
            cx: self.context().clone(),
            caller: self.caller().clone(),
            action: self.action().to_owned(),
            how: how.clone(),
            query,
            columns,
            zone,
            next: Next::Head(head),
        };
        Ok(Exported {
            name: format!("{name} {day}.csv"),
            bytes: try_unfold(making, Making::go_on).boxed(),
        })
    }

    /// Written down before the first row goes: where it cannot be, he gets none.
    async fn told_of(
        &self,
        kind: &str,
        personal: &[&str],
        query: &ListQuery,
        rows: i64,
    ) -> Result<()> {
        let mut event = Event::new("export", Outcome::Done);
        // What was searched for, and what is personal, stays out: the audit is kept after somebody has gone.
        let by = query.0.iter().map(|(name, value)| {
            let covered = name == "search" || personal.contains(&name.as_str());
            let value = if covered { "…" } else { value };
            (name.clone(), Json::from(value))
        });
        let by: serde_json::Map<_, _> = by.collect();
        event.detail = Some(json!({"of": kind, "list": self.action(), "rows": rows, "by": by}));
        self.context().recorded(self.caller(), event).await
    }
}

struct Making<T> {
    cx: Context,
    caller: Caller,
    action: String,
    how: Arc<Listing<T>>,
    query: ListQuery,
    columns: Vec<Column>,
    zone: TimeZone,
    next: Next,
}

enum Next {
    Head(String),
    /// Where it goes on; at first nowhere.
    Rows(Option<String>),
    Nothing,
}

impl<T: Resource> Making<T> {
    async fn go_on(mut self) -> Result<Option<(Bytes, Self)>> {
        let after = match std::mem::replace(&mut self.next, Next::Nothing) {
            Next::Nothing => return Ok(None),
            Next::Head(head) => {
                self.next = Next::Rows(None);
                return Ok(Some((head.into(), self)));
            }
            Next::Rows(after) => after,
        };
        // A look of its own for each part: what he takes slowly keeps no other from the database.
        let action = Action::new(self.action.clone());
        let db = Reader::for_reports(&self.cx, self.caller.clone(), action).await?;
        let part = db.list_on(&self.how, &self.query, after, PART).await?;
        // As it would be answered: what a row names stands there by what that is called, where he sees it.
        let rows = db.labelled(Written::of(&part.data)?).await?;
        let mut out = String::new();
        for one in serde_json::from_slice::<Vec<Json>>(&rows)? {
            let cells = self.columns.iter();
            line(
                &mut out,
                cells.map(|c| text(c.is, &one[c.field], &self.zone).unwrap_or_default()),
            );
        }
        if let Some(after) = part.next_cursor {
            self.next = Next::Rows(Some(after));
        }
        Ok(Some((out.into(), self)))
    }
}

/// The columns asked for: all, or `code:Number,placed_at`. None where there is no such one.
fn columns(kept: &[Kept], said: Option<&str>) -> Option<Vec<Column>> {
    let is = |nth: usize| {
        let one = &kept[nth];
        let (before, after) = (
            nth.checked_sub(1).and_then(|n| kept.get(n)),
            kept.get(nth + 1),
        );
        if before.is_some_and(|b| b.field == one.field) {
            Is::Of
        } else if after.is_some_and(|a| a.field == one.field) {
            Is::Amount
        } else if one.usual() == Some("timestamptz") {
            Is::Moment
        } else {
            Is::Whole
        }
    };
    let column = |nth: usize, title: &str| Column {
        field: kept[nth].field,
        title: title.to_owned(),
        is: is(nth),
    };
    let Some(said) = said else {
        let all = kept.iter().enumerate();
        return Some(all.map(|(nth, one)| column(nth, &one.column)).collect());
    };
    let one = |said: &str| {
        let (name, title) = said.split_once(':').unwrap_or((said, said));
        let nth = kept.iter().position(|one| one.column == name)?;
        Some(column(nth, title))
    };
    said.split(',').map(one).collect()
}

/// What stands in a cell; none where there is nothing.
fn text(is: Is, value: &Json, zone: &TimeZone) -> Option<String> {
    let plain = |value: &Json| match value {
        Json::Null => None,
        Json::String(text) => Some(text.clone()),
        Json::Bool(_) | Json::Number(_) | Json::Array(_) | Json::Object(_) => {
            Some(value.to_string())
        }
    };
    match (is, value) {
        (_, Json::Null) => None,
        (Is::Moment, Json::String(at)) => {
            let at: Timestamp = at.parse().ok()?;
            let here = zone.to_datetime(at);
            Some(here.strftime("%Y-%m-%d %H:%M:%S").to_string())
        }
        (Is::Amount, Json::Object(it)) => match (it.get("amount"), it.get("currency")) {
            (Some(Json::Number(amount)), Some(Json::String(currency))) => {
                Some(in_units(amount.as_i64()?, roka_values::decimals(currency)))
            }
            (amount, _) => plain(amount?),
        },
        (Is::Whole, Json::Object(it)) if it.contains_key("label") => plain(it.get("label")?),
        (Is::Of, Json::Object(it)) => plain(it.get("currency").or(it.get("unit"))?),
        (_, Json::Array(all)) => {
            let all: Vec<_> = all.iter().filter_map(plain).collect();
            Some(all.join("; "))
        }
        (_, other) => plain(other),
    }
}

/// 1250 of a currency with two decimals is 12.50.
fn in_units(amount: i64, decimals: u32) -> String {
    let sign = if amount < 0 { "-" } else { "" };
    let (amount, one) = (amount.unsigned_abs(), 10_u64.pow(decimals));
    if decimals == 0 {
        return format!("{sign}{amount}");
    }
    let width = decimals as usize;
    format!("{sign}{}.{:0width$}", amount / one, amount % one)
}

/// One line of the file, by RFC 4180.
fn line(out: &mut String, cells: impl Iterator<Item = String>) {
    for (nth, cell) in cells.enumerate() {
        if nth > 0 {
            out.push(',');
        }
        let cell = harmless(&cell);
        if cell.contains(['"', ',', '\n', '\r']) {
            out.push('"');
            out.push_str(&cell.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&cell);
        }
    }
    out.push_str("\r\n");
}

/// A cell that begins so is a formula to a spreadsheet, and what somebody typed in would be done on the computer of who opens the
/// file: with a ' before it it is a text. A number below zero is one.
fn harmless(cell: &str) -> Cow<'_, str> {
    let is_number = || {
        let digits = cell.strip_prefix('-').unwrap_or(cell);
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
    };
    if cell.starts_with(['=', '+', '-', '@', '\t', '\r']) && !is_number() {
        Cow::Owned(format!("'{cell}"))
    } else {
        Cow::Borrowed(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_does_nothing_where_it_is_opened() {
        let cells = [
            "=1+1",
            "+49 1",
            "-2+3",
            "@a",
            "-12.50",
            "a,b",
            "say \"hi\"",
            "",
            "two\nlines",
        ];
        let mut out = String::new();
        line(&mut out, cells.into_iter().map(str::to_owned));
        assert_eq!(
            out,
            "'=1+1,'+49 1,'-2+3,'@a,-12.50,\"a,b\",\"say \"\"hi\"\"\",,\"two\nlines\"\r\n"
        );
    }

    #[test]
    fn money_stands_in_whole_units() {
        assert_eq!(in_units(1250, 2), "12.50");
        assert_eq!(in_units(-5, 2), "-0.05");
        assert_eq!(in_units(1250, 0), "1250");
        assert_eq!(in_units(1250, 3), "1.250");
    }
}
