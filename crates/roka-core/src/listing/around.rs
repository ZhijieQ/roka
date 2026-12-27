//! What stands on both sides of a place in a list.

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use super::{
    Cursor, LAST_OLD, ListQuery, Listing, Order, Page, Params, Reader, Refusal, Resource, Result,
    Side, Wanted, stretch, wrong,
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
    /// by nothing it is the moment one was made.
    fn from(
        &self,
        said: &str,
        with_it: bool,
        his: &[Option<String>],
        params: &mut Params,
    ) -> Option<Vec<String>> {
        let Some(key) = self.by.first() else {
            let how = if self.id_down() { "<" } else { ">=" };
            return Some(vec![format!("id {how} {}", params.add(behind(said)?))]);
        };
        let columns = key.columns.iter().map(|column| match his.first() {
            Some(Some(his)) => format!("CASE WHEN {his} THEN {column} END"),
            _ => column.clone(),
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

/// Where a list is opened in its midst.
enum Place<'a> {
    At(Cursor),
    From(&'a str),
}

impl Reader {
    pub(super) async fn around<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        asked: Wanted<'_, T>,
        said: &str,
    ) -> Result<Page<T>> {
        let side = self.side(&asked)?;
        let list = self.name_of::<T>(query);
        let mut one = None;
        let place = match said.parse::<Uuid>() {
            Err(_) => Place::From(said),
            Ok(id) => {
                let row = self.one_listed(how, &asked, side, id).await?;
                let there = self.place_of(&asked.order, list.clone(), &T::read(&row)?)?;
                one = Some(row);
                Place::At(there)
            }
        };
        let mut batch = roka_database::Batch::default();
        for (name, order, with_it) in [
            ("before", asked.order.back(), false),
            ("behind", asked.order, true),
        ] {
            let mut params = Params::default();
            let wanted = self.wanted(how, &asked, &mut params)?;
            let his = self.sees_order::<T>(&order, &mut params);
            let ways = match &place {
                Place::At(there) => order.after(there, &his, &mut params),
                Place::From(value) => order.from(value, with_it, &his, &mut params),
            };
            let ways = ways.ok_or_else(|| wrong("around"))?;
            let columns =
                side.columns::<T>(crate::field::select::<T>(self, &mut params, false, false));
            let sql = stretch(
                (&columns, &side.from::<T>(), &wanted),
                &ways,
                &order,
                &params.add(asked.size + 1),
            );
            batch.read(name, sql, params.into_vec());
        }
        if !matches!(side, Side::OfNone) {
            batch.read("old", LAST_OLD, vec![Box::new(T::NAME)]);
        }
        let got = self.send_batch(batch).await?.into_iter();
        let mut got = got.map(roka_database::Got::rows);
        let before = got.next().unwrap_or_default();
        let mut behind: Vec<_> = one.into_iter().collect();
        behind.extend(got.next().unwrap_or_default());
        let size = usize::try_from(asked.size).unwrap_or_default();
        let both = Both::of(before, behind, size);
        let read = both.all.iter().map(T::read);
        let data = read.collect::<Result<Vec<T>, _>>()?;
        let last = match got.next().as_deref() {
            Some([row, ..]) => row.try_get(0)?,
            Some([]) | None => None,
        };
        let old = side.old(last, &both.all, &data)?;
        let to = |one: Option<&T>, more: bool, back: bool| {
            let one = one.filter(|_| more);
            one.map(|one| self.cursor(&asked.order, list.clone(), one, back))
                .transpose()
        };
        Ok(Page {
            at: Some(both.at),
            prev_cursor: to(data.first(), both.more_before, true)?,
            next_cursor: to(data.last(), both.more_behind, false)?,
            old,
            ..Page::of(data)
        })
    }

    /// The row of this id where it is on the list as he asked for it; 404 where it is not, whyever.
    async fn one_listed<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
        side: Side,
        id: Uuid,
    ) -> Result<tokio_postgres::Row> {
        let mut params = Params::default();
        let wanted = self.wanted(how, asked, &mut params)?;
        let columns = side.columns::<T>(crate::field::select::<T>(self, &mut params, false, false));
        let sql = format!(
            "SELECT {columns} FROM {} WHERE {wanted} AND {}.id = {}",
            side.from::<T>(),
            T::TABLE,
            params.add(id)
        );
        let with: Vec<_> = params.refs().collect();
        let mut rows = self.rows_of(&sql, &with).await?;
        Ok(rows.pop().ok_or_else(Refusal::not_found)?)
    }
}
