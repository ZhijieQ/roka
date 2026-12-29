use jiff::Timestamp;
use roka_core::{
    CURSOR_LASTS, Context, Error, Fault, LONGEST_SEARCH, Leafing, ListQuery, MOST_COUNTED, Page,
    Reader, Refusal, Result, Schema, filter_parameter, parameter, written, wrong,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::{
    Cell, Elsewhere, Field, InCell, Rows,
    error::{Failure, Unfit},
    kind::Kind,
    statement::{Read, Select, Where},
};

const CURSOR: &str = "source list";

pub(crate) struct Filter {
    name: &'static str,
    column: &'static str,
    ranged: bool,
    optional: bool,
    written: fn() -> String,
    parse: fn(&str) -> Option<Cell>,
}

impl Filter {
    pub(crate) fn new<T, V: InCell + Schema>(by: Field<T, V>) -> Self {
        Self {
            name: by.name,
            column: by.column,
            ranged: V::RANGED,
            optional: <V as InCell>::OPTIONAL,
            written: || written(&V::schema()),
            parse: |said| V::parse(said).map(|value| value.cell()),
        }
    }

    fn says(&self, said: &str) -> Option<Where> {
        let not = said.starts_with('!');
        let (mut any, mut values) = (Vec::new(), Vec::new());
        for one in said.split(',') {
            let one = match (not, one.strip_prefix('!')) {
                (true, Some(one)) => one,
                (false, None) => one,
                _ => return None,
            };
            if one.is_empty() {
                if !self.optional {
                    return None;
                }
                any.push(Where::Empty(self.column));
            } else if let Some((from, to)) = one.split_once("..").filter(|_| self.ranged) {
                let end = |end: &str| match end {
                    "" => Some(None),
                    said => (self.parse)(said).map(Some),
                };
                let from = end(from)?.map(|from| Where::AtLeast(self.column, from));
                let to = end(to)?.map(|to| Where::AtMost(self.column, to));
                let both: Vec<_> = from.into_iter().chain(to).collect();
                if both.is_empty() {
                    return None;
                }
                any.push(Where::All(both));
            } else {
                values.push((self.parse)(one)?);
            }
        }
        if !values.is_empty() {
            any.push(Where::OneOf(self.column, values));
        }
        let any = Where::Any(any);
        Some(if not { any.not() } else { any })
    }
}

pub struct SortBy<T> {
    key: Key,
    of: std::marker::PhantomData<fn() -> T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    name: &'static str,
    column: &'static str,
    down: bool,
}

impl<T, V: InCell> Field<T, V> {
    fn sorts(self, down: bool) -> SortBy<T> {
        SortBy {
            key: Key {
                name: self.name,
                column: self.column,
                down,
            },
            of: std::marker::PhantomData,
        }
    }
    pub fn up(self) -> SortBy<T> {
        self.sorts(false)
    }
    pub fn down(self) -> SortBy<T> {
        self.sorts(true)
    }
}

#[derive(Default)]
pub(crate) struct Listing {
    filters: Vec<Filter>,
    sorts: Vec<Vec<Key>>,
    search: Vec<(&'static str, &'static str)>,
}

fn said(keys: &[Key], turned: bool) -> String {
    let one = |key: &Key| {
        let minus = if key.down == turned { "" } else { "-" };
        format!("{minus}{}", key.name)
    };
    keys.iter().map(one).collect::<Vec<_>>().join(",")
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    list: String,
    until: i64,
    last: Vec<Cell>,
}

impl Listing {
    pub(crate) fn filter(&mut self, filter: Filter) {
        assert!(
            self.filters.iter().all(|one| one.name != filter.name),
            "a list is narrowed by {} already",
            filter.name
        );
        assert!(
            !Leafing::NAMES.contains(&filter.name) && !["sort", "search"].contains(&filter.name),
            "a list is asked by {} for something else: give the field another name",
            filter.name
        );
        self.filters.push(filter);
    }
    pub(crate) fn sort<T>(&mut self, by: impl IntoIterator<Item = SortBy<T>>) {
        self.sorts.push(by.into_iter().map(|one| one.key).collect());
    }
    pub(crate) fn search(&mut self, name: &'static str, column: &'static str) {
        self.search.push((name, column));
    }

    pub(crate) fn parameters(&self) -> Vec<Json> {
        let mut all = Leafing::parameters();
        if !self.sorts.is_empty() {
            let each = self.sorts.iter();
            let names = each.flat_map(|keys| [said(keys, false), said(keys, true)]);
            let names: Vec<_> = names.collect();
            all.push(parameter(
                "sort",
                json!({"type": "string", "enum": names}),
                "With a minus from the last on. The largest id first where nothing is said.",
            ));
        }
        if !self.search.is_empty() {
            let names: Vec<_> = self.search.iter().map(|(name, _)| *name).collect();
            all.push(parameter(
                "search",
                json!({"type": "string", "maxLength": LONGEST_SEARCH}),
                format!("Words that have to be in {}.", names.join(" or ")),
            ));
        }
        all.extend(
            self.filters.iter().map(|one| {
                filter_parameter(one.name, &(one.written)(), one.ranged, one.optional, "")
            }),
        );
        all
    }

    pub(crate) fn asked<T: Elsewhere>(
        &self,
        db: &Reader,
        (source, kind): (&'static str, Kind),
        sees: Where,
        query: &ListQuery,
    ) -> Result<Asked> {
        let mut leafs = Leafing::default();
        let mut wanted = vec![sees];
        let mut order = Vec::new();
        for (name, value) in &query.0 {
            if leafs.hears(name, value)? {
                continue;
            }
            match name.as_str() {
                "search" if !self.search.is_empty() => {
                    if value.chars().count() > LONGEST_SEARCH || value.contains('\0') {
                        return Err(wrong(name));
                    }
                    let columns: Vec<_> = self.search.iter().map(|(_, column)| *column).collect();
                    let words = value.split_whitespace();
                    let words = words.map(|word| Where::Word(columns.clone(), word.to_owned()));
                    wanted.extend(words);
                }
                "sort" => order = self.order(value).ok_or_else(|| wrong(name))?,
                _ => {
                    let filter = self.filters.iter().find(|one| one.name == name);
                    let filter = filter.ok_or_else(|| {
                        Error::from(Refusal {
                            faults: vec![Fault::new(name, "unknown")],
                            ..Refusal::new(400, "query_invalid")
                        })
                    })?;
                    wanted.push(filter.says(value).ok_or_else(|| wrong(name))?);
                }
            }
        }
        let leafs = leafs.within_reach()?;
        if order.iter().all(|(column, _)| *column != T::ID) {
            let down = order.last().is_none_or(|(_, down)| *down);
            order.push((T::ID, down));
        }
        let list = name_of(db, source, T::NAME, query);
        let now = db.now();
        if let Some(cursor) = &leafs.cursor {
            let last = db.context().keys.back(CURSOR, cursor);
            let last = last.and_then(|last| serde_json::from_slice::<Cursor>(&last).ok());
            let last = last.filter(|last| last.list == list && last.until >= now.as_second());
            let last = last.ok_or_else(|| Refusal::new(400, "cursor_invalid"))?;
            let ends = order.iter().copied().zip(last.last);
            wanted.push(behind(kind, &ends.collect::<Vec<_>>()));
        }
        Ok(Asked {
            wanted: Where::All(wanted),
            order,
            leafs,
            list,
            now,
        })
    }

    fn order(&self, value: &str) -> Option<Vec<(&'static str, bool)>> {
        let ways = self.sorts.iter();
        let mut ways = ways.flat_map(|keys| [(keys, false), (keys, true)]);
        let (keys, turned) = ways.find(|(keys, turned)| said(keys, *turned) == value)?;
        let keys = keys.iter().map(|key| (key.column, key.down != turned));
        Some(keys.collect())
    }
}

fn name_of(db: &Reader, source: &str, kind: &str, query: &ListQuery) -> String {
    let said = query.0.iter();
    let said = said.filter(|(name, _)| !Leafing::NAMES.contains(&name.as_str()));
    let mut said: Vec<_> = said.collect();
    said.sort();
    let all = json!([source, kind, db.caller().account, said]);
    hex::encode(roka_guard::print_of([all.to_string().as_bytes()]))
}

fn behind(kind: Kind, ends: &[((&'static str, bool), Cell)]) -> Where {
    let ways = ends
        .iter()
        .enumerate()
        .map(|(nth, ((column, down), last))| {
            let before = ends.iter().take(nth);
            let mut all: Vec<_> = before
                .map(|((column, _), last)| Where::is(column, last.clone()))
                .collect();
            let empty_last = kind.empty_comes_last(*down);
            all.push(match (last, *down) {
                (Cell::Null, _) if empty_last => Where::Never,
                (Cell::Null, _) => Where::Empty(column).not(),
                (last, down) => {
                    let after = match down {
                        true => Where::Less(column, last.clone()),
                        false => Where::More(column, last.clone()),
                    };
                    match empty_last {
                        true => Where::Any(vec![after, Where::Empty(column)]),
                        false => after,
                    }
                }
            });
            Where::All(all)
        });
    Where::Any(ways.collect())
}

pub(crate) struct Asked {
    wanted: Where,
    order: Vec<(&'static str, bool)>,
    leafs: Leafing,
    list: String,
    now: Timestamp,
}

impl Asked {
    pub(crate) fn reads<T: Elsewhere>(&self) -> Vec<Read> {
        let mut select = Select::new(T::TABLE, T::COLUMNS, self.wanted.clone());
        select.order.clone_from(&self.order);
        let size = self.leafs.size;
        (select.limit, select.offset) = match self.leafs.page {
            Some(page) => (Some(size), (page - 1) * size),
            None => (Some(size + 1), 0),
        };
        let counts = self.leafs.page.is_some() && self.leafs.count;
        let count = counts.then(|| Read::Count {
            table: T::TABLE,
            wanted: self.wanted.clone(),
            most: MOST_COUNTED + 1,
        });
        [Read::Rows(select)].into_iter().chain(count).collect()
    }

    pub(crate) fn page<T: Elsewhere>(&self, cx: &Context, got: Vec<Rows>) -> Result<Page<T>> {
        let mut got = got.into_iter();
        let mut rows = got.next().unwrap_or_default();
        let size = usize::try_from(self.leafs.size).unwrap_or_default();
        let is_more = rows.rows.len() > size;
        rows.rows.truncate(size);
        let next = rows.rows.last().filter(|_| is_more);
        let next = next.map(|last| self.goes_on::<T>(cx, last)).transpose()?;
        let total = match got.next() {
            Some(count) => {
                let count = count.read::<(i64,)>().map_err(Failure::from)?;
                count.first().map(|(there,)| *there)
            }
            None => None,
        };
        let page = self.leafs.page;
        Ok(Page {
            data: rows.read::<T>().map_err(Failure::from)?,
            page,
            page_size: page.map(|_| self.leafs.size),
            total: total.map(|total| total.min(MOST_COUNTED)),
            total_is_capped: total.map(|total| total > MOST_COUNTED),
            at: None,
            prev_cursor: None,
            next_cursor: next,
            old: None,
            names: None,
        })
    }

    fn goes_on<T: Elsewhere>(&self, cx: &Context, last: &[Cell]) -> Result<String> {
        let had = self.order.iter().map(|(column, _)| {
            let at = T::COLUMNS.iter().position(|(_, one)| one == column);
            let cell = at.and_then(|at| last.get(at)).cloned();
            cell.ok_or_else(|| Unfit(format!("there is no column {column}")))
        });
        let cursor = Cursor {
            list: self.list.clone(),
            until: (self.now + CURSOR_LASTS).as_second(),
            last: had.collect::<Result<_, _>>().map_err(Failure::from)?,
        };
        let cursor = serde_json::to_vec(&cursor)?;
        Ok(cx.keys.lend(CURSOR, &cursor)?)
    }
}
