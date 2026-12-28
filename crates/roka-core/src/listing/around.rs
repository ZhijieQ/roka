//! What stands on both sides of a place in a list.

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use super::{
    Cursor, ListQuery, Listing, Look, Order, Page, Params, Place, Reached, Reader, Refusal,
    Resource, Result, Side, Wanted, among::Dated, take,
};

/// So many of what comes before a place, the nearest first, and of what is there and behind it: half of them before, more where
/// there are not enough on the other side.
pub(crate) struct Both<R> {
    pub all: Vec<R>,
    /// Which of them is at the place.
    pub at: usize,
    pub more_before: bool,
    pub more_behind: bool,
}

impl<R> Both<R> {
    pub fn of(mut before: Vec<R>, behind: Vec<R>, size: usize) -> Self {
        let from_there = behind.len().min(size - before.len().min(size / 2));
        let at = before.len().min(size - from_there);
        let (more_before, more_behind) = (before.len() > at, behind.len() > from_there);
        before.truncate(at);
        before.reverse();
        before.extend(behind.into_iter().take(from_there));
        Self {
            all: before,
            at,
            more_before,
            more_behind,
        }
    }
}

/// Below the id of all that was made behind the millisecond of this moment.
pub(crate) fn behind(moment: &str) -> Option<Uuid> {
    let at: Timestamp = moment.parse().ok()?;
    let next = at.checked_add(SignedDuration::from_millis(1)).ok()?;
    Some(roka_values::least(next))
}

impl Order<'_> {
    /// What comes from this value of the first field on, or only behind it, as conditions no two of which hold of the same. Of an order
    /// by nothing it is the moment one was made, or an id. `his`: that he sees that field.
    pub(super) fn from(
        &self,
        said: &str,
        with_it: bool,
        his: Option<&str>,
        params: &mut Params,
    ) -> Option<Vec<String>> {
        let Some(key) = self.by.first() else {
            let (how, id) = match (said.parse::<Uuid>(), self.id_down()) {
                (Ok(id), true) => (if with_it { "<=" } else { "<" }, id),
                (Ok(id), false) => (if with_it { ">=" } else { ">" }, id),
                (Err(_), down) => (if down { "<" } else { ">=" }, behind(said)?),
            };
            return Some(vec![format!("id {how} {}", params.add(id))]);
        };
        let columns = key.columns.iter().map(|column| match his {
            Some(his) => format!("CASE WHEN {his} THEN {column} END"),
            None => column.clone(),
        });
        let columns: Vec<_> = columns.collect();
        let down = key.down != self.from_the_end;
        let how = match (down, with_it) {
            (true, true) => "<=",
            (true, false) => "<",
            (false, true) => ">=",
            (false, false) => ">",
        };
        let there = (key.said)(said, params)?.join(", ");
        let mut ways = vec![format!("({}) {how} ({there})", columns.join(", "))];
        if key.optional && !down {
            ways.push(format!("{} IS NULL", columns.first()?));
        }
        Some(ways)
    }
}

impl Reader {
    pub(super) async fn around<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        asked: Wanted<'_, T>,
        said: &str,
    ) -> Result<Page<T>> {
        let list = self.name_of::<T>(query);
        let size = usize::try_from(asked.size).unwrap_or_default();
        let mut side = self.side(how, &asked).await?;
        let (mut one, mut is_old) = (Vec::new(), false);
        let places = match said.parse::<Uuid>() {
            Err(_) => [false, true].map(|with_it| Place::From {
                said: said.to_owned(),
                with_it,
            }),
            Ok(id) => {
                let row = self.one_listed(how, &asked, &side, id).await?;
                is_old = row.try_get("is old").unwrap_or(false);
                let there = self.place_of(&asked.order, &list, Some(&T::read(&row)?))?;
                one.push(row);
                [Place::At(there.clone()), Place::At(there)]
            }
        };
        let by_time = side.goes && asked.can.is_empty() && Dated::of(&asked.order).is_some();
        let among = by_time && (is_old || side.both || one.is_empty());
        let (mut stopped, mut old) = ([None, None], side.old(None)?);
        let orders = [asked.order.back(), asked.order];
        let mut halves = [Vec::new(), Vec::new()];
        if among {
            side = self.side_among(how, &asked, side).await?;
            old = side.old(None)?;
        }
        for (nth, place) in places.iter().enumerate() {
            if among {
                let got = self.among(how, (&asked, &side), orders[nth], place, size + 1);
                let got = got.await?;
                (halves[nth], stopped[nth]) = (got.rows, got.stopped);
            } else {
                let from = (orders[nth], Some(place));
                let (there, rows) = self
                    .rows_after(how, (&asked, &side), from, size + 1, None)
                    .await?;
                old = side.old(there)?;
                halves[nth] = rows;
            }
        }
        let [before, there] = halves;
        one.extend(there);
        let both = Both::of(before, one, size);
        let mut data: Vec<T> = Vec::new();
        take(&both.all, size, &mut data, &mut old)?;
        let [stopped_before, stopped_behind] = stopped;
        let (first, last) = (data.first(), data.last());
        let mut next_cursor = None;
        let prev_cursor = match among {
            true => {
                let behind = (last.filter(|_| both.more_behind), stopped_behind);
                next_cursor = self.lent_among(&asked.order, &list, false, behind)?;
                let before = (first.filter(|_| both.more_before), stopped_before);
                self.lent_among(&asked.order, &list, true, before)?
            }
            false => {
                if both.more_behind {
                    next_cursor = Some(self.lent(&self.place_of(&asked.order, &list, last)?)?);
                } else if let Some(next) = self.next_blocks::<T>(&side, None, 1).await?.first() {
                    old.reached = Some(next.until);
                    next_cursor = Some(self.lent(&Cursor {
                        pressed: Some(Reached::default()),
                        ..self.place_of::<T>(&asked.order, &list, None)?
                    })?);
                }
                let first = first.filter(|_| both.more_before);
                let place = first.map(|first| self.place_of(&asked.order, &list, Some(first)));
                let place = place.transpose()?;
                place
                    .map(|place| {
                        self.lent(&Cursor {
                            back: true,
                            ..place
                        })
                    })
                    .transpose()?
            }
        };
        Ok(Page {
            at: Some(both.at),
            prev_cursor,
            next_cursor,
            old: old.if_any(),
            ..Page::of(data)
        })
    }

    /// The row of this id, wherever it lies, where it is on the list as he asked for it; 404 where it is not, whyever.
    async fn one_listed<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
        side: &Side,
        id: Uuid,
    ) -> Result<tokio_postgres::Row> {
        self.undo(T::TABLE, &[id]).await?;
        let side = Side {
            goes: side.goes,
            both: asked.can.is_empty(),
            ..Side::default()
        };
        let mut params = Params::default();
        let wanted = self.wanted(how, asked, &mut params)?;
        let columns = side.columns::<T>(crate::field::select::<T>(self, &mut params, false, false));
        let wanted = side.narrowed::<T>(wanted, Look::Among(vec![id]), &mut params);
        let sql = format!("SELECT {columns} FROM {} WHERE {wanted}", side.from::<T>());
        let with: Vec<_> = params.refs().collect();
        let mut rows = self.rows_of(&sql, &with).await?;
        let row = rows.pop();
        Ok(row.ok_or_else(|| Refusal::unseen(T::NAME, [id]))?)
    }
}
