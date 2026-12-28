use std::{marker::PhantomData, sync::Arc};

use anyhow::anyhow;
use roka_calls::Twice;
use roka_core::{Access, Error, Event, ListQuery, Outcome, Page, Reader, Refusal, Result, Schema};
use roka_web::{Route, Visit};
use serde_json::{Map, Value as Json, json};

use crate::{
    About, Cell, Changes, Elsewhere, Field, Goes, InCell, MayWrite, OnlyLooks, Rows, Sight, SortBy,
    Source, Values, change,
    error::{Failure, Unfit},
    kind::Kind,
    listing::{Filter, Listing},
    look,
    statement::{Read, Select, Set, Text, Where, Write},
    there::There,
};

pub struct Records<T, W = OnlyLooks> {
    source: Source<W>,
    sees: Option<Sight<T>>,
    changes: Option<Sight<T>>,
    listing: Listing,
}

pub struct Condition {
    kind: Kind,
    wanted: Where,
}

impl Condition {
    pub fn behind(&self, with: Values) -> (String, Values) {
        let mut text = Text::behind(self.kind, with);
        text.condition(&self.wanted);
        (text.sql, text.with)
    }
}

async fn worked_out<T>(sight: Option<&Sight<T>>, db: &Reader) -> Result<Where> {
    match sight {
        Some(sight) => sight.worked_out(db).await,
        None => {
            if let Some(needed) = db.needs() {
                db.narrowed_by(needed);
            }
            Ok(Where::Never)
        }
    }
}

#[derive(Clone)]
struct Told<T> {
    row: T,
    cells: Vec<Cell>,
    holds: Vec<bool>,
}

fn told<T: Elsewhere>(rows: &Rows) -> Result<Option<Told<T>>, Failure> {
    let Some(row) = rows.read::<T>()?.into_iter().next() else {
        return Ok(None);
    };
    let mut cells = rows.rows.first().cloned().unwrap_or_default();
    let holds = cells.split_off(T::COLUMNS.len().min(cells.len()));
    let holds = holds.iter().map(|cell| bool::out_of(cell) == Some(true));
    Ok(Some(Told {
        row,
        holds: holds.collect(),
        cells,
    }))
}

fn is<T: Elsewhere>(id: &T::Id) -> Where {
    Where::is(T::ID, id.cell())
}

impl<T: Elsewhere, W: 'static> Records<T, W> {
    pub fn of(source: Source<W>) -> Self {
        Self {
            source,
            sees: None,
            changes: None,
            listing: Listing::default(),
        }
    }
    pub fn source(&self) -> About {
        self.source.about
    }
    #[must_use]
    pub fn seen_by(mut self, sight: Sight<T>) -> Self {
        self.sees = Some(sight);
        self
    }
    #[must_use]
    pub fn filter<V: InCell + Schema>(mut self, by: Field<T, V>) -> Self {
        self.listing.filter(Filter::new(by));
        self
    }
    #[must_use]
    pub fn sort_by(mut self, by: impl IntoIterator<Item = SortBy<T>>) -> Self {
        self.listing.sort(by);
        self
    }
    #[must_use]
    pub fn search<V: InCell>(mut self, by: Field<T, V>) -> Self {
        self.listing.search(by.name, by.column);
        self
    }

    pub async fn seen(&self, db: &Reader) -> Result<Condition> {
        Ok(Condition {
            kind: self.source.about.kind,
            wanted: worked_out(self.sees.as_ref(), db).await?,
        })
    }

    pub async fn one(&self, from: &impl Goes, id: &T::Id) -> Result<T> {
        let sees = worked_out(self.sees.as_ref(), &from.reader().await?).await?;
        let wanted = Where::All(vec![is::<T>(id), sees]);
        let read = [Read::Rows(Select::new(T::TABLE, T::COLUMNS, wanted))];
        look(from, self.source, |there: There| {
            let read = &read;
            async move {
                let rows = there.reads(read).await?.pop().unwrap_or_default();
                let one = told::<T>(&rows)?.ok_or_else(Refusal::not_found)?;
                Ok(one.row)
            }
        })
        .await
    }

    pub async fn page(&self, from: &impl Goes, query: &ListQuery) -> Result<Page<T>> {
        let db = from.reader().await?;
        let sees = worked_out(self.sees.as_ref(), &db).await?;
        let About { name, kind, .. } = self.source.about;
        let asked = self.listing.asked::<T>(&db, (name, kind), sees, query)?;
        drop(db);
        let reads = asked.reads::<T>();
        let cx = from.context();
        look(from, self.source, |there: There| {
            let (reads, asked) = (&reads, &asked);
            async move { asked.page(cx, there.reads(reads).await?) }
        })
        .await
    }

    pub fn list(self, path: &str, access: impl Into<Access>) -> Route
    where
        T: Schema,
    {
        let parameters = self.listing.parameters();
        let records = Arc::new(self);
        let handler = move |visit: Visit, query: ListQuery| {
            let records = records.clone();
            async move { records.page(&visit, &query).await }
        };
        let access = access.into();
        let route = roka_web::get(path, access, handler)
            .named(&format!("list_{}", T::NAME))
            .asked_with(parameters);
        match access {
            Access::Needs(_) => route.scoped(),
            Access::SignedIn | Access::Public => route,
        }
    }
}

