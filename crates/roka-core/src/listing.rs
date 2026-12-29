//! Many of a kind, as somebody may see them: by pages or on and on, narrowed, ordered and searched by what is allowed to.

use std::collections::{BTreeMap, VecDeque};

use jiff::{SignedDuration, Timestamp};
use roka_database::{Batch, Got, Param};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio_postgres::Row;
use uuid::Uuid;

use crate::{
    Column, Error, Fault, Field, Id, InList, Params, Part, Pointer, Reader, Record, Refusal,
    Resource, Result, Rule, Schema, Topic,
    cold::{BLOCKS_AT_ONCE, Look, Reached, Span, Touched, speaks_of},
    field::{not_by_covered, not_by_ruled, sees},
    hot_side,
    rule::NO,
    warm::{WarmLink, is_old},
    warm_side,
};

mod among;
mod around;
mod grouped;
mod leafing;
use among::Place;
pub(crate) use around::{Both, behind};
pub use grouped::{Group, Groups};
pub use leafing::{Leafing, filter_parameter, parameter};

/// So many a list gives at once at most, and in all groups together.
pub const LARGEST: i64 = 200;
/// So many where nothing is said.
pub const USUAL: i64 = 50;
/// Counted no further: what comes after is found by narrowing.
pub const MOST_COUNTED: i64 = 10_000;
pub const LONGEST_SEARCH: usize = 100;
/// How long one can go on where he was.
pub const CURSOR_LASTS: SignedDuration = SignedDuration::from_hours(1);
const CURSOR: &str = "list";

/// How the records of a [`Resource`] are listed: which fields narrow them, order them and are searched. Nothing else can be
/// asked for. Each field that narrows or orders them needs an index that begins with it, best with the id behind it, and those that
/// are searched one of their pairs of letters ([`Listing::search`]): the program does not start without ([`Listing::needs`]).
pub struct Listing<T> {
    filters: Vec<Filter>,
    sorts: Vec<Sort>,
    search: Vec<&'static str>,
    also: fn(&str) -> Option<String>,
    /// The operations it can be asked by: only what he can do that with now.
    can: Vec<&'static str>,
    views: Vec<View<T>>,
    /// The fields it is put into groups by, each one of those that narrow it.
    groups: Vec<&'static str>,
    /// What the file of all of it is called, and how many rows it has at most.
    pub(crate) exported: Option<(&'static str, u32)>,
}

/// Some of a list under a name of their own ([`Listing::view`]).
struct View<T> {
    name: &'static str,
    rule: Rule<T>,
    /// None: the newest first.
    by: Vec<Key>,
}

struct Filter {
    name: &'static str,
    /// The column an index has to begin with; none where it is one of a few.
    found_by: Option<String>,
    several: bool,
    written: &'static str,
    ranged: bool,
    optional: bool,
    schema: fn() -> Json,
    /// The type it names, where only whoever sees that one learns which ([`crate::Ref`]).
    names: Option<&'static str>,
    /// The condition for what was said of it; none where that is no such thing.
    says: fn(&str, &str, Option<&str>, &mut Params) -> Option<Said>,
    /// It is a field of the rows that belong to each, not of its own.
    part: Option<Rows>,
    /// What a date or a moment is to the database; none of what is neither.
    dated: Option<&'static str>,
}

fn dated<V: Schema>() -> Option<&'static str> {
    match written(&V::schema()).as_str() {
        "`date`" => Some("date"),
        "`date-time`" => Some("timestamptz"),
        _ => None,
    }
}

/// The rows that belong to a record: their table, and the column with the id of what they belong to.
#[derive(Clone, Copy)]
struct Rows {
    table: &'static str,
    of: &'static str,
}

/// What was said of a field: that it is one of these, or (`not`) that it is none of them.
struct Said {
    not: bool,
    any: String,
}

impl Filter {
    /// `by` narrows the list as it was asked for; `part` are the rows it is a field of, where it is none of the record's own.
    fn new<T, V: Field + Schema>(by: Column<T, V>, part: Option<Rows>) -> Self {
        Self {
            name: by.name,
            found_by: by.sorted().into_iter().next().filter(|_| !V::FEW),
            several: V::SUFFIXES.len() > 1,
            written: V::WRITTEN,
            ranged: V::RANGED,
            // Whoever does not see what it names finds it as if nothing were named there.
            optional: <V as Field>::OPTIONAL || V::REF,
            schema: V::schema,
            names: V::points_to().filter(|_| V::REF),
            says: narrowed::<V>,
            part,
            dated: dated::<V>(),
        }
    }

    /// The time that was asked for by it; none where it is no time, or it is said what it is not.
    fn span(&self, said: &str) -> Option<Span> {
        let kind = self.dated.filter(|_| !said.contains('!'))?;
        let ends = said.split(',').map(|one| {
            let (from, to) = one.split_once("..").unwrap_or((one, one));
            let end = |end: &str| (!end.is_empty()).then(|| end.to_owned());
            let (from, to) = (end(from), end(to));
            (from.is_some() || to.is_some()).then_some((from, to))
        });
        Some(Span {
            column: self.name,
            kind,
            ends: ends.collect::<Option<_>>()?,
        })
    }

    /// That he sees the field and what it names; none where everybody does.
    fn seen(
        &self,
        db: &Reader,
        (table, his): (&str, Option<String>),
        params: &mut Params,
    ) -> Result<Option<String>> {
        let Some(of) = self.names else {
            return Ok(his);
        };
        let kind = db.kind_named(of)?;
        db.watch_table(kind.table);
        let of = self.part.map_or(table, |rows| rows.table);
        let names_his = (kind.seen_at)(db, &format!("{of}.{}", self.name), params);
        Ok(Some(match his {
            Some(his) => format!("({his} AND {names_his})"),
            None => names_his,
        }))
    }

    /// The condition on a record of this table for what was said; none where that is no such thing. `his`: that he sees the field.
    fn sql(
        &self,
        db: &Reader,
        (table, his): (&str, Option<String>),
        said: &str,
        params: &mut Params,
    ) -> Result<Option<String>> {
        let seen = self.seen(db, (table, his), params)?;
        let Some(Said { not, any }) = (self.says)(self.name, said, seen.as_deref(), params) else {
            return Ok(None);
        };
        Ok(Some(match (self.part, not) {
            (None, false) => format!("({any})"),
            (None, true) => format!("({any}) IS NOT TRUE"),
            // Their columns are found before those of the record of the same name.
            (Some(rows), _) => format!(
                "{}EXISTS (SELECT FROM {rows} WHERE {rows}.{of} = {table}.id AND ({any}))",
                if not { "NOT " } else { "" },
                rows = rows.table,
                of = rows.of,
            ),
        }))
    }
}

/// A field a list is ordered by, and which way: `Order::placed_at.down()`.
pub struct SortBy<T> {
    key: Key,
    of: std::marker::PhantomData<fn() -> T>,
}

impl<T, V: Field + Schema> Column<T, V> {
    /// The smallest first, in [`Listing::sort_by`]; those without it last.
    pub fn up(self) -> SortBy<T> {
        SortBy::new(self, false)
    }
    /// The largest first, and those without it before them.
    pub fn down(self) -> SortBy<T> {
        SortBy::new(self, true)
    }
}

impl<T> SortBy<T> {
    fn new<V: Field + Schema>(by: Column<T, V>, down: bool) -> Self {
        const {
            assert!(
                !V::REF,
                "a list is ordered by what is seen: where a record is that names one he does not see would tell of it"
            );
        }
        let again = |json: &Json, params: &mut Params| {
            let mut marks = V::again(json)?.marks(params);
            marks.reverse();
            Some(marks)
        };
        let said = |said: &str, params: &mut Params| {
            let mut marks = V::parse(said)?.marks(params);
            marks.reverse();
            Some(marks)
        };
        let key = Key {
            name: by.name,
            columns: by.sorted(),
            down,
            optional: <V as Field>::OPTIONAL,
            dated: dated::<V>(),
            again,
            said,
        };
        Self {
            key,
            of: std::marker::PhantomData,
        }
    }
}

struct Key {
    name: &'static str,
    /// Money by its currency first, a quantity by its unit.
    columns: Vec<String>,
    down: bool,
    optional: bool,
    /// What a date or a moment is to the database; none of what is neither.
    dated: Option<&'static str>,
    /// What the last one had, for the same columns.
    again: fn(&Json, &mut Params) -> Option<Vec<String>>,
    /// What somebody says of it, as he narrows a list by it, for the same columns.
    said: fn(&str, &mut Params) -> Option<Vec<String>>,
}

/// An order the list can be asked for, and that from its end on.
struct Sort(Vec<Key>);

impl Sort {
    /// As it is asked for: `status,-placed_at`; from the end on, `-status,placed_at`.
    fn said(&self, from_the_end: bool) -> String {
        let one = |key: &Key| {
            format!(
                "{}{}",
                if key.down != from_the_end { "-" } else { "" },
                key.name
            )
        };
        self.0.iter().map(one).collect::<Vec<_>>().join(",")
    }
}

/// What a list needs of the database, so that a page of it does not read the whole table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Needs {
    /// An index that begins with this column.
    Column(String),
    /// An index that begins with these, each with whether it goes from the largest on: these ways, or each the other way.
    Order(Vec<(String, bool)>),
    /// A GIN index of this expression: the pairs of letters of what is searched.
    Pairs(String),
    /// For what is said here (what can be done by an operation, a view), an index that begins with one of these: (table, column).
    OneOf(String, Vec<(&'static str, &'static str)>),
    /// For what is said here, of which each of some columns has only one value: an index that begins with any of those and goes on in
    /// an order; or one that begins with one of these of other tables.
    Held {
        what: String,
        held: Vec<&'static str>,
        by: Vec<(String, bool)>,
        found: Vec<(&'static str, &'static str)>,
    },
}

