//! A part of what stands by its ids, the newest first: so many, behind a cursor or on both sides of a place.

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::{
    Reader, Record, Refusal, Result, Schema,
    cold::{Sought, Way},
    listing::{Both, behind, wrong},
};

/// How many there are at a time where nothing is said, and at most.
const PAGE: usize = 50;
const MOST: usize = 200;

/// Which part is asked for, as of a list that is read on and on.
#[derive(Debug, Default, Deserialize, Schema)]
pub struct PartAsked {
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    pub limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    pub cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    pub around: Option<String>,
}

/// Where a part begins.
#[derive(Clone, Copy, Debug)]
pub struct Begins {
    /// What is newer has this id or one above it, what is older one below.
    from: Uuid,
    goes: Goes,
    size: usize,
}

#[derive(Clone, Copy, Debug)]
enum Goes {
    Older,
    Newer,
    /// Both ways, from this one where one was named.
    Both(Option<Uuid>),
}

/// What is read at once: so many of those with an id below this one, the newest first; or of the others, the oldest first.
#[derive(Clone, Copy, Debug)]
pub struct Reads {
    pub newer: bool,
    pub from: Uuid,
    pub most: usize,
}

/// What was found, and where to go on where it stopped before it had found so many.
pub type Came<R> = (Vec<R>, Option<Uuid>);

#[derive(Debug, Serialize)]
pub struct Cut<R> {
    pub data: Vec<R>,
    /// Which of these is at the place it was asked for around.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<R: Schema> Schema for Cut<R> {
    fn schema() -> Json {
        json!({"type": "object", "required": ["data"], "additionalProperties": false, "properties": {
            "data": Vec::<R>::schema(),
            "at": {"type": "integer", "description": "Asked around a place: which of these it is, from 0 on; as many as there are where nothing comes after it."},
            "prev_cursor": {"type": "string", "description": "What comes right before these, in the same order; left out at the beginning."},
            "next_cursor": {"type": "string", "description": "Where it goes on; left out at the end."}
        }})
    }
}

/// Rows of a table without a kind of its own, by a statement that has a column `id`: its conditions, and no order.
#[derive(Clone, Copy)]
pub struct RowsOf<'a> {
    /// What is listed: a cursor is of that alone.
    pub list: &'a str,
    /// By which name they lie in blocks once they are old, and what they are looked for by there ([`crate::Sought::of`]).
    pub kind: &'a str,
    pub of: Option<Uuid>,
    pub sql: &'a str,
    pub with: &'a [&'a (dyn ToSql + Sync)],
}

fn above(id: Uuid) -> Uuid {
    Uuid::from_u128(id.as_u128().saturating_add(1))
}

impl Begins {
    /// What is to be read for it, each into one of what [`Reader::cut`] takes.
    pub fn reads(&self) -> impl Iterator<Item = Reads> {
        let (from, most) = (self.from, self.size + 1);
        let ways: &[bool] = match self.goes {
            Goes::Older => &[false],
            Goes::Newer => &[true],
            Goes::Both(_) => &[false, true],
        };
        ways.iter().map(move |&newer| Reads { newer, from, most })
    }

    /// Where it goes on from, for a note of what was asked: the id of the last that was seen, and whether to what is newer.
    pub fn goes_on(&self) -> Option<(Uuid, bool)> {
        match self.goes {
            Goes::Older => (!self.from.is_max()).then_some((self.from, false)),
            Goes::Newer => Some((Uuid::from_u128(self.from.as_u128().saturating_sub(1)), true)),
            Goes::Both(_) => None,
        }
    }
}

fn below(id: Uuid) -> Uuid {
    Uuid::from_u128(id.as_u128().saturating_sub(1))
}