pub struct Edit<T> {
    set: Vec<Set>,
    of: PhantomData<fn() -> T>,
}

impl<T: Elsewhere> Edit<T> {
    fn new() -> Self {
        Self {
            set: Vec::new(),
            of: PhantomData,
        }
    }
    pub fn set<V: InCell>(&mut self, field: Field<T, V>, value: V) -> &mut Self {
        self.set.retain(|(column, _)| *column != field.column);
        self.set.push((field.column, value.cell()));
        self
    }
}

struct Doing<'a, F> {
    from: &'a F,
    source: &'static str,
    kind: &'static str,
    op: &'static str,
    action: String,
}

type Changed<T> = (Option<Told<T>>, Option<Told<T>>);

impl<F: Goes> Doing<'_, F> {
    fn event<'a>(&self, action: &'a str, outcome: Outcome, id: Json) -> Event<'a> {
        let (source, kind, op) = (self.source, self.kind, self.op);
        Event {
            detail: Some(json!({"source": source, "kind": kind, "id": id, "op": op})),
            ..Event::new(action, outcome)
        }
    }

    async fn begins(&self, id: Json) -> Result<()> {
        let begun = format!("{}.begun", self.action);
        let event = self.event(&begun, Outcome::Done, id);
        let caller = self.from.who();
        self.from.context().recorded(&caller, event).await
    }

    async fn ends<T: Elsewhere>(&self, id: Json, done: Result<Changed<T>>) -> Result<T> {
        let (cx, caller) = (self.from.context(), self.from.who());
        match done {
            Ok((was, now)) => {
                let last = now.as_ref().or(was.as_ref());
                let id = last.map_or(id, |last| last.row.id().cell().in_words());
                let event = Event {
                    changes: Some(differ::<T>(was.as_ref(), now.as_ref())),
                    ..self.event(&self.action, Outcome::Done, id)
                };
                cx.record(&caller, event).await;
                let last = now.or(was).map(|last| last.row);
                last.ok_or_else(|| anyhow!("nothing was changed at {}", self.source).into())
            }
            Err(Error::Refused(mut no)) => {
                let codes = [&no.code, &no.reason, &no.permission];
                let codes = codes.into_iter().filter(|code| !code.is_empty());
                let event = Event {
                    codes: codes.cloned().collect(),
                    ..self.event(&self.action, Outcome::Refused, id)
                };
                cx.record(&caller, event).await;
                no.noted = true;
                Err(Error::Refused(no))
            }
            Err(failed) => {
                if !self.from.is_visit() {
                    let event = self.event(&self.action, Outcome::Failed, id);
                    cx.record(&caller, event).await;
                }
                Err(failed)
            }
        }
    }
}

fn differ<T: Elsewhere>(was: Option<&Told<T>>, now: Option<&Told<T>>) -> Json {
    let cell = |of: Option<&Told<T>>, at: usize| {
        let cell = of.and_then(|of| of.cells.get(at));
        cell.map_or(Json::Null, Cell::in_words)
    };
    let each = T::COLUMNS.iter().enumerate();
    let each = each.map(|(at, (field, _))| (*field, cell(was, at), cell(now, at)));
    let each = each.filter(|(_, was, now)| was != now);
    let each = each.map(|(field, was, now)| (field.to_owned(), Json::Array(vec![was, now])));
    each.collect::<Map<_, _>>().into()
}

fn not_his(permission: &str) -> Error {
    Refusal::not_allowed("out_of_scope", permission).into()
}

struct Rights {
    sees: Where,
    may: Where,
    permission: &'static str,
}

impl Rights {
    fn whether<T: Elsewhere>(&self, id: Cell, locks: bool) -> [Read; 1] {
        let mut select = Select::new(T::TABLE, T::COLUMNS, Where::is(T::ID, id));
        select.tells = vec![self.sees.clone(), self.may.clone()];
        select.locks = locks;
        [Read::Rows(select)]
    }

    async fn opens<T: Elsewhere>(
        &self,
        there: &Changes,
        id: &T::Id,
        expected: Option<i64>,
    ) -> Result<Told<T>> {
        let rows = there.reads(&self.whether::<T>(id.cell(), true)).await?;
        let was = rows.first().map(told::<T>).transpose()?.flatten();
        let was = was.filter(|was| was.holds.first() == Some(&true));
        let was = was.ok_or_else(Refusal::not_found)?;
        if was.holds.get(1) != Some(&true) {
            return Err(not_his(self.permission));
        }
        if let (Some(expected), Some(version)) = (expected, T::VERSION) {
            let at = T::COLUMNS.iter().position(|(_, column)| *column == version);
            let there = at.and_then(|at| was.cells.get(at)).and_then(i64::out_of);
            if there != Some(expected) {
                return Err(Refusal::conflict("changed_meanwhile").into());
            }
        }
        Ok(was)
    }