/// The columns of an order, each with whether it goes from the largest on.
fn ways(by: &[Key]) -> Vec<(String, bool)> {
    let each = by.iter();
    each.flat_map(|key| key.columns.iter().map(|c| (c.clone(), key.down)))
        .collect()
}

impl<T: Resource> View<T> {
    /// What it is found by, in its order: those of it may be few among very many, whichever end one begins at.
    fn needs(&self) -> Vec<Needs> {
        let (held, by) = (self.rule.held(), ways(&self.by));
        let what = format!("the view {}", self.name);
        let found = self.rule.found().iter().copied();
        if !held.is_empty() {
            // One that is held to a value puts nothing in order.
            let by = by.into_iter();
            let mut by: Vec<_> = by
                .filter(|(column, _)| !held.contains(&column.as_str()))
                .collect();
            if by.is_empty() {
                by.push(("id".to_owned(), true));
            }
            return vec![Needs::Held {
                what,
                held: held.to_vec(),
                by,
                found: found.collect(),
            }];
        }
        let own = self.rule.reads().iter().map(|column| (T::TABLE, *column));
        let any: Vec<_> = own.chain(found).collect();
        let any = (!any.is_empty()).then_some(Needs::OneOf(what, any));
        let order = (!by.is_empty()).then_some(Needs::Order(by));
        any.into_iter().chain(order).collect()
    }
}

/// What somebody asks of a list, as it stands in the address: `?status=paid&sort=-placed_at&page=2`.
#[derive(Clone, Debug, Default)]
pub struct ListQuery(pub Vec<(String, String)>);

/// A part of a list: with `page` and `total` when it was asked for by pages, with `next_cursor` when it is read on and on.
#[derive(Debug, Serialize, Deserialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_size: Option<i64>,
    /// No further than 10000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_is_capped: Option<bool>,
    /// Which of these is the one it was asked for around, from 0 on; as many as there are where nothing comes after that place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
    /// What comes right before these; none at the beginning, and where it was not read that way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev_cursor: Option<String>,
    /// Where it goes on; none at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// What of it is old; left out where there is nothing older, or all of it is here and none of that is old.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<OldInList>,
    /// What the records are called that a field of these names, by the field and the id: only those he sees, and only where that was
    /// asked for (`tells=names`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Names>,
}

/// By the field that names them, and by their id.
pub type Names = BTreeMap<String, BTreeMap<Uuid, String>>;

/// What of a list is old. Whether it is listed the time that is asked for says: where a date narrows the list, what is old and may lie
/// within it is there too, and else it is not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct OldInList {
    /// That it is among them; not where no time was asked for, and there is older.
    pub listed: bool,
    /// All that is later than this is here, and there may be older: it goes on by `next_cursor`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reached: Option<Timestamp>,
    /// Of a list by pages: where the rest goes on, to be asked with the same and `limit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Those of the list that are old.
    pub ids: Vec<Uuid>,
}

impl<T> Page<T> {
    fn of(data: Vec<T>) -> Self {
        Self {
            data,
            page: None,
            page_size: None,
            total: None,
            total_is_capped: None,
            at: None,
            prev_cursor: None,
            next_cursor: None,
            old: None,
            names: None,
        }
    }
    fn each<U>(self, does: impl FnMut(T) -> U) -> Page<U> {
        Page {
            data: self.data.into_iter().map(does).collect(),
            page: self.page,
            page_size: self.page_size,
            total: self.total,
            total_is_capped: self.total_is_capped,
            at: self.at,
            prev_cursor: self.prev_cursor,
            next_cursor: self.next_cursor,
            old: self.old,
            names: self.names,
        }
    }
}

impl<T: Schema> Schema for Page<T> {
    fn schema() -> Json {
        json!({"type": "object", "required": ["data"], "additionalProperties": false, "properties": {
            "data": Vec::<T>::schema(),
            "page": i64::schema(),
            "page_size": i64::schema(),
            "total": {"type": "integer", "description": "Counted no further than 10000."},
            "total_is_capped": bool::schema(),
            "at": {"type": "integer", "description": "Asked around a place: which of these it is, from 0 on; as many as there are where nothing comes after it."},
            "prev_cursor": {"type": "string", "description": "What comes right before these, in the same order; left out at the beginning."},
            "next_cursor": {"type": "string", "description": "Where it goes on; left out at the end."},
            "old": OldInList::schema()
        }})
    }
}

impl<T: Resource> Default for Listing<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Resource> Listing<T> {
    /// Every list gives those of some ids, `?id=…,…`: who has the ids asks once for all their names.
    pub fn new() -> Self {
        let empty = Self {
            filters: Vec::new(),
            sorts: Vec::new(),
            search: Vec::new(),
            also: |_| None,
            can: Vec::new(),
            views: Vec::new(),
            groups: Vec::new(),
            exported: None,
        };
        empty.filter(Column::<T, Id<T>>::new("id"))
    }
    /// `?store_id=…`; several with commas between; of a number, an amount, a day or a moment also `1..5`, `1..` and `..5`, with both
    /// ends (a moment is written whole, `2027-01-04T00:00:00Z`: a day has no beginning without a zone); none of some `!a,!b`;
    /// of one that can be empty `?boss_id=` for those that are, and `?boss_id=!` for those that are not.
    #[must_use]
    pub fn filter<V: Field + Schema>(self, by: Column<T, V>) -> Self {
        self.narrowed_by(Filter::new(by, None))
    }
    /// The same by a field of the rows that belong to it: `.filter_part(Line::product)` on orders gives by `?product=…` those
    /// with at least one line of that product, by `?product=!…` those with none. It is asked for as a field of its own is, and
    /// needs an index on the table of the rows.
    #[must_use]
    pub fn filter_part<P: Part<Of = T>, V: Field + Schema>(self, by: Column<P, V>) -> Self {
        let rows = Rows {
            table: P::TABLE,
            of: P::OF,
        };
        self.narrowed_by(Filter::new(by, Some(rows)))
    }
    fn narrowed_by(mut self, filter: Filter) -> Self {
        assert!(
            self.filters.iter().all(|f| f.name != filter.name),
            "the list of {} is narrowed by two fields called {}",
            T::NAME,
            filter.name
        );
        self.filters.push(filter);
        self.asked_by_one_name()
    }
    fn asked_by_one_name(self) -> Self {
        for (is_asked, name) in [
            (!self.views.is_empty(), "view"),
            (true, "around"),
            (!self.groups.is_empty(), "group"),
            (!self.groups.is_empty(), "each"),
        ] {
            assert!(
                !is_asked || self.filters.iter().all(|f| f.name != name),
                "the list of {} is asked for something by {name}, and is narrowed by a field called so",
                T::NAME
            );
        }
        self
    }
    /// `?group=store&each=5&limit=20` gives so many groups of what has this field the same, each with its first few, in the order
    /// that is asked for, and with how many there are; the group with the newest of all first. `.filter(…)` has it before: by that a
    /// group is read on. It is no moment, amount or quantity.
    ///
    /// The program does not start without an index on this column and the id behind it, `(store, id)`, also where it is one of a few.
    #[must_use]
    pub fn group<V: Field + Schema>(mut self, by: Column<T, V>) -> Self {
        const {
            assert!(
                V::SUFFIXES.len() == 1,
                "a list is put into groups by one column, not by an amount or a quantity"
            );
        }
        let narrows = |f: &Filter| f.name == by.name && f.part.is_none();
        assert!(
            self.filters.iter().any(narrows),
            "the list of {} is put into groups by {}, which it cannot be narrowed by: .filter({0}::{1}) comes first",
            T::NAME,
            by.name
        );
        assert!(
            !written(&V::schema()).contains("date-time"),
            "the list of {} is put into groups by {}, a moment: hardly two have the same",
            T::NAME,
            by.name
        );
        self.groups.push(by.name);
        self.asked_by_one_name()
    }
    /// Whether it can be put into groups ([`Listing::group`]).
    pub fn has_groups(&self) -> bool {
        !self.groups.is_empty()
    }
    /// `?view=waiting` gives only those of which the rule holds, in this order (`[Order::placed_at.up()]`; `[]`: the newest first)
    /// unless another is asked for: what "waiting", "late", "mine" are is written here once, and whoever asks says the name alone. It
    /// goes with everything else that is asked, and gives nobody more than he sees. A name the list does not have is refused.
    ///
    /// The program does not start without what finds them: where the rule holds a column to one value (`Order::status.is(…)`), an index
    /// that begins with such columns and goes on in the order, `(status, placed_at, id)`; else one on any column the rule looks at, and
    /// one for the order. SQL of one's own says what it looks at ([`Rule::looks_up`]).
    #[must_use]
    pub fn view<const N: usize>(
        mut self,
        name: &'static str,
        rule: Rule<T>,
        by: [SortBy<T>; N],
    ) -> Self {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        assert!(
            !name.is_empty() && name.chars().all(plain),
            "a view of the list of {} is called {name:?}: small letters, digits and _",
            T::NAME
        );
        assert!(
            self.views.iter().all(|view| view.name != name),
            "the list of {} has two views called {name}",
            T::NAME
        );
        assert!(
            !rule.is_untold(),
            "the view {name} of the list of {} does not say what its SQL looks at: Rule::looks_up",
            T::NAME
        );
        self.views.push(View {
            name,
            rule,
            by: by.into_iter().map(|one| one.key).collect(),
        });
        self.asked_by_one_name()
    }
    /// `?sort=name`, or `-name` from the last on. Without it the newest come first.
    #[must_use]
    pub fn sort<V: Field + Schema>(self, by: Column<T, V>) -> Self {
        self.sort_by([by.up()])
    }
    /// By several, the second among those that have the first the same: `.sort_by([Order::status.up(), Order::placed_at.down()])` is
    /// asked for by `?sort=status,-placed_at`, and from its end on by `?sort=-status,placed_at`; in no other way. One index serves
    /// both: `(status, placed_at DESC, id DESC)`, the id going as the last field does.
    #[must_use]
    pub fn sort_by<const N: usize>(mut self, by: [SortBy<T>; N]) -> Self {
        const { assert!(N > 0, "an order is by something") }
        self.sorts
            .push(Sort(by.into_iter().map(|one| one.key).collect()));
        self
    }
    /// `?search=` finds what has every word typed in this field, or in another said so. It needs an index:
    /// `USING gin (roka.letter_pairs(name))`, of several fields `roka.letter_pairs(coalesce(name, '') || ' ' || coalesce(city, ''))`
    /// (one that is empty leaves the others to be found; `concat_ws` would do so too, but cannot be in an index).
    #[must_use]
    pub fn search<V>(mut self, by: Column<T, V>) -> Self
    where
        V: Into<Option<String>>,
    {
        self.search.push(by.name);
        self
    }