impl Reader {
    /// The part of these that is asked for, the newest first.
    #[doc(hidden)]
    pub async fn part_of<R: Record>(
        &self,
        rows: RowsOf<'_>,
        asked: &PartAsked,
        id_of: impl Fn(&R) -> Uuid + Send + Sync,
    ) -> Result<Cut<R>> {
        let RowsOf {
            list,
            kind,
            of,
            sql,
            with,
        } = rows;
        let begins = self.begins_at(list, asked)?;
        let last = with.len() + 1;
        let mut came = Vec::new();
        for Reads { newer, from, most } in begins.reads() {
            let (way, after, on, down) = if newer {
                (Way::OldestFirst, below(from), ">", "")
            } else {
                (Way::NewestFirst, from, "<", " DESC")
            };
            let sql = format!(
                "SELECT * FROM ({sql}) part WHERE id {on} ${last} ORDER BY id{down} LIMIT {most}"
            );
            let sought = Sought {
                way,
                of,
                ..Sought::newest(kind, most).after(Some(after))
            };
            let place = |one: &R| (0, id_of(one));
            let (found, stopped) = self.in_order(sought, place, (&sql, with)).await?;
            came.push((found, stopped.map(|(_, id)| id)));
        }
        self.cut(list, begins, came, |one| Ok(id_of(one)))
    }

    /// `list` says what is listed: a cursor is of that alone.
    #[doc(hidden)]
    pub fn begins_at(&self, list: &str, asked: &PartAsked) -> Result<Begins> {
        let (from, goes) = match (&asked.around, &asked.cursor) {
            (Some(_), Some(_)) => return Err(wrong("cursor")),
            (Some(place), None) => {
                let one = place.parse::<Uuid>().ok();
                // What is there is the first of what comes behind the id above it.
                let from = one.map(above).or_else(|| behind(place));
                (from.ok_or_else(|| wrong("around"))?, Goes::Both(one))
            }
            (None, None) => (Uuid::max(), Goes::Older),
            (None, Some(cursor)) => match self.came_from(list, cursor) {
                Some((id, true)) => (above(id), Goes::Newer),
                Some((id, false)) => (id, Goes::Older),
                None => return Err(Refusal::new(400, "cursor_invalid").into()),
            },
        };
        let size = asked.limit.map_or(PAGE, usize::from).min(MOST);
        Ok(Begins { from, goes, size })
    }

    /// The part that begins there, of what was read for it. 404 around the id of one that is not among them.
    #[doc(hidden)]
    pub fn cut<R>(
        &self,
        list: &str,
        begins: Begins,
        came: Vec<Came<R>>,
        id_of: impl Fn(&R) -> Result<Uuid>,
    ) -> Result<Cut<R>> {
        let Begins { goes, size, .. } = begins;
        let mut came = came.into_iter();
        let mut next = || came.next().unwrap_or_default();
        let ((data, at, more_before, more_behind), before, behind) = match goes {
            Goes::Both(one) => {
                let ((there, behind), (newer, before)) = (next(), next());
                if one.is_some() && there.first().map(&id_of).transpose()? != one {
                    return Err(Refusal::not_found().into());
                }
                let both = Both::of(newer, there, size);
                let cut = (both.all, Some(both.at), both.more_before, both.more_behind);
                (cut, before, behind)
            }
            Goes::Older => {
                let (mut rows, stopped) = next();
                let more = rows.len() > size;
                rows.truncate(size);
                ((rows, None, false, more), None, stopped)
            }
            Goes::Newer => {
                let (mut rows, stopped) = next();
                let more = rows.len() > size;
                rows.truncate(size);
                rows.reverse();
                ((rows, None, more, false), stopped, None)
            }
        };
        let on = |last: Option<&R>, more: bool, stopped: Option<Uuid>, back: bool| {
            let last = last.filter(|_| more).map(&id_of).transpose()?;
            last.or(stopped)
                .map(|id| self.goes_on_at(list, id, back))
                .transpose()
        };
        let prev_cursor = on(data.first(), more_before, before, true)?;
        let next_cursor = on(data.last(), more_behind, behind, false)?;
        Ok(Cut {
            data,
            at,
            prev_cursor,
            next_cursor,
        })
    }
}
