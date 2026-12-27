//! A list by a date from a place in it, what is old in its place among the rest: the blocks nearest the place are opened, and no more of
//! them than the rows that are asked for reach.

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde_json::Value as Json;
use tokio_postgres::Row;
use uuid::Uuid;

use super::{Cursor, Listing, Order, Params, Reader, Resource, Result, Side, Wanted, wrong};
use crate::cold::{BLOCKS_AT_ONCE, Look, Span};

/// After so many blocks it stops where it is, once it is behind the place it began at.
const FEW: usize = 8;
/// So many lie over one place only where a great many records have the same date.
const MOST: usize = 4 * BLOCKS_AT_ONCE;
/// Opened together, as those next to each other often hold one page.
const TOGETHER: usize = 2;

/// Where a list is entered.
pub(super) enum Place {
    /// Behind this one.
    At(Cursor),
    /// By a value of the first field it is ordered by, or a moment.
    From { said: String, with_it: bool },
}

/// How far a row or a block stands along the order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Along {
    Time(Timestamp),
    Id(Uuid),
}

/// What of a block says where it stands in an order.
pub(super) struct Dated {
    /// The date and what it is to the database; none: the id, by which the newest come first.
    column: Option<(&'static str, &'static str)>,
    down: bool,
}

impl Dated {
    /// None where the order is by no date, or by one that some have none of.
    pub fn of(order: &Order<'_>) -> Option<Self> {
        let Some(key) = order.by.first() else {
            return Some(Self {
                column: None,
                down: order.id_down(),
            });
        };
        let kind = key.dated.filter(|_| !key.optional)?;
        Some(Self {
            column: Some((key.name, kind)),
            down: key.down != order.from_the_end,
        })
    }
    fn read(&self, said: &str) -> Option<Along> {
        match self.column {
            None => said.parse().ok().map(Along::Id),
            Some((_, "date")) => {
                let day: Date = said.parse().ok()?;
                let day = TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0)).ok()?;
                Some(Along::Time(day))
            }
            Some(_) => said.parse().ok().map(Along::Time),
        }
    }
    fn comes_before(&self, one: Along, other: Along) -> bool {
        if self.down { one > other } else { one < other }
    }
    /// The ends of a block, the one that is met first and the other, as text.
    fn ends(&self) -> [String; 2] {
        let (low, high) = match self.column {
            None => ("b.low::text".to_owned(), "b.high::text".to_owned()),
            Some((column, _)) => (
                format!("b.dates->'{column}'->>0"),
                format!("b.dates->'{column}'->>1"),
            ),
        };
        if self.down { [high, low] } else { [low, high] }
    }
    fn kind(&self) -> &'static str {
        self.column.map_or("uuid", |(_, kind)| kind)
    }
}

/// Rows in their order, and where to go on if it stopped before it had as many as were asked for.
pub(super) struct Stretch {
    pub rows: Vec<Row>,
    pub stopped: Option<String>,
}