    /// What else is looked for with what is typed into `?search=`, where a field is kept another way than people say it: of a
    /// telephone number the end alone. Found is what has the words, or this.
    #[must_use]
    pub fn search_also(mut self, read: fn(&str) -> Option<String>) -> Self {
        self.also = read;
        self
    }

    /// `?can=approve` gives only what he can do that with now, by one of these operations of the kind ([`Resource::operations`]); of
    /// several with commas between, by any of them. It is the operation's own rule, as [`Reader::open`] tells and [`crate::Tx::lock`]
    /// holds him to: what is on the list he can do, and what he can do is on it, whoever's turn he takes by that rule. What still
    /// needs something first ([`crate::Operation::needs`]) is not. One of the columns their rules ask, of the kind or of what names it,
    /// needs an index that begins with it: they are few among very many.
    ///
    /// With `?tells=can` each has with it which of these he can do with it now and what is in the way of the others, as an opened one has
    /// ([`crate::Opened::can`]): for a table with buttons in its rows. It is asked of the records of that page alone, by their ids.
    #[must_use]
    pub fn can(mut self, operations: impl IntoIterator<Item = &'static str>) -> Self {
        let there = T::operations();
        for name in operations {
            assert!(
                there.iter().any(|one| one.name() == name),
                "the list of {} is asked for what can be done by {name}, which is none of its operations",
                T::NAME
            );
            self.can.push(name);
        }
        self
    }

    /// All of it can be taken as a file (CSV) by who asks for `text/csv`: called so and with the day behind it, of at most so many
    /// rows; more is refused (422 `export_too_large`) and is for a task to make. Each column is a column of the table; a moment is
    /// told by his clock, an amount in whole units, a [`crate::Ref`] by what is named. What is to be told in another way is a route of
    /// one's own.
    #[must_use]
    pub fn exported(mut self, name: &'static str, most: u32) -> Self {
        self.exported = Some((name, most));
        self
    }
    /// Whether each can have with it what may be done with it ([`Listing::can`]).
    pub fn tells_can(&self) -> bool {
        !self.can.is_empty()
    }
    /// The fields by which its records name others, of which it can tell what they are called.
    pub fn tells_names() -> impl Iterator<Item = &'static Pointer> {
        T::points().iter().filter(|one| !one.labelled)
    }
    /// What may be asked for with it, as it is said.
    fn tells(&self) -> Vec<&'static str> {
        let names = Self::tells_names().next().is_some();
        let ways = [
            (self.tells_can(), "can"),
            (names, "names"),
            (names && self.tells_can(), "can,names"),
        ];
        let there = ways.into_iter().filter(|(there, _)| *there);
        there.map(|(_, way)| way).collect()
    }
    pub fn is_exported(&self) -> bool {
        self.exported.is_some()
    }

    fn found_by(&self, words: &str, params: &mut Params) -> String {
        let said = searched(&self.search, true, words, params);
        match (self.also)(words).filter(|also| !also.trim().is_empty()) {
            Some(also) => format!(
                "({said} OR {})",
                searched(&self.search, true, &also, params)
            ),
            None => said,
        }
    }

    /// What it needs an index for, by table.
    pub fn needs(&self) -> Vec<(&'static str, Needs)> {
        let filters = self.filters.iter().filter_map(|f| {
            let table = f.part.map_or(T::TABLE, |rows| rows.table);
            Some((table, f.found_by.clone()?))
        });
        let filters = filters.map(|(table, column)| (table, Needs::Column(column)));
        let sorts = self.sorts.iter();
        let sorts = sorts.map(|sort| (T::TABLE, Needs::Order(ways(&sort.0))));
        let mut all: Vec<_> = filters.chain(sorts).collect();
        if !self.search.is_empty() {
            all.push((T::TABLE, Needs::Pairs(letter_pairs(&self.search))));
        }
        for one in T::operations() {
            if self.can.contains(&one.name()) {
                let what = format!("what can be done by {}", one.name());
                all.push((T::TABLE, Needs::OneOf(what, one.found_by())));
            }
        }
        for column in &self.groups {
            let by = [*column, "id"].map(|one| (one.to_owned(), false));
            all.push((T::TABLE, Needs::Order(by.to_vec())));
        }
        for view in &self.views {
            all.extend(view.needs().into_iter().map(|needs| (T::TABLE, needs)));
        }
        all
    }

    /// Refuses what is written into the program to be asked of it, over and over, where the list does not have that; and what only
    /// whoever leafs through it says (`page`, `limit`, `cursor`, `count`).
    pub fn fits(&self, query: &ListQuery) -> Result<()> {
        let leafs = [
            "page",
            "page_size",
            "limit",
            "cursor",
            "count",
            "tells",
            "around",
            "group",
            "each",
        ];
        if let Some((name, _)) = query.0.iter().find(|(n, _)| leafs.contains(&n.as_str())) {
            return Err(wrong(name));
        }
        for (filter, said) in Wanted::read(self, query)?.filters {
            // Whether it can be read so, whoever asks: that he sees what it names stands for itself here.
            let seen = filter.names.map(|_| "true");
            (filter.says)(filter.name, said, seen, &mut Params::default())
                .ok_or_else(|| wrong(filter.name))?;
        }
        Ok(())
    }

    /// The parameters of it, as OpenAPI has them.
    pub fn parameters(&self) -> Vec<Json> {
        let one = |name: &str, schema: Json, about: String| parameter(name, schema, about);
        let mut all = Leafing::parameters();
        all.push(one(
                "around",
                json!({"type": "string"}),
                "With limit: what is before and behind this place, an id of one of them or a value of the first field it is ordered by (of the newest first, the moment one was made).".to_owned(),
            ));
        if self.has_groups() {
            all.push(one(
                "group",
                json!({"type": "string", "enum": self.groups}),
                "In groups of those that have this the same, the group with the newest first; `limit` and `cursor` are of groups.".to_owned(),
            ));
            all.push(one(
                "each",
                json!({"type": "integer", "minimum": 1, "maximum": LARGEST}),
                format!("With group: how many of each, {} where nothing is said; no more than {LARGEST} in all groups together.", grouped::EACH),
            ));
        }
        if self.is_exported() {
            all.push(one(
                "columns",
                json!({"type": "string"}),
                "Of the file (Accept: text/csv): which columns, and what each is called there, as `status:State,placed_at`. All where nothing is said.".to_owned(),
            ));
        }
        if !self.sorts.is_empty() {
            let names: Vec<_> = self
                .sorts
                .iter()
                .flat_map(|sort| [sort.said(false), sort.said(true)])
                .collect();
            let usual = if self.views.is_empty() {
                "The newest first where nothing is said."
            } else {
                "Where nothing is said a view has its own order, and all else the newest first."
            };
            all.push(one(
                "sort",
                json!({"type": "string", "enum": names}),
                format!("With a minus from the last on. {usual}"),
            ));
        }
        if !self.views.is_empty() {
            let names: Vec<_> = self.views.iter().map(|view| view.name).collect();
            all.push(one(
                "view",
                json!({"type": "string", "enum": names}),
                "Only these, by the name of what they are. One alone.".to_owned(),
            ));
        }
        if !self.can.is_empty() {
            all.push(one(
                "can",
                json!({"type": "string"}),
                format!("Only what the caller can do this with now: {}. Of several with commas between, any.", self.can.join(", ")),
            ));
        }
        let tells = self.tells();
        if !tells.is_empty() {
            let can = self.tells_can().then(|| {
                format!(
                    "`can`: with each, what the caller may do with it now, of these: {}. ",
                    self.can.join(", ")
                )
            });
            let fields: Vec<_> = Self::tells_names().map(|one| one.field).collect();
            let names = (!fields.is_empty()).then(|| {
                format!("`names`: in `names`, what the records are called that these name by {}, so that nobody has to ask for them by their ids. ", fields.join(", "))
            });
            let about = [can, names].into_iter().flatten().collect::<String>();
            all.push(one(
                "tells",
                json!({"type": "string", "enum": tells}),
                format!("{about}It costs a second question of the page."),
            ));
        }
        if !self.search.is_empty() {
            all.push(one(
                "search",
                json!({"type": "string", "maxLength": LONGEST_SEARCH}),
                format!("Words that have to be in {}.", self.search.join(" or ")),
            ));
        }
        for f in &self.filters {
            let what = if f.several {
                f.written.to_owned()
            } else {
                written(&(f.schema)())
            };
            let part = if f.part.is_some() {
                " Of what lies within: those with at least one like that; with `!`, those with none."
            } else {
                ""
            };
            all.push(filter_parameter(f.name, &what, f.ranged, f.optional, part));
        }
        all
    }
}

