use std::sync::Arc;

use serde::Serialize;
use serde_json::Value as Json;
use tokio_postgres::{
    Row,
    types::{FromSql, Type},
};

use super::{Filter, Key, Lies, Listing, Needs, Order, Sort, letter_pairs, searched, ways};
use crate::{
    Column, Field, Lettered, Params, Points, Reader, Resource, Result, Schema, Serial,
    field::{not_by_covered, not_by_ruled},
    label,
};

/// Which fields of the record it points to a list is narrowed, ordered and searched by ([`Listing::along`]).
pub struct ListAlong<O> {
    of: Ahead,
    filters: Vec<Filter>,
    sorts: Vec<Sort>,
    is: std::marker::PhantomData<fn() -> O>,
}

#[derive(Clone)]
pub(super) struct Ahead {
    /// The column that points.
    pub by: &'static str,
    /// It may point to nothing.
    pub optional: bool,
    pub table: &'static str,
    alias: String,
    stem: String,
    seen: fn(&Reader, &str, &mut Params) -> String,
    sees: fn(&Reader, &str, &str, &mut Params) -> Option<String>,
    whole: fn(&[&'static str]) -> Result<()>,
    uncovered: fn(&[&'static str]) -> Result<()>,
    /// The fields searched, each with whether it is a [`Serial`].
    pub search: Vec<(&'static str, bool)>,
}

struct There;
impl<'a> FromSql<'a> for There {
    fn from_sql(
        _: &Type,
        _: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}

pub(super) struct Far {
    pub of: Arc<Ahead>,
    pub field: &'static str,
    suffixes: &'static [&'static str],
    /// What it was in a row, for the cursor.
    pub had: fn(&Row, &str) -> Result<Json>,
}

impl<O: Resource> ListAlong<O> {
    fn from<T, V: Points<To = O> + Field>(by: Column<T, V>) -> Self {
        let stem = by.name.strip_suffix("_id").unwrap_or(by.name);
        Self {
            of: Ahead {
                by: by.name,
                optional: V::OPTIONAL,
                table: O::TABLE,
                alias: format!("list_{}", by.name),
                stem: format!("{stem}_"),
                seen: label::sees::<O>,
                sees: sees_of::<O>,
                whole: |names| not_by_ruled::<O>(names.iter().copied()),
                uncovered: |names| not_by_covered::<O>(names.iter().copied()),
                search: Vec::new(),
            },
            filters: Vec::new(),
            sorts: Vec::new(),
            is: std::marker::PhantomData,
        }
    }
    fn called(&self, field: &str) -> String {
        format!("{}{field}", self.of.stem)
    }
    /// By `?doc_no=…` on what points to a record by `doc_id`, as [`Listing::filter`] by a field of its own. Needs an index on the table
    /// of that kind.
    #[must_use]
    pub fn filter<V: Field + Schema>(mut self, by: Column<O, V>) -> Self {
        const {
            assert!(
                !V::REF,
                "a list is narrowed by the record it points to, not by what that one names in turn"
            );
        }
        let mut filter = Filter::new(by, Lies::Here);
        filter.name = self.called(by.name).into();
        self.filters.push(filter);
        self
    }
    /// By `?sort=doc_no`, or `-doc_no` from the last on; those that point to nothing he sees stand with those without it. Needs an index on
    /// the table of that kind.
    #[must_use]
    pub fn sort<V: Field + Schema + Serialize>(mut self, by: Column<O, V>) -> Self {
        let mut key = by.up().key;
        let name = self.called(by.name);
        let columns = V::SUFFIXES.iter().rev();
        key.columns = columns
            .map(|suffix| V::compared(&format!("{name}{suffix}")))
            .collect();
        key.name = name.into();
        key.dated = None;
        key.far = Some(Far {
            of: Arc::new(self.of.clone()),
            field: by.name,
            suffixes: V::SUFFIXES,
            had: |row, name| {
                let first = format!("{name}{}", V::SUFFIXES.first().unwrap_or(&""));
                if row.try_get::<_, Option<There>>(first.as_str())?.is_none() {
                    return Ok(Json::Null);
                }
                let mut nowhere = usize::MAX;
                Ok(serde_json::to_value(V::read(row, name, &mut nowhere)?)?)
            },
        });
        self.sorts.push(Sort(vec![key]));
        self
    }
    /// `?search=` finds what has a word here too. The fields that are searched, in this order, need one index on the table of that kind as
    /// [`Listing::search`] says: searched by the same ones as its own list, it is the same index.
    #[must_use]
    pub fn search<V: Lettered>(mut self, by: Column<O, V>) -> Self {
        self.of.search.push((by.name, V::SERIAL));
        self
    }
}

fn sees_of<O: Resource>(
    db: &Reader,
    alias: &str,
    name: &str,
    params: &mut Params,
) -> Option<String> {
    let mut rules = O::fields_seen().into_iter();
    let rule = rules.find(|rule| rule.name == name)?;
    let says = db.aside_at(&rule.who, &format!("{alias}."), params);
    (says != crate::rule::YES).then(|| format!("({says})"))
}

impl<T: Resource> Listing<T> {
    /// By fields of the record this column points to: `.along(Round::doc_id, |doc| doc.search(Doc::no).filter(Doc::party).sort(Doc::no))` finds
    /// the rounds of a record by its number, `?doc_no=…` and `?sort=doc_no`, without a copy of it in each. It is asked as it is now, and
    /// whoever does not see that record finds it as if nothing were pointed to.
    /// `column` needs an index that begins with it, and the fields those they would need in the list of that kind. Seen by the same rule
    /// ([`along`](crate::along) of the same column) it is about as quick as a copy; else an order by it looks at every one he sees.
    #[must_use]
    pub fn along<V: Points + Field>(
        mut self,
        column: Column<T, V>,
        by: impl FnOnce(ListAlong<V::To>) -> ListAlong<V::To>,
    ) -> Self {
        let ListAlong {
            of, filters, sorts, ..
        } = by(ListAlong::from(column));
        let of = Arc::new(of);
        let own = T::columns();
        let of_sorts = sorts
            .iter()
            .flat_map(|sort| sort.0.iter().map(|key| &key.name));
        for name in filters.iter().map(|one| &one.name).chain(of_sorts) {
            assert!(
                !own.iter().any(|one| *one == **name),
                "the list of {} is asked by {name} for what its {} points to, and has a field called so",
                T::NAME,
                column.name
            );
        }
        for mut filter in filters {
            filter.lies = Lies::Along(of.clone());
            self = self.narrowed_by(filter);
        }
        self.sorts.extend(sorts);
        self.along.push(of);
        self
    }
}

impl Ahead {
    fn seen<T: Resource>(&self, db: &Reader, params: &mut Params) -> Option<String> {
        db.watch_table(self.table);
        if T::visible().follows().contains(&self.by) {
            return None;
        }
        Some((self.seen)(db, &self.alias, params)).filter(|seen| seen != crate::rule::YES)
    }
    fn is<T: Resource>(&self, db: &Reader, so: Option<&str>, params: &mut Params) -> String {
        let Self {
            by, table, alias, ..
        } = self;
        let seen = self.seen::<T>(db, params);
        let all = [seen.as_deref(), so].into_iter().flatten();
        let all: String = all.map(|one| format!(" AND {one}")).collect();
        format!(
            "EXISTS (SELECT FROM {table} AS {alias} WHERE {alias}.id = {}.{by}{all})",
            T::TABLE
        )
    }
    pub fn needs(&self) -> Vec<(&'static str, Needs)> {
        let columns = self.searched("");
        let pairs = (!columns.is_empty()).then(|| Needs::Pairs(letter_pairs(&columns)));
        pairs.map(|one| (self.table, one)).into_iter().collect()
    }
    fn searched(&self, prefix: &str) -> Vec<String> {
        let each = self.search.iter().map(|(name, is_serial)| {
            let column = format!("{prefix}{name}");
            if *is_serial {
                Serial::compared(&column)
            } else {
                column
            }
        });
        each.collect()
    }
    fn has(&self, words: &str, params: &mut Params) -> String {
        let serials = self.search.iter().any(|(_, is_serial)| *is_serial);
        let columns = self.searched(&format!("{}.", self.alias));
        searched(&columns, true, serials, words, params)
    }
    /// What it is searched by, as it is asked for.
    pub fn searches(&self) -> impl Iterator<Item = String> {
        let each = self.search.iter();
        each.map(|(name, _)| format!("{}{name}", self.stem))
    }
}

impl Filter {
    pub(super) fn sql_along<T: Resource>(
        &self,
        db: &Reader,
        of: &Ahead,
        said: &str,
        params: &mut Params,
    ) -> Option<String> {
        let his = (of.sees)(db, &of.alias, self.column, params);
        let column = format!("{}.{}", of.alias, self.column);
        let is_so = (self.says)(&column, said, his.as_deref(), params)?;
        let so = of.is::<T>(db, Some(&format!("({})", is_so.any)), params);
        let speaks_of_empty = said.split(',').any(|one| one.is_empty() || one == "!");
        Some(match (is_so.not, speaks_of_empty) {
            (false, false) => so,
            (true, false) => format!("NOT {so}"),
            (false, true) => format!("({so} OR NOT {})", of.is::<T>(db, None, params)),
            (true, true) => format!("(NOT {so} AND {})", of.is::<T>(db, None, params)),
        })
    }
}

impl Order<'_> {
    pub(super) fn beside<T: Resource>(
        &self,
        db: &Reader,
        from: String,
        columns: String,
        params: &mut Params,
    ) -> (String, String) {
        let Some((key, far)) = self.by.iter().find_map(|k| Some((k, k.far.as_ref()?))) else {
            return (from, columns);
        };
        let Ahead {
            by, table, alias, ..
        } = &*far.of;
        let his = (far.of.sees)(db, alias, far.field, params);
        let fields = far.suffixes.iter().map(|suffix| {
            let column = format!("{alias}.{}{suffix}", far.field);
            let is = match &his {
                Some(his) => format!("CASE WHEN {his} THEN {column} END"),
                None => column,
            };
            format!("{is} AS {}{suffix}", key.name)
        });
        let fields = fields.collect::<Vec<_>>().join(", ");
        let seen = far.of.seen::<T>(db, params);
        let and = seen.map(|seen| format!(" AND {seen}")).unwrap_or_default();
        let how = if self.is_there::<T>(&far.of) {
            ""
        } else {
            "LEFT "
        };
        let names = far.suffixes.iter();
        let names = names.map(|suffix| format!(", {}{suffix}", key.name));
        let from = format!(
            "{from} {how}JOIN LATERAL (SELECT {fields} FROM {table} AS {alias} WHERE {alias}.id = {}.{by}{and}) AS beside_{by} ON true",
            T::TABLE
        );
        (from, format!("{columns}{}", names.collect::<String>()))
    }
    fn is_there<T: Resource>(&self, of: &Ahead) -> bool {
        !of.optional && T::visible().follows().contains(&of.by)
    }
    pub(super) fn may_be_empty<T: Resource>(&self, db: &Reader, key: &Key) -> bool {
        let far = key.far.as_ref().filter(|_| !key.optional);
        far.map_or(key.optional, |far| {
            let mut nothing = Params::default();
            !self.is_there::<T>(&far.of)
                || (far.of.sees)(db, &far.of.alias, far.field, &mut nothing).is_some()
        })
    }
}

impl Reader {
    pub(super) fn found_by<T: Resource>(
        &self,
        how: &Listing<T>,
        words: &str,
        params: &mut Params,
    ) -> String {
        let far: Vec<_> = how
            .along
            .iter()
            .filter(|of| !of.search.is_empty())
            .collect();
        match (how.search.is_empty(), far.as_slice()) {
            (_, []) => how.found_by(words, params),
            (true, [one]) => {
                let has = one.has(words, params);
                one.is::<T>(self, Some(&has), params)
            }
            _ => {
                let mut each = Vec::new();
                for word in words.split_whitespace() {
                    each.push(self.has_word(how, &far, word, params));
                }
                let all = format!("({})", each.join(" AND "));
                let also = (how.also)(words).filter(|_| !how.search.is_empty());
                match also.filter(|also| !also.trim().is_empty()) {
                    Some(_) => format!("({all} OR {})", how.found_by(words, params)),
                    None => all,
                }
            }
        }
    }
    fn has_word<T: Resource>(
        &self,
        how: &Listing<T>,
        far: &[&Arc<Ahead>],
        word: &str,
        params: &mut Params,
    ) -> String {
        let table = T::TABLE;
        let mut ways = Vec::new();
        if !how.search.is_empty() {
            let (columns, serials) = how.searched();
            let has = searched(&columns, true, serials, word, params);
            ways.push(format!("SELECT {table}.id FROM {table} WHERE {has}"));
        }
        for of in far {
            let Ahead {
                by,
                table: its,
                alias,
                ..
            } = &***of;
            let has = of.has(word, params);
            let and = of.seen::<T>(self, params);
            let and = and.map(|seen| format!(" AND {seen}")).unwrap_or_default();
            ways.push(format!(
                "SELECT {table}.id FROM {its} AS {alias} JOIN {table} ON {table}.{by} = {alias}.id WHERE {has}{and}"
            ));
        }
        format!("{table}.id IN ({})", ways.join(" UNION ALL "))
    }
    pub(super) fn begun_along<T: Resource>(&self, how: &Listing<T>) -> Result<()> {
        for of in &how.along {
            let is_its = |one: &Arc<Ahead>| one.by == of.by;
            let filters = how.filters.iter().filter_map(|filter| match &filter.lies {
                Lies::Along(one) if is_its(one) => Some(filter.column),
                Lies::Here | Lies::Within(_) | Lies::Along(_) => None,
            });
            let keys = how.sorts.iter().flat_map(|sort| &sort.0);
            let keys = keys.filter_map(|key| key.far.as_ref());
            let keys = keys.filter(|far| is_its(&far.of)).map(|far| far.field);
            (of.uncovered)(&filters.chain(keys).collect::<Vec<_>>())?;
            (of.whole)(&of.search.iter().map(|(name, _)| *name).collect::<Vec<_>>())?;
        }
        Ok(())
    }
}

pub(super) fn order_needs(own: &'static str, sort: &Sort) -> (&'static str, Needs) {
    let far = sort.0.iter().find_map(|key| key.far.as_ref());
    (
        far.map_or(own, |far| far.of.table),
        Needs::Order(ways(&sort.0)),
    )
}