    async fn stands<T: Elsewhere>(&self, there: &Changes, id: Cell) -> Result<Told<T>> {
        let rows = there.reads(&self.whether::<T>(id, false)).await?;
        let now = rows.first().map(told::<T>).transpose()?.flatten();
        let gone = || Failure::from(Unfit("what was written is not there".to_owned()));
        let now = now.ok_or_else(gone)?;
        match now.holds.get(1) {
            Some(true) => Ok(now),
            _ => Err(not_his(self.permission)),
        }
    }
}

impl<T: Elsewhere> Records<T, MayWrite> {
    #[must_use]
    pub fn changed_by(mut self, sight: Sight<T>) -> Self {
        self.changes = Some(sight);
        self
    }

    async fn rights(&self, from: &impl Goes) -> Result<Rights> {
        let db = from.reader().await?;
        Ok(Rights {
            sees: worked_out(self.sees.as_ref(), &db).await?,
            may: worked_out(self.changes.as_ref(), &db).await?,
            permission: db.needs().map_or("", |needed| needed.name),
        })
    }

    fn expected(from: &impl Goes) -> Result<Option<i64>> {
        match (from.version(), T::VERSION) {
            (Some(_), None) => Err(Refusal::new(400, "if_match_unchecked").into()),
            (expected, _) => Ok(expected),
        }
    }

    fn doing<'a, F: Goes>(&self, from: &'a F, op: &'static str) -> Doing<'a, F> {
        Doing {
            from,
            source: self.source.about.name,
            kind: T::NAME,
            op,
            action: from.action().to_owned(),
        }
    }

    pub async fn add(
        &self,
        from: &impl Goes,
        twice: Twice<'_>,
        gives: impl Fn(&mut Edit<T>) + Send + Sync,
    ) -> Result<T> {
        Self::expected(from)?;
        let rights = self.rights(from).await?;
        let mut new = Edit::new();
        gives(&mut new);
        let given = new.set.iter().find(|(column, _)| *column == T::ID);
        let given = given.map(|(_, id)| id.clone());
        let id = given.as_ref().map_or(Json::Null, Cell::in_words);
        let write = Write::Insert {
            table: T::TABLE,
            id: T::ID,
            set: new.set,
        };
        let doing = self.doing(from, "insert");
        doing.begins(id.clone()).await?;
        let done = change(from, self.source, twice, |there: Changes| {
            let (rights, write, given) = (&rights, &write, &given);
            async move {
                let (_, made) = there.writes(write).await?;
                let none = || Failure::from(Unfit("it gives no id: say one".to_owned()));
                let id = given.clone().or(made).ok_or_else(none)?;
                Ok((None, Some(rights.stands::<T>(&there, id).await?)))
            }
        });
        doing.ends(id, done.await).await
    }

    pub async fn alter(
        &self,
        from: &impl Goes,
        twice: Twice<'_>,
        id: &T::Id,
        gives: impl Fn(&T, &mut Edit<T>) -> Result<()> + Send + Sync,
    ) -> Result<T> {
        let expected = Self::expected(from)?;
        let rights = self.rights(from).await?;
        let doing = self.doing(from, "update");
        doing.begins(id.cell().in_words()).await?;
        let done = change(from, self.source, twice, |there: Changes| {
            let (rights, gives) = (&rights, &gives);
            async move {
                let was = rights.opens::<T>(&there, id, expected).await?;
                let mut edit = Edit::new();
                gives(&was.row, &mut edit)?;
                if edit.set.iter().any(|(column, _)| *column == T::ID) {
                    return Err(anyhow!("the id of {} is not changed", T::NAME).into());
                }
                if edit.set.is_empty() {
                    return Ok((Some(was.clone()), Some(was)));
                }
                let write = Write::Update {
                    table: T::TABLE,
                    set: edit.set,
                    counts: T::VERSION,
                    wanted: is::<T>(id),
                };
                there.writes(&write).await?;
                let now = rights.stands::<T>(&there, id.cell()).await?;
                Ok((Some(was), Some(now)))
            }
        });
        doing.ends(id.cell().in_words(), done.await).await
    }

    pub async fn remove(&self, from: &impl Goes, twice: Twice<'_>, id: &T::Id) -> Result<T> {
        let expected = Self::expected(from)?;
        let rights = self.rights(from).await?;
        let doing = self.doing(from, "delete");
        doing.begins(id.cell().in_words()).await?;
        let done = change(from, self.source, twice, |there: Changes| {
            let rights = &rights;
            async move {
                let was = rights.opens::<T>(&there, id, expected).await?;
                let write = Write::Delete {
                    table: T::TABLE,
                    wanted: is::<T>(id),
                };
                there.writes(&write).await?;
                Ok((Some(was), None))
            }
        });
        doing.ends(id.cell().in_words(), done.await).await
    }
}