/// How a value of a field is written, by its schema: one of these, else its form (`date-time`), else its type.
pub fn written(schema: &Json) -> String {
    let of_some = |all: &Vec<Json>| all.iter().find(|s| s["type"] != "null").cloned();
    if let Some(inner) = schema["anyOf"].as_array().and_then(of_some) {
        return written(&inner);
    }
    if let Some(these) = schema["enum"].as_array() {
        let these: Vec<_> = these.iter().filter_map(Json::as_str).collect();
        return format!("One of `{}`", these.join("`, `"));
    }
    let form = schema["format"].as_str().or(schema["type"].as_str());
    format!("`{}`", form.unwrap_or("value"))
}

pub fn wrong(name: &str) -> Error {
    Refusal {
        faults: vec![Fault::new(name, "invalid")],
        ..Refusal::new(400, "query_invalid")
    }
    .into()
}

/// The condition for what was said of a field: `a,b`, `!a,!b`, `1..5`, `` for what is empty, `!` for what is not. `seen`: that he sees
/// the field, and what it names; where he does not it is as if it were empty, for him to find nothing by it.
fn narrowed<V: Field>(
    name: &str,
    said: &str,
    seen: Option<&str>,
    params: &mut Params,
) -> Option<Said> {
    let mut columns = Vec::new();
    V::columns(name, &mut columns);
    // One that is empty is so in each of its columns.
    let first = columns.first()?.clone();
    let not = said.starts_with('!');
    let (mut any, mut values) = (Vec::new(), Vec::new());
    let and_seen = |one: String| match seen {
        Some(seen) => format!("({one} AND {seen})"),
        None => one,
    };
    for one in said.split(',') {
        // All of them are meant, or none.
        let one = match (not, one.strip_prefix('!')) {
            (true, Some(one)) => one,
            (false, None) => one,
            _ => return None,
        };
        if one.is_empty() {
            if !V::OPTIONAL && !V::REF {
                return None;
            }
            // Where nobody can say whether he sees it, as of a place that is empty, he does not.
            let unseen = seen.map(|seen| format!(" OR ({seen}) IS NOT TRUE"));
            any.push(format!("{first} IS NULL{}", unseen.unwrap_or_default()));
        } else if let Some((from, to)) = one.split_once("..").filter(|_| V::RANGED) {
            let mut both = Vec::new();
            for (how, end) in [(">=", from), ("<=", to)] {
                if end.is_empty() {
                    continue;
                }
                // Only the amount is more or less; its currency, or its unit, is the same or not.
                let marks = V::parse(end)?.marks(params);
                for (nth, (column, mark)) in columns.iter().zip(marks).enumerate() {
                    let how = if nth == 0 { how } else { "=" };
                    both.push(format!("{column} {how} {mark}"));
                }
            }
            if both.is_empty() {
                return None;
            }
            any.push(and_seen(format!("({})", both.join(" AND "))));
        } else {
            values.push(V::parse(one)?);
        }
    }
    if !values.is_empty() {
        any.push(and_seen(V::one_of(&values, &columns, params)));
    }
    Some(Said {
        not,
        any: any.join(" OR "),
    })
}

/// Where in a list somebody is.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Cursor {
    /// Tells this list, as he asked for it, from any other.
    list: String,
    until: i64,
    /// What the last one had that it is ordered by, field by field.
    by: Vec<Json>,
    id: uuid::Uuid,
    /// How far he came among what is pressed; none while he is before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pressed: Option<Reached>,
    /// It is read towards the beginning.
    back: bool,
    /// What is old stands among the rest here, each in its place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    among: bool,
    /// From this value on, and not behind one: it stopped before what is opened next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    said: Option<String>,
}

#[derive(Clone, Copy)]
struct Order<'a> {
    by: &'a [Key],
    from_the_end: bool,
}

impl Order<'_> {
    /// The newest first, where nothing is said.
    const USUAL: Self = Self {
        by: &[],
        from_the_end: true,
    };
    fn back(self) -> Self {
        Self {
            from_the_end: !self.from_the_end,
            ..self
        }
    }
    /// Which way the id goes at the end: as the last field does, so that an index serves both ways.
    fn id_down(&self) -> bool {
        self.by.last().is_some_and(|key| key.down) != self.from_the_end
    }
    fn sql(&self) -> String {
        let way = |down: bool| if down { " DESC" } else { "" };
        let each = self.by.iter().flat_map(|key| {
            let way = way(key.down != self.from_the_end);
            key.columns.iter().map(move |c| format!("{c}{way}"))
        });
        let id = format!("id{}", way(self.id_down()));
        each.chain([id]).collect::<Vec<_>>().join(", ")
    }
    /// What comes after the last one he had, as conditions no two of which hold of the same: what has the first field the same and is
    /// after it by the next, and so on. Each is found where an index in this order goes on from there; joined by OR they would be
    /// looked for from its beginning. One that has nothing there is greater than all others, as the database has it.
    ///
    /// `his`: that he sees each of them; where he does not, there is nothing for him. (`ORDER BY` goes by the columns as they are given,
    /// where that is so by itself.)
    fn after(
        &self,
        last: &Cursor,
        his: &[Option<String>],
        params: &mut Params,
    ) -> Option<Vec<String>> {
        struct At<'a> {
            key: &'a Key,
            first: String,
            columns: String,
            down: bool,
            /// None where it had nothing.
            had: Option<String>,
        }
        impl At<'_> {
            fn is_empty(&self) -> String {
                format!("{} IS NULL", self.first)
            }
            fn same(&self) -> String {
                match &self.had {
                    Some(had) => format!("({}) = ({had})", self.columns),
                    None => self.is_empty(),
                }
            }
            /// Those without it come after one that has it.
            fn then_empty(&self) -> Option<String> {
                let come = self.key.optional && !self.down && self.had.is_some();
                come.then(|| self.is_empty())
            }
        }
        if last.by.len() != self.by.len() {
            return None;
        }
        let how = |down: bool| if down { "<" } else { ">" };
        let (id, id_down) = (params.add(last.id), self.id_down());
        let mut all = Vec::new();
        for ((key, had), his) in self.by.iter().zip(&last.by).zip(his) {
            let columns = key.columns.iter().map(|column| match his {
                Some(his) => format!("CASE WHEN {his} THEN {column} END"),
                None => column.clone(),
            });
            let columns: Vec<_> = columns.collect();
            all.push(At {
                key,
                first: columns.first().cloned().unwrap_or_default(),
                columns: columns.join(", "),
                down: key.down != self.from_the_end,
                had: if had.is_null() {
                    None
                } else {
                    Some((key.again)(had, params)?.join(", "))
                },
            });
        }
        // The last fields that go the same way as the id are compared with it at once.
        let alike = all.iter().rev();
        let alike = alike.take_while(|at| at.down == id_down && at.had.is_some());
        let alone = all.len() - alike.count();
        let mut ways = Vec::new();
        for (nth, at) in all.iter().enumerate() {
            let mut after: Vec<_> = at.then_empty().into_iter().collect();
            if nth < alone {
                after.extend(match &at.had {
                    Some(had) => Some(format!("({}) {} ({had})", at.columns, how(at.down))),
                    None => at.down.then(|| format!("{} IS NOT NULL", at.first)),
                });
            }
            ways.extend(after.into_iter().map(|after| (nth, after)));
        }
        let (mut columns, mut values) = (Vec::new(), Vec::new());
        for at in &all[alone..] {
            columns.push(at.columns.as_str());
            values.extend(at.had.as_deref());
        }
        columns.push("id");
        values.push(&id);
        let (columns, values) = (columns.join(", "), values.join(", "));
        ways.push((alone, format!("({columns}) {} ({values})", how(id_down))));
        let whole = |(nth, after): (usize, String)| {
            let same = all[..nth].iter().map(At::same);
            same.chain([after]).collect::<Vec<_>>().join(" AND ")
        };
        Some(ways.into_iter().map(whole).collect())
    }
}

impl Reader {
    /// Lists what the caller may see, as it was asked for.
    pub async fn list<T: Resource>(&self, how: &Listing<T>, query: &ListQuery) -> Result<Page<T>> {
        let asked = Wanted::read(how, query)?;
        let names = asked.tells_names;
        let mut page = self.listed(how, query, asked).await?;
        page.names = self.names_in(&page.data, names).await?;
        Ok(page)
    }