impl Reader {
    /// So many rows from a place on, what is old in its place among them.
    pub(super) async fn among<T: Resource>(
        &self,
        how: &Listing<T>,
        (asked, side): (&Wanted<'_, T>, &Side),
        order: Order<'_>,
        place: &Place,
        most: usize,
    ) -> Result<Stretch> {
        let dated = Dated::of(&order).ok_or_else(|| wrong("around"))?;
        let opens = side.spans.is_some();
        let start = match place {
            Place::At(there) => match dated.column {
                None => Some(Along::Id(there.id)),
                Some(_) => there
                    .by
                    .first()
                    .and_then(Json::as_str)
                    .and_then(|d| dated.read(d)),
            },
            Place::From { said, .. } => match dated.column {
                None => dated
                    .read(said)
                    .or_else(|| super::behind(said).map(Along::Id)),
                Some(_) => dated.read(said),
            },
        };
        let kind = side.of.as_deref().unwrap_or(T::NAME);
        let mut opened: Vec<i64> = Vec::new();
        loop {
            let make =
                |look: Look| self.stretch_of(how, (asked, side), order, Some(place), most, look);
            let (sql, params) = make(Look::Whole)?;
            let with: Vec<_> = params.refs().collect();
            let mut rows = self.rows_of(&sql, &with).await?;
            if !opens {
                return Ok(Stretch {
                    rows,
                    stopped: None,
                });
            }
            let far = match rows.last().filter(|_| rows.len() >= most) {
                None => None,
                Some(last) => self.along::<T>(&dated, last)?,
            };
            let spans = side.spans.as_deref().unwrap_or_default();
            let next = self
                .blocks_along(kind, spans, &dated, (start, far), &opened)
                .await?;
            let Some((_, edge)) = next.first() else {
                return Ok(Stretch {
                    rows,
                    stopped: None,
                });
            };
            let edge = edge.as_deref();
            let at = edge.and_then(|edge| dated.read(edge));
            let is_past = at
                .zip(start)
                .is_some_and(|(at, start)| dated.comes_before(start, at));
            if opened.len() >= MOST && !is_past {
                return Err(wrong("around"));
            }
            if opened.len() >= FEW && is_past {
                let mut settled = Vec::with_capacity(rows.len());
                for row in rows.drain(..) {
                    let along = self.along::<T>(&dated, &row)?;
                    if at
                        .zip(along)
                        .is_some_and(|(at, row)| dated.comes_before(row, at))
                    {
                        settled.push(row);
                    }
                }
                return Ok(Stretch {
                    rows: settled,
                    stopped: edge.map(str::to_owned),
                });
            }
            let ids: Vec<i64> = next.iter().take(TOGETHER).map(|(id, _)| *id).collect();
            self.undo_blocks(T::TABLE, &ids).await?;
            opened.extend(ids);
        }
    }

    fn along<T: Resource>(&self, dated: &Dated, row: &Row) -> Result<Option<Along>> {
        let one = T::read(row)?;
        let Some((column, _)) = dated.column else {
            return Ok(one.id().map(Along::Id));
        };
        let fields = serde_json::to_value(&one)?;
        let said = fields.get(column).and_then(Json::as_str);
        Ok(said.and_then(|said| dated.read(said)))
    }

    /// The blocks that may have something between these places, each with the end that is met first, the nearest first.
    async fn blocks_along(
        &self,
        kind: &str,
        spans: &[Span],
        dated: &Dated,
        (start, far): (Option<Along>, Option<Along>),
        but: &[i64],
    ) -> Result<Vec<(i64, Option<String>)>> {
        let mut params = Params::default();
        let is = dated.kind();
        let [first, last] = dated.ends();
        let mut all = vec![
            format!("b.kind = {}", params.add(kind.to_owned())),
            format!("b.id <> ALL ({})", params.add(but.to_vec())),
        ];
        all.extend(spans.iter().map(|span| span.sql(&mut params)));
        let mut end = |of: &str, how: &str, at: Along| {
            let at = match at {
                Along::Time(at) => at.to_string(),
                Along::Id(id) => id.to_string(),
            };
            let at = params.add(at);
            let at = match is {
                "date" => format!("({at}::text::timestamptz AT TIME ZONE 'UTC')::date"),
                _ => format!("{at}::text::{is}"),
            };
            // One that was written before its table had the date may have any.
            format!("({of} IS NULL OR ({of})::{is} {how} {at})")
        };
        let (on, back) = if dated.down {
            ("<=", ">=")
        } else {
            (">=", "<=")
        };
        if let Some(start) = start {
            all.push(end(&last, on, start));
        }
        if let Some(far) = far {
            all.push(end(&first, back, far));
        }
        let way = if dated.down { " DESC" } else { "" };
        let sql = format!(
            "SELECT b.id, {first} FROM roka_cold.block b WHERE {} ORDER BY ({first})::{is}{way} NULLS FIRST, b.id LIMIT {TOGETHER}",
            all.join(" AND ")
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let each = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        each.collect()
    }
}