    /// What those are called that these name; none where nobody asked.
    async fn names_in<T: Resource>(&self, these: &[T], asked: bool) -> Result<Option<Names>> {
        if !asked {
            return Ok(None);
        }
        let kinds = &self.context().kinds;
        let fields: Vec<_> = Listing::<T>::tells_names()
            .filter_map(|one| Some((one.field, kinds.called_as(one.to)?.type_name)))
            .collect();
        let mut all = Vec::new();
        for (field, of) in fields {
            all.extend(
                these
                    .iter()
                    .filter_map(|row| Some((field, of, row.uuid_in(field)?))),
            );
        }
        let ids: Vec<_> = all.iter().map(|(_, of, id)| (*of, *id)).collect();
        let labels = self.labels(ids).await?;
        let mut names = Names::new();
        for (field, of, id) in all {
            if let Some(Some(label)) = labels.get(&(of, id)) {
                let by_id = names.entry(field.to_owned()).or_default();
                by_id.entry(id).or_insert_with(|| label.clone());
            }
        }
        Ok(Some(names))
    }

    /// The same, each with what the caller may do with it, where that was asked (`tells=can`); none where it was not, and then it is
    /// [`Reader::list`] that costs less.
    #[doc(hidden)]
    pub async fn list_with_can<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
    ) -> Result<Option<Page<InList<T>>>> {
        let asked = Wanted::read(how, query)?;
        if !asked.tells_can {
            return Ok(None);
        }
        let names = asked.tells_names;
        let mut page = self.listed(how, query, asked).await?;
        let ids = page.data.iter().filter_map(Record::id).collect();
        let (mut each, names) = tokio::try_join!(
            self.can_each::<T>(ids, &how.can),
            self.names_in(&page.data, names)
        )?;
        page.names = names;
        Ok(Some(page.each(|record| InList {
            can: record.id().and_then(|id| each.remove(&id)),
            record,
        })))
    }

    /// So many of it, from where the last part ended.
    pub(crate) async fn list_on<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        cursor: Option<String>,
        size: i64,
    ) -> Result<Page<T>> {
        let asked = Wanted {
            page: None,
            cursor,
            size,
            around: None,
            ..Wanted::read(how, query)?
        };
        self.listed(how, query, asked).await
    }

    /// The first of a list as it was asked for, no more than so many (200 at most), and whether there are others behind them.
    #[doc(hidden)]
    pub async fn first_of_list<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        most: u8,
    ) -> Result<(Vec<T>, bool)> {
        let size = i64::from(most).clamp(1, LARGEST);
        let page = self.list_on(how, query, None, size).await?;
        Ok((page.data, page.next_cursor.is_some()))
    }

    /// How many of a list the caller sees, as it was asked for: counted no further than 10000, and whether there are more.
    #[doc(hidden)]
    pub async fn count_of_list<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
    ) -> Result<(i64, bool)> {
        let there = self.count_listed(how, query, MOST_COUNTED).await?;
        Ok((there.min(MOST_COUNTED), there > MOST_COUNTED))
    }

    /// How many there are, counted no further than one more than this.
    pub(crate) async fn count_listed<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        most: i64,
    ) -> Result<i64> {
        self.begun(how)?;
        let asked = Wanted::read(how, query)?;
        let side = self.side(how, &asked).await?;
        let make = |of: Look| -> Result<(String, Params)> {
            let mut params = Params::default();
            let wanted = self.wanted(how, &asked, &mut params)?;
            let wanted = side.narrowed::<T>(wanted, of, &mut params);
            Ok((counted(&side.from::<T>(), &wanted, most), params))
        };
        let mut there: i64 = 0;
        for row in self.beside(&Side::default(), &make).await?.1 {
            there += row.try_get::<_, i64>(0)?;
        }
        let mut through = None;
        while there <= most {
            let some = self
                .next_blocks::<T>(&side, through, BLOCKS_AT_ONCE)
                .await?;
            let Some(last) = some.last() else { break };
            through = Some((last.until, last.id));
            for block in &some {
                for row in self.rows_in_block(T::TABLE, block.id, &make).await? {
                    there += row.try_get::<_, i64>(0)?;
                }
                if there > most {
                    break;
                }
            }
        }
        Ok(there)
    }

    /// What holds of those he sees and asked for.
    fn wanted<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
        params: &mut Params,
    ) -> Result<String> {
        let mut wanted = vec![self.rule(&T::visible(), params)];
        if let Some(view) = asked.view {
            for (table, _) in [view.rule.found(), view.rule.searched()].concat() {
                self.watch_table(table);
            }
            // Asked aside: it is by what he sees that the route's permission is weighed.
            wanted.push(self.aside(&view.rule, params));
            // What is in it would tell what stands in a field he does not see: only those of which he sees all it looks at.
            let reads = view.rule.reads().iter();
            wanted.extend(reads.filter_map(|name| sees::<T>(self, name, params)));
        }
        for (filter, said) in &asked.filters {
            let his = filter.part.is_none();
            let his = his.then(|| sees::<T>(self, filter.name, params)).flatten();
            let sql = filter.sql(self, (T::TABLE, his), said, params)?;
            wanted.push(sql.ok_or_else(|| wrong(filter.name))?);
        }
        if !asked.can.is_empty() {
            wanted.push(self.can_be_done::<T>(&asked.can, params));
        }
        if let Some(words) = &asked.search {
            wanted.push(how.found_by(words, params));
        }
        Ok(wanted.join(" AND "))
    }

    /// What he can do one of these with now. Asked aside, as in [`Reader::open`]: it is by what he sees that the route's permission is
    /// weighed.
    fn can_be_done<T: Resource>(&self, names: &[&str], params: &mut Params) -> String {
        let mut each = Vec::new();
        for one in T::operations() {
            if !names.contains(&one.name()) {
                continue;
            }
            for (table, _) in one.found_by() {
                self.watch_table(table);
            }
            for turn in one.turns(self.caller()) {
                each.extend(one.can_be_done(&mut |rule| self.aside_in(turn, rule, params)));
            }
        }
        match each.as_slice() {
            [] => NO.to_owned(),
            [one] => format!("({one})"),
            // Each is found by its own index: of one OR the other, the database would look at every record there is.
            several => {
                let table = T::TABLE;
                let several = several.iter();
                let several =
                    several.map(|one| format!("SELECT {table}.id FROM {table} WHERE {one}"));
                let several = several.collect::<Vec<_>>().join(" UNION ALL ");
                format!("{table}.id IN ({several})")
            }
        }
    }

    /// Where a list looks: the time that is asked for says it. What is said by its id, or by a number no two have, is found at once. With
    /// what is old nothing can be done.
    async fn side<T: Resource>(&self, how: &Listing<T>, asked: &Wanted<'_, T>) -> Result<Side> {
        let kinds = &self.context().kinds;
        if kinds.warm_of(T::TABLE).is_none() {
            return self.side_of_theirs(asked).await;
        }
        let mut side = Side {
            goes: true,
            ..Side::default()
        };
        if !asked.can.is_empty() {
            return Ok(side);
        }
        let named = asked.filters.iter().find(|(filter, _)| filter.name == "id");
        if let Some((_, said)) = named {
            let ids: Vec<Uuid> = said.split(',').filter_map(|id| id.parse().ok()).collect();
            self.undo(T::TABLE, &ids).await?;
            side.both = true;
            return Ok(side);
        }
        let spans = asked.filters.iter().filter_map(|(filter, said)| {
            let span = filter.span(said)?;
            Some((filter.part.is_none(), span))
        });
        let spans: Vec<_> = spans.collect();
        if !spans.is_empty() {
            side.both = true;
            side.whole = kinds.pressed_whole(T::TABLE).is_some();
            if side.whole || self.has_to_do_with_pressed(how, asked).await? {
                let own = spans.into_iter().filter(|(own, _)| *own);
                side.spans = Some(own.map(|(_, span)| span).collect());
            }
            return Ok(side);
        }
        if let Some(words) = asked.search.as_deref() {
            let sql = "SELECT id FROM roka.old_called($1, $2)";
            let rows = self.rows_of(sql, &[&T::TABLE, &words]).await?;
            let ids = rows.iter().map(|row| row.try_get(0));
            side.called = ids.collect::<Result<_, _>>()?;
            self.undo(T::TABLE, &side.called).await?;
        }
        side.asks = Some(T::NAME.to_owned());
        Ok(side)
    }

    /// The same of what lies in blocks because it belongs to a record of another kind, as what is said under it: whoever asks for that of
    /// one record has it, wherever it lies.
    async fn side_of_theirs<T: Resource>(&self, asked: &Wanted<'_, T>) -> Result<Side> {
        let links = self.context().kinds.warm_links();
        let is_its = |link: &&WarmLink| {
            let among = link.among.as_deref().and_then(|among| among.get(1));
            link.cold
                && link.table == T::TABLE
                && among.map(String::as_str) == T::AMONG.map(|(_, is)| is)
        };
        let Some(its) = links.iter().find(is_its) else {
            return Ok(Side::default());
        };
        let of = links
            .iter()
            .find(|link| link.kind == its.kind && Some(link.nth) == its.under);
        let said = asked
            .filters
            .iter()
            .find(|(filter, _)| Some(filter.name) == its.via.as_deref());
        if let (Some((_, said)), Some(of)) = (said, of) {
            let ids: Vec<Uuid> = said.split(',').filter_map(|id| id.parse().ok()).collect();
            self.undo(&of.table, &ids).await?;
            return Ok(Side::default());
        }
        let dated = asked
            .filters
            .iter()
            .any(|(filter, said)| filter.span(said).is_some());
        Ok(Side {
            both: dated,
            whole: true,
            asks: (!dated).then(|| its.kind.clone()),
            // The dates of these are written beside no block.
            spans: dated.then(Vec::new),
            of: Some(its.kind.clone()),
            ..Side::default()
        })
    }

    /// Everywhere, each in its place, what is old as what is not: the place he asks from says how much of it.
    async fn side_among<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
        side: Side,
    ) -> Result<Side> {
        if side.both {
            return Ok(side);
        }
        let whole = self.context().kinds.pressed_whole(T::TABLE).is_some();
        let opens = whole || self.has_to_do_with_pressed(how, asked).await?;
        Ok(Side {
            goes: true,
            both: true,
            whole,
            spans: opens.then(Vec::new),
            ..Side::default()
        })
    }

    async fn has_to_do_with_pressed<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
    ) -> Result<bool> {
        // Only where something is pressed is what was put aside marked by it.
        let sql = "SELECT cold FROM roka.old_there($1)";
        Ok(self.context().kinds.has_pressed(T::NAME)
            && self.hangs_on_pressed(how, asked)?
            && self.scalar_of(sql, &[&T::NAME]).await?)
    }

    /// Whether what is asked, or read, of a kind that is not pressed itself hangs on rows of its that are: then it is asked of the block
    /// they are in, and not of what is left.
    fn hangs_on_pressed<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
    ) -> Result<bool> {
        let mut params = Params::default();
        let columns = crate::field::select::<T>(self, &mut params, false, false);
        let sql = format!("{columns} {}", self.wanted(how, asked, &mut params)?);
        let links = self.context().kinds.warm_links();
        let mut beside = links
            .iter()
            .filter(|link| link.kind == T::NAME && link.cold);
        Ok(beside.any(|link| speaks_of(&sql, &link.table)))
    }
    /// The next blocks that may have what was asked for; none where that is not looked for there.
    async fn next_blocks<T: Resource>(
        &self,
        side: &Side,
        through: Option<(Timestamp, i64)>,
        most: usize,
    ) -> Result<Vec<Touched>> {
        match &side.spans {
            Some(spans) => {
                let kind = side.of.as_deref().unwrap_or(T::NAME);
                self.touched_blocks(kind, spans, through, most).await
            }
            None => Ok(Vec::new()),
        }
    }
    /// The rows of a statement over a kind, of all that is no block; with them, in the same trip, what this side still asks.
    async fn beside(
        &self,
        side: &Side,
        make: impl Fn(Look) -> Result<(String, Params)>,
    ) -> Result<(Option<Got>, Vec<Row>)> {
        let (sql, params) = make(Look::Beside)?;
        let with: Vec<_> = params.refs().collect();
        let mut got = self.ask_behind(side.asked_with(), &sql, &with).await?;
        let rows = got.pop().map(Got::rows).unwrap_or_default();
        Ok((got.pop(), rows))
    }

    /// What a list is asked with is known, and it is told when it changes.
    fn begun<T: Resource>(&self, how: &Listing<T>) -> Result<()> {
        self.known::<T>()?;
        self.watch(Topic::new(T::NAME));
        let own = how.filters.iter().filter(|f| f.part.is_none());
        let sorts = how.sorts.iter().map(|sort| &sort.0);
        let keys = sorts.chain(how.views.iter().map(|view| &view.by)).flatten();
        let looked_at = how.views.iter().flat_map(|view| view.rule.reads());
        let by = own.map(|f| f.name).chain(keys.map(|key| key.name));
        not_by_covered::<T>(by.chain(looked_at.copied()))?;
        not_by_ruled::<T>(how.search.iter().copied())
    }

    async fn listed<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        asked: Wanted<'_, T>,
    ) -> Result<Page<T>> {
        self.begun(how)?;
        if asked.group.is_some() {
            return Err(wrong("group"));
        }
        match (asked.around, asked.page) {
            (Some(place), _) => self.around(how, query, asked, place).await,
            (None, Some(page)) => self.leafed(how, query, asked, page).await,
            (None, None) => self.gone_on(how, query, asked).await,
        }
    }

    /// The statement for so many rows from a place on.
    fn stretch_of<T: Resource>(
        &self,
        how: &Listing<T>,
        (asked, side): (&Wanted<'_, T>, &Side),
        order: Order<'_>,
        place: Option<&Place>,
        most: usize,
        of: Look,
    ) -> Result<(String, Params)> {
        let mut params = Params::default();
        let wanted = self.wanted(how, asked, &mut params)?;
        let ways = match place {
            None => vec![String::new()],
            // What he sees of each is a parameter only where something is compared by it: the database refuses one that stands nowhere.
            Some(Place::At(last)) => {
                let his = self.sees_order::<T>(&order, &mut params);
                order
                    .after(last, &his, &mut params)
                    .ok_or_else(|| Refusal::new(400, "cursor_invalid"))?
            }
            Some(Place::From { said, with_it }) => {
                let first = order.by.first();
                let his = first.and_then(|key| sees::<T>(self, key.name, &mut params));
                order
                    .from(said, *with_it, his.as_deref(), &mut params)
                    .ok_or_else(|| wrong("around"))?
            }
        };
        let limit = params.add(i64::try_from(most).unwrap_or(i64::MAX));
        let columns = crate::field::select::<T>(self, &mut params, false, false);
        let columns = side.columns::<T>(columns);
        let wanted = side.narrowed::<T>(wanted, of, &mut params);
        let from = side.from::<T>();
        Ok((
            stretch((&columns, &from, &wanted), &ways, &order, &limit),
            params,
        ))
    }
    /// The rows from a place on, no more than so many: those in a block, or all that are in none.
    async fn rows_after<T: Resource>(
        &self,
        how: &Listing<T>,
        (asked, side): (&Wanted<'_, T>, &Side),
        (order, place): (Order<'_>, Option<&Place>),
        most: usize,
        block: Option<i64>,
    ) -> Result<(Option<Got>, Vec<Row>)> {
        let make = |of: Look| self.stretch_of(how, (asked, side), order, place, most, of);
        match block {
            Some(block) => Ok((None, self.rows_in_block(T::TABLE, block, make).await?)),
            None => self.beside(side, make).await,
        }
    }

    /// From where the last part ended, so many; behind the last that is not pressed comes what is, block after block.
    async fn gone_on<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        mut asked: Wanted<'_, T>,
    ) -> Result<Page<T>> {
        let list = self.name_of::<T>(query);
        let last = match asked.cursor.take() {
            None => None,
            Some(cursor) => {
                let last = self.last_of(&cursor, &list);
                Some(last.ok_or_else(|| Refusal::new(400, "cursor_invalid"))?)
            }
        };
        let last = match last {
            Some(last) if last.among => return self.gone_on_among(how, &asked, last).await,
            last => last,
        };
        let side = self.side(how, &asked).await?;
        let size = usize::try_from(asked.size).unwrap_or_default();
        let back = last.as_ref().is_some_and(|last| last.back);
        let mut at = last.as_ref().and_then(|last| last.pressed);
        let mut last = last.map(Place::At);
        let (mut data, mut old) = (Vec::new(), side.old(None)?);
        if back {
            let from = (asked.order.back(), last.as_ref());
            let (there, rows) = self
                .rows_after(how, (&asked, &side), from, size + 1, None)
                .await?;
            old = side.old(there)?;
            take(&rows, size, &mut data, &mut old)?;
            data.reverse();
            old.ids.reverse();
            let first = data.first().filter(|_| rows.len() > size);
            let prev_cursor = first.map(|first| {
                self.lent(&Cursor {
                    back,
                    ..self.place_of(&asked.order, &list, Some(first))?
                })
            });
            return Ok(Page {
                prev_cursor: prev_cursor.transpose()?,
                old: old.if_any(),
                ..Page::of(data)
            });
        }
        let mut next_cursor = None;
        if at.is_none() {
            // One more tells whether there are any.
            let from = last.take();
            let from = (asked.order, from.as_ref());
            let (there, rows) = self
                .rows_after(how, (&asked, &side), from, size + 1, None)
                .await?;
            old = side.old(there)?;
            take(&rows, size, &mut data, &mut old)?;
            match rows.len() > size {
                true => next_cursor = Some(self.place_of(&asked.order, &list, data.last())?),
                false => at = side.spans.is_some().then(Reached::default),
            }
        }
        if let Some(mut at) = at {
            // Between two blocks nothing is behind which it goes on in the next.
            if at.within.is_none() {
                last = None;
            }
            let mut next: VecDeque<Touched> =
                at.within.take().into_iter().map(Into::into).collect();
            let mut looked = 0;
            loop {
                if next.is_empty() {
                    let most = BLOCKS_AT_ONCE + 1 - looked;
                    next.extend(self.next_blocks::<T>(&side, at.through, most).await?);
                }
                let Some(block) = next.pop_front() else { break };
                if looked == BLOCKS_AT_ONCE || data.len() >= size {
                    old.reached = Some(block.until);
                    next_cursor = Some(Cursor {
                        pressed: Some(at),
                        ..self.place_of::<T>(&asked.order, &list, None)?
                    });
                    break;
                }
                let left = size - data.len();
                let from = last.take();
                let from = (asked.order, from.as_ref());
                let (_, rows) = self
                    .rows_after(how, (&asked, &side), from, left + 1, Some(block.id))
                    .await?;
                looked += 1;
                take(&rows, left, &mut data, &mut old)?;
                if rows.len() > left {
                    old.reached = Some(block.until);
                    at.within = Some((block.until, block.id));
                    next_cursor = Some(Cursor {
                        pressed: Some(at),
                        ..self.place_of(&asked.order, &list, data.last())?
                    });
                    break;
                }
                at.through = Some((block.until, block.id));
            }
        }
        Ok(Page {
            next_cursor: next_cursor.map(|next| self.lent(&next)).transpose()?,
            old: old.if_any(),
            ..Page::of(data)
        })
    }

    /// The same where what is old stands in its place among the rest, either way.
    async fn gone_on_among<T: Resource>(
        &self,
        how: &Listing<T>,
        asked: &Wanted<'_, T>,
        mut last: Cursor,
    ) -> Result<Page<T>> {
        let side = self.side(how, asked).await?;
        let side = self.side_among(how, asked, side).await?;
        let (list, back) = (last.list.clone(), last.back);
        let place = match last.said.take() {
            Some(said) => Place::From {
                said,
                with_it: true,
            },
            None => Place::At(last),
        };
        let order = match back {
            true => asked.order.back(),
            false => asked.order,
        };
        let size = usize::try_from(asked.size).unwrap_or_default();
        let got = self.among(how, (asked, &side), order, &place, size + 1);
        let got = got.await?;
        let (mut data, mut old) = (Vec::new(), side.old(None)?);
        take(&got.rows, size, &mut data, &mut old)?;
        let last = data.last().filter(|_| got.rows.len() > size);
        let on = self.lent_among(&asked.order, &list, back, (last, got.stopped))?;
        let (mut prev_cursor, mut next_cursor) = (None, None);
        match back {
            true => {
                data.reverse();
                old.ids.reverse();
                prev_cursor = on;
            }
            false => next_cursor = on,
        }
        Ok(Page {
            prev_cursor,
            next_cursor,
            old: old.if_any(),
            ..Page::of(data)
        })
    }
    /// Where it goes on, behind this one or from where it stopped; none at the end.
    fn lent_among<T: Resource>(
        &self,
        order: &Order<'_>,
        list: &str,
        back: bool,
        (last, stopped): (Option<&T>, Option<String>),
    ) -> Result<Option<String>> {
        if last.is_none() && stopped.is_none() {
            return Ok(None);
        }
        let on = Cursor {
            back,
            among: true,
            said: stopped.filter(|_| last.is_none()),
            ..self.place_of(order, list, last)?
        };
        self.lent(&on).map(Some)
    }

    /// Where he was in this list, by what he was given then.
    fn last_of(&self, cursor: &str, list: &str) -> Option<Cursor> {
        let last = self.context().keys.back(CURSOR, cursor)?;
        let last: Cursor = serde_json::from_slice(&last).ok()?;
        (last.list == list && last.until >= self.now().as_second()).then_some(last)
    }

    /// That he sees each field it is ordered by.
    fn sees_order<T: Resource>(
        &self,
        order: &Order<'_>,
        params: &mut Params,
    ) -> Vec<Option<String>> {
        let by = order.by.iter();
        by.map(|key| sees::<T>(self, key.name, params)).collect()
    }

    /// A page of it, as people leaf through a table.
    async fn leafed<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
        asked: Wanted<'_, T>,
        page: i64,
    ) -> Result<Page<T>> {
        let side = self.side(how, &asked).await?;
        let mut params = Params::default();
        let wanted = self.wanted(how, &asked, &mut params)?;
        let wanted = side.narrowed::<T>(wanted, Look::Beside, &mut params);
        // Counted, where it is, and read in one trip: the parameters are made again for the count, as each statement owns its own.
        let count = counted(&side.from::<T>(), &wanted, MOST_COUNTED);
        let columns = side.columns::<T>(crate::field::select::<T>(self, &mut params, false, false));
        // Each page is the same statement.
        let (size, from) = (params.add(asked.size), params.add((page - 1) * asked.size));
        let some = format!(
            "SELECT {columns} FROM {} WHERE {wanted} ORDER BY {} LIMIT {size} OFFSET {from}",
            side.from::<T>(),
            asked.order.sql(),
        );
        let mut batch = side.asked_with();
        if asked.count {
            let mut again = Params::default();
            let wanted = self.wanted(how, &asked, &mut again)?;
            side.narrowed::<T>(wanted, Look::Beside, &mut again);
            batch.read("count", count, again.into_vec());
        }
        batch.read("list", some, params.into_vec());
        let mut got = self.send_batch(batch).await?.into_iter().peekable();
        let there = got.next_if(|_| side.asks.is_some());
        let mut got = got.map(Got::rows);
        let total: Option<i64> = match asked.count {
            false => None,
            true => Some(match got.next().as_deref() {
                Some([row, ..]) => row.try_get(0)?,
                Some([]) | None => 0,
            }),
        };
        let rows = got.next().unwrap_or_default();
        let (mut data, mut old) = (Vec::new(), side.old(there)?);
        take(&rows, rows.len(), &mut data, &mut old)?;
        if let Some(next) = self.next_blocks::<T>(&side, None, 1).await?.first() {
            old.reached = Some(next.until);
            let list = self.name_of::<T>(query);
            old.next_cursor = Some(self.lent(&Cursor {
                pressed: Some(Reached::default()),
                ..self.place_of::<T>(&asked.order, &list, None)?
            })?);
        }
        Ok(Page {
            old: old.if_any(),
            page: Some(page),
            page_size: Some(asked.size),
            total: total.map(|t| t.min(MOST_COUNTED)),
            total_is_capped: total.map(|t| t > MOST_COUNTED),
            ..Page::of(data)
        })
    }

    fn lent(&self, place: &Cursor) -> Result<String> {
        let keys = &self.context().keys;
        Ok(keys.lend(CURSOR, &serde_json::to_vec(place)?)?)
    }

    /// The cursor of something else that is read on by its ids, and what it said.
    pub(crate) fn goes_on_at(&self, list: &str, id: Uuid, back: bool) -> Result<String> {
        self.lent(&Cursor {
            list: list.to_owned(),
            until: (self.now() + CURSOR_LASTS).as_second(),
            id,
            back,
            ..Cursor::default()
        })
    }
    pub(crate) fn came_from(&self, list: &str, cursor: &str) -> Option<(Uuid, bool)> {
        let last = self.last_of(cursor, list)?;
        Some((last.id, last.back))
    }

    /// Where one stands in a list; without one, nowhere yet.
    fn place_of<T: Resource>(
        &self,
        order: &Order<'_>,
        list: &str,
        one: Option<&T>,
    ) -> Result<Cursor> {
        let fields = match (order.by, one) {
            ([], _) | (_, None) => Json::Null,
            (_, Some(one)) => serde_json::to_value(one)?,
        };
        let had = |key: &Key| fields.get(key.name).cloned().unwrap_or_default();
        Ok(Cursor {
            list: list.to_owned(),
            until: (self.now() + CURSOR_LASTS).as_second(),
            by: order.by.iter().map(had).collect(),
            id: one.and_then(Record::id).unwrap_or_default(),
            ..Cursor::default()
        })
    }

    fn name_of<T: Resource>(&self, query: &ListQuery) -> String {
        let leafs = ["cursor", "limit", "page", "page_size", "count", "around"];
        let said = query.0.iter();
        let mut said: Vec<_> = said
            .filter(|(name, _)| !leafs.contains(&name.as_str()))
            .collect();
        said.sort();
        let all = json!([T::NAME, self.caller().account, said]);
        hex::encode(roka_guard::print_of([all.to_string().as_bytes()]))
    }
}

/// So many of these columns from a table of which this holds, in an order, by each of the ways to where they begin.
fn stretch(
    (columns, from, wanted): (&str, &str, &str),
    ways: &[String],
    order: &Order<'_>,
    limit: &str,
) -> String {
    let by = order.sql();
    let each = ways.iter().map(|after| {
        let and = if after.is_empty() { "" } else { " AND " };
        format!(
            "SELECT {columns} FROM {from} WHERE {wanted}{and}{after} ORDER BY {by} LIMIT {limit}"
        )
    });
    // Each of them ends at a page: of all together the database would sort whatever comes after the place, for where a
    // field is held to one value it does not see that the index has the order.
    let each: Vec<_> = each.collect();
    match each.as_slice() {
        [one] => one.clone(),
        all => format!(
            "({}) ORDER BY {by} LIMIT {limit}",
            all.join(") UNION ALL (")
        ),
    }
}

/// How many there are in a table of which this holds, counted no further than one more than this.
fn counted(from: &str, wanted: &str, most: i64) -> String {
    format!(
        "SELECT count(*) FROM (SELECT FROM {from} WHERE {wanted} LIMIT {}) AS counted",
        most + 1
    )
}

/// Where a list looks.
#[derive(Default)]
struct Side {
    /// Something of its kind may be old.
    goes: bool,
    /// What was put aside is looked through too.
    both: bool,
    /// Of this kind it is asked, with the first rows, whether there is such: he is told that it was not looked through.
    asks: Option<String>,
    /// The records themselves are pressed, not only what is theirs.
    whole: bool,
    /// The time that was asked for, where what is pressed may have to do with it.
    spans: Option<Vec<Span>>,
    /// The kind it belongs to, where it goes with a record of another.
    of: Option<String>,
    /// Of what is old only these: called just what was searched for.
    called: Vec<Uuid>,
}

impl OldInList {
    fn if_any(self) -> Option<Self> {
        (!self.listed || self.reached.is_some() || !self.ids.is_empty()).then_some(self)
    }
}

impl Side {
    fn is_mixed(&self) -> bool {
        self.both || !self.called.is_empty()
    }
    fn from<T: Resource>(&self) -> String {
        match self.goes && !self.is_mixed() {
            true => hot_side(T::TABLE),
            false => T::TABLE.to_owned(),
        }
    }
    fn columns<T: Resource>(&self, columns: String) -> String {
        match self.goes && self.is_mixed() {
            true => format!("{columns}, {} AS \"is old\"", is_old(T::TABLE)),
            false => columns,
        }
    }
    /// The condition for what is looked at at once.
    fn narrowed<T: Resource>(&self, wanted: String, of: Look, params: &mut Params) -> String {
        let table = T::TABLE;
        match of {
            Look::Among(ids) => format!("{wanted} AND {table}.id = ANY ({})", params.add(ids)),
            Look::Whole => wanted,
            // What hangs on rows that are pressed is asked where they are.
            Look::Beside if self.spans.is_some() && !self.whole => format!(
                "{wanted} AND NOT EXISTS (SELECT FROM {} AS w WHERE w.id = {table}.id AND w.roka_cold_block IS NOT NULL)",
                warm_side(table)
            ),
            Look::Beside if !self.called.is_empty() => {
                let called = params.add(self.called.clone());
                format!(
                    "{wanted} AND (NOT ({}) OR {table}.id = ANY ({called}))",
                    is_old(table)
                )
            }
            Look::Beside => wanted,
        }
    }
    /// What is told of what is old, before any is found.
    fn old(&self, asked: Option<Got>) -> Result<OldInList> {
        let there = asked.map(Got::rows).unwrap_or_default();
        let there = there.first().map(|row| row.try_get(0)).transpose()?;
        Ok(OldInList {
            listed: !there.unwrap_or(false),
            ..OldInList::default()
        })
    }
    /// Whether there is what is not looked through, asked before the rows and in one trip with them.
    fn asked_with(&self) -> Batch {
        let mut batch = Batch::default();
        if let Some(kind) = &self.asks {
            let sql = "SELECT warm AND $2 OR cold FROM roka.old_there($1)";
            let with: Vec<Param> = vec![Box::new(kind.clone()), Box::new(self.goes)];
            batch.read("old", sql, with);
        }
        batch
    }
}

/// Reads no more of these rows than so many; the ids of those that are old are told apart.
fn take<T: Resource>(
    rows: &[Row],
    most: usize,
    data: &mut Vec<T>,
    old: &mut OldInList,
) -> Result<()> {
    for row in rows.iter().take(most) {
        let one = T::read(row)?;
        if row.try_get("is old").unwrap_or(false) {
            old.ids.extend(one.id());
        }
        data.push(one);
    }
    Ok(())
}

/// What was asked for, read.
struct Wanted<'a, T> {
    view: Option<&'a View<T>>,
    filters: Vec<(&'a Filter, &'a str)>,
    search: Option<String>,
    can: Vec<&'a str>,
    /// With each, what he may do with it.
    tells_can: bool,
    tells_names: bool,
    order: Order<'a>,
    /// None when it is read on and on.
    page: Option<i64>,
    size: i64,
    cursor: Option<String>,
    /// How many there are is counted: on the first page, or where it is asked for (`count=1`).
    count: bool,
    /// What is on both sides of this place.
    around: Option<&'a str>,
    /// In groups by this field, so many of each.
    group: Option<(&'a Filter, i64)>,
}

impl<'a, T: Resource> Wanted<'a, T> {
    fn read(how: &'a Listing<T>, query: &'a ListQuery) -> Result<Self> {
        let mut all = Self {
            view: None,
            filters: Vec::new(),
            search: None,
            can: Vec::new(),
            tells_can: false,
            tells_names: false,
            order: Order::USUAL,
            page: Some(1),
            size: USUAL,
            cursor: None,
            count: false,
            around: None,
            group: None,
        };
        let (mut order, mut each) = (None, None);
        let mut leafs = Leafing::default();
        for (name, said) in &query.0 {
            if leafs.hears(name, said)? {
                continue;
            }
            let number = |most: i64| {
                said.parse::<i64>()
                    .ok()
                    .filter(|n| (1..=most).contains(n))
                    .ok_or_else(|| wrong(name))
            };
            match name.as_str() {
                "around" => all.around = Some(said.as_str()).filter(|s| !s.is_empty()),
                "group" if !how.groups.is_empty() => {
                    let mut by = how.filters.iter().filter(|f| f.part.is_none());
                    let by = by.find(|f| f.name == said && how.groups.contains(&f.name));
                    all.group = Some((by.ok_or_else(|| wrong(name))?, grouped::EACH));
                }
                "each" if !how.groups.is_empty() => each = Some(number(LARGEST)?),
                "search" if !how.search.is_empty() => {
                    if said.chars().count() > LONGEST_SEARCH {
                        return Err(wrong(name));
                    }
                    all.search = Some(said.trim().to_owned()).filter(|s| !s.is_empty());
                }
                "can" if !how.can.is_empty() => {
                    all.can = said.split(',').collect();
                    if all.can.iter().any(|name| !how.can.contains(name)) {
                        return Err(wrong(name));
                    }
                }
                "tells" if !how.tells().is_empty() => {
                    if !how.tells().contains(&said.as_str()) {
                        return Err(wrong(name));
                    }
                    all.tells_can = said.starts_with("can");
                    all.tells_names = said.ends_with("names");
                }
                "view" if !how.views.is_empty() => {
                    let one = how.views.iter().find(|view| view.name == said);
                    // Of two, neither is what he asked for.
                    let one = one.filter(|_| all.view.is_none());
                    all.view = Some(one.ok_or_else(|| wrong(name))?);
                }
                "sort" => {
                    let asked = how.sorts.iter().find_map(|sort| {
                        let ends = [false, true].into_iter();
                        let mut ends = ends.filter(|end| sort.said(*end) == *said);
                        ends.next().map(|from_the_end| Order {
                            by: &sort.0,
                            from_the_end,
                        })
                    });
                    order = Some(asked.ok_or_else(|| wrong("sort"))?);
                }
                _ => {
                    let filter =
                        how.filters
                            .iter()
                            .find(|f| f.name == name)
                            .ok_or_else(|| Refusal {
                                faults: vec![Fault::new(name, "unknown")],
                                ..Refusal::new(400, "query_invalid")
                            })?;
                    all.filters.push((filter, said));
                }
            }
        }
        let leafs = leafs.within_reach()?;
        (all.page, all.size, all.cursor, all.count) =
            (leafs.page, leafs.size, leafs.cursor, leafs.count);
        all.goes_together(query, each)?;
        let its = all.view.filter(|view| !view.by.is_empty());
        let its = its.map(|view| Order {
            by: &view.by,
            from_the_end: false,
        });
        all.order = order.or(its).unwrap_or(Order::USUAL);
        Ok(all)
    }

    /// One way of reading a list has no use for what another is asked with.
    fn goes_together(&mut self, query: &ListQuery, each: Option<i64>) -> Result<()> {
        let said = |name: &str| query.0.iter().any(|(one, _)| one == name);
        let not_with: &[&str] = if said("around") {
            &["page", "page_size", "cursor", "count", "group"]
        } else if self.group.is_some() {
            &["page", "page_size", "count"]
        } else {
            &[]
        };
        if let Some(name) = not_with.iter().find(|name| said(name)) {
            return Err(wrong(name));
        }
        if self.group.is_some() && self.tells_names {
            return Err(wrong("tells"));
        }
        if said("around") {
            self.around.ok_or_else(|| wrong("around"))?;
            self.page = None;
        }
        match (&mut self.group, each) {
            (None, Some(_)) => return Err(wrong("each")),
            (None, None) => {}
            (Some((_, of_each)), each) => {
                *of_each = each.unwrap_or(*of_each);
                if !said("limit") {
                    self.size = grouped::USUAL.min(LARGEST / *of_each);
                }
                if *of_each * self.size > LARGEST {
                    return Err(wrong("each"));
                }
            }
        }
        Ok(())
    }
}

/// The pairs of letters of some columns together, as their index has them.
fn letter_pairs(columns: &[impl AsRef<str>]) -> String {
    let joined = match columns {
        [one] => one.as_ref().to_owned(),
        more => {
            let each: Vec<_> = more
                .iter()
                .map(|c| format!("coalesce({}, '')", c.as_ref()))
                .collect();
            each.join(" || ' ' || ")
        }
    };
    format!("roka.letter_pairs({joined})")
}

/// That every word is in one of the columns. The pairs of letters in them are in an index (`has_index`), which leaves few to look at.
pub(crate) fn searched(
    columns: &[impl AsRef<str>],
    has_index: bool,
    words: &str,
    params: &mut Params,
) -> String {
    let mut all = Vec::new();
    // One letter of ASCII alone is in no index, and most texts have it.
    let in_index = |word: &&str| word.len() > 1;
    let indexed: Vec<_> = words.split_whitespace().filter(in_index).collect();
    if has_index && !indexed.is_empty() {
        all.push(format!(
            "{} @> roka.wanted_pairs({}::text[])",
            letter_pairs(columns),
            params.add(indexed.into_iter().map(str::to_owned).collect::<Vec<_>>())
        ));
    }
    for word in words.split_whitespace() {
        let literal = word
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let mark = params.add(format!("%{literal}%"));
        let any: Vec<_> = columns
            .iter()
            .map(|c| format!("({}) ILIKE {mark}", c.as_ref()))
            .collect();
        all.push(format!("({})", any.join(" OR ")));
    }
    format!("({})", all.join(" AND "))
}
