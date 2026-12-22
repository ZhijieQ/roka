//! Many of a kind, as somebody may see them: by pages or on and on, narrowed, ordered and searched by what is allowed to.

use jiff::SignedDuration;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::{
    Column, Error, Fault, Field, Id, Params, Part, Reader, Refusal, Resource, Result, Schema, Topic,
};

/// How many there are at most on a page.
const LARGEST: i64 = 200;
const USUAL: i64 = 50;
/// Counted no further: what comes after is found by narrowing.
const MOST_COUNTED: i64 = 10_000;
const LONGEST_SEARCH: usize = 100;
/// How long one can go on where he was.
const CURSOR_LASTS: SignedDuration = SignedDuration::from_hours(1);
const CURSOR: &str = "list";

/// How the records of a [`Resource`] are listed: which fields narrow them, order them and are searched. Nothing else can be
/// asked for. Each field that narrows or orders them needs an index that begins with it, best with the id behind it, and those that
/// are searched one of their pairs of letters ([`Listing::search`]): the program does not start without ([`Listing::needs`]).
pub struct Listing<T> {
    filters: Vec<Filter>,
    sorts: Vec<Sort>,
    search: Vec<&'static str>,
    also: fn(&str) -> Option<String>,
    of: std::marker::PhantomData<fn() -> T>,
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
    /// The condition for what was said of it; none where that is no such thing.
    says: fn(&str, &str, &mut Params) -> Option<Said>,
    /// It is a field of the rows that belong to each, not of its own.
    part: Option<Rows>,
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
            optional: <V as Field>::OPTIONAL,
            schema: V::schema,
            says: narrowed::<V>,
            part,
        }
    }

    /// The condition on a record of this table for what was said.
    fn sql(&self, table: &str, said: &str, params: &mut Params) -> Option<String> {
        let Said { not, any } = (self.says)(self.name, said, params)?;
        Some(match (self.part, not) {
            (None, false) => format!("({any})"),
            (None, true) => format!("({any}) IS NOT TRUE"),
            // Their columns are found before those of the record of the same name.
            (Some(rows), _) => format!(
                "{}EXISTS (SELECT FROM {rows} WHERE {rows}.{of} = {table}.id AND ({any}))",
                if not { "NOT " } else { "" },
                rows = rows.table,
                of = rows.of,
            ),
        })
    }
}

struct Sort {
    name: &'static str,
    columns: Vec<String>,
    /// What the last one had, for the same columns.
    again: fn(&Json, &mut Params) -> Option<Vec<String>>,
}

/// What a list needs of the database, so that a page of it does not read the whole table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Needs {
    /// An index that begins with this column.
    Column(String),
    /// A GIN index of this expression: the pairs of letters of what is searched.
    Pairs(String),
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
    /// Where it goes on; none at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T: Schema> Schema for Page<T> {
    fn schema() -> Json {
        json!({"type": "object", "required": ["data"], "additionalProperties": false, "properties": {
            "data": Vec::<T>::schema(),
            "page": i64::schema(),
            "page_size": i64::schema(),
            "total": {"type": "integer", "description": "Counted no further than 10000."},
            "total_is_capped": bool::schema(),
            "next_cursor": {"type": "string", "description": "Where it goes on; left out at the end."}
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
            of: std::marker::PhantomData,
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
    /// The same by a field of the rows that belong to it: `.filter_part(Line::product_id)` on orders gives by `?product_id=…` those
    /// with at least one line of that product, by `?product_id=!…` those with none. It is asked for as a field of its own is, and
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
        self
    }
    /// `?sort=name`, or `-name` from the last on. Without it the newest come first.
    #[must_use]
    pub fn sort<V: Field>(mut self, by: Column<T, V>) -> Self {
        self.sorts.push(Sort {
            name: by.name,
            columns: by.sorted(),
            again: |json, params| {
                let mut marks = V::again(json)?.marks(params);
                marks.reverse();
                Some(marks)
            },
        });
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

    fn found_by(&self, words: &str, params: &mut Params) -> String {
        let said = searched(&self.search, words, params);
        match (self.also)(words).filter(|also| !also.trim().is_empty()) {
            Some(also) => format!("({said} OR {})", searched(&self.search, &also, params)),
            None => said,
        }
    }

    /// What it needs an index for, by table.
    pub fn needs(&self) -> Vec<(&'static str, Needs)> {
        let filters = self.filters.iter().filter_map(|f| {
            let table = f.part.map_or(T::TABLE, |rows| rows.table);
            Some((table, f.found_by.clone()?))
        });
        let sorts = self.sorts.iter().filter_map(|s| s.columns.first());
        let sorts = sorts.map(|first| (T::TABLE, first.clone()));
        let mut all: Vec<_> = filters
            .chain(sorts)
            .map(|(table, column)| (table, Needs::Column(column)))
            .collect();
        if !self.search.is_empty() {
            all.push((T::TABLE, Needs::Pairs(letter_pairs(&self.search))));
        }
        all
    }

    /// The parameters of it, as OpenAPI has them.
    pub fn parameters(&self) -> Vec<Json> {
        let one = |name: &str, schema: Json, about: String| json!({"name": name, "in": "query", "schema": schema, "description": about});
        let mut all = vec![
            one(
                "page",
                json!({"type": "integer", "minimum": 1}),
                "From 1 on. For tables people leaf through.".to_owned(),
            ),
            one(
                "count",
                json!({"type": "boolean"}),
                "With page: say how many there are (total). The first page always does; counting costs more than a page.".to_owned(),
            ),
            one(
                "page_size",
                json!({"type": "integer", "minimum": 1, "maximum": LARGEST}),
                format!("{USUAL} where nothing is said."),
            ),
            one(
                "limit",
                json!({"type": "integer", "minimum": 1, "maximum": LARGEST}),
                "Instead of pages: so many, and a cursor for what comes after.".to_owned(),
            ),
            one(
                "cursor",
                json!({"type": "string"}),
                "The `next_cursor` of the part before.".to_owned(),
            ),
        ];
        if !self.sorts.is_empty() {
            let names: Vec<_> = self
                .sorts
                .iter()
                .flat_map(|s| [s.name.to_owned(), format!("-{}", s.name)])
                .collect();
            all.push(one(
                "sort",
                json!({"type": "string", "enum": names}),
                "With a minus from the last on. The newest first where nothing is said.".to_owned(),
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
            let more = if f.ranged {
                ", or `from..to` with both ends"
            } else {
                ""
            };
            let what = if f.several {
                f.written.to_owned()
            } else {
                written(&(f.schema)())
            };
            let empty = if f.optional {
                " Nothing for those without it, `!` for those with one."
            } else {
                ""
            };
            let part = if f.part.is_some() {
                " Of what lies within: those with at least one like that; with `!`, those with none."
            } else {
                ""
            };
            all.push(one(
                f.name,
                json!({"type": "string"}),
                format!(
                    "{what}, several with commas between{more}; with `!` before each, none of them.{empty}{part}"
                ),
            ));
        }
        all
    }
}

/// How a value of a field is written, by its schema: one of these, else its form (`date-time`), else its type.
fn written(schema: &Json) -> String {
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

fn wrong(name: &str) -> Error {
    Refusal {
        faults: vec![Fault::new(name, "invalid")],
        ..Refusal::new(400, "query_invalid")
    }
    .into()
}

/// The condition for what was said of a field: `a,b`, `!a,!b`, `1..5`, `` for what is empty, `!` for what is not.
fn narrowed<V: Field>(name: &str, said: &str, params: &mut Params) -> Option<Said> {
    let mut columns = Vec::new();
    V::columns(name, &mut columns);
    // One that is empty is so in each of its columns.
    let first = columns.first()?.clone();
    let not = said.starts_with('!');
    let (mut any, mut values) = (Vec::new(), Vec::new());
    for one in said.split(',') {
        // All of them are meant, or none.
        let one = match (not, one.strip_prefix('!')) {
            (true, Some(one)) => one,
            (false, None) => one,
            _ => return None,
        };
        if one.is_empty() {
            if !V::OPTIONAL {
                return None;
            }
            any.push(format!("{first} IS NULL"));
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
            any.push(format!("({})", both.join(" AND ")));
        } else {
            values.push(V::parse(one)?);
        }
    }
    if !values.is_empty() {
        any.push(V::one_of(&values, &columns, params));
    }
    Some(Said {
        not,
        any: any.join(" OR "),
    })
}

/// Where in a list somebody is.
#[derive(Serialize, Deserialize)]
struct Cursor {
    /// Tells this list, as he asked for it, from any other.
    list: String,
    until: i64,
    /// What the last one had that it is ordered by.
    by: Json,
    id: uuid::Uuid,
}

struct Order<'a> {
    by: Option<&'a Sort>,
    down: bool,
}

impl Order<'_> {
    /// Money by its currency first, a quantity by its unit. All go the same way, so that an index serves both ways.
    fn columns(&self) -> Vec<String> {
        let by = self.by.iter().flat_map(|s| s.columns.iter().cloned());
        by.chain(["id".to_owned()]).collect()
    }
    fn sql(&self) -> String {
        let way = if self.down { " DESC" } else { "" };
        let all: Vec<_> = self
            .columns()
            .into_iter()
            .map(|c| format!("{c}{way}"))
            .collect();
        all.join(", ")
    }
    /// What comes after the last one he had. One that has nothing there is greater than all others, as the database has it.
    fn after(&self, last: &Cursor, params: &mut Params) -> Option<String> {
        let how = if self.down { "<" } else { ">" };
        let id = params.add(last.id);
        let Some(by) = self.by else {
            return Some(format!("id {how} {id}"));
        };
        let column = self.columns().remove(0);
        if last.by.is_null() {
            let others = if self.down {
                format!(" OR {column} IS NOT NULL")
            } else {
                String::new()
            };
            return Some(format!("(({column} IS NULL AND id {how} {id}){others})"));
        }
        let mut values = (by.again)(&last.by, params)?;
        values.push(id);
        let others = if self.down {
            String::new()
        } else {
            format!(" OR {column} IS NULL")
        };
        Some(format!(
            "(({}) {how} ({}){others})",
            self.columns().join(", "),
            values.join(", ")
        ))
    }
}

impl Reader {
    /// Lists what the caller may see, as it was asked for.
    pub async fn list<T: Resource>(&self, how: &Listing<T>, query: &ListQuery) -> Result<Page<T>> {
        self.known::<T>()?;
        self.watch(Topic::new(T::NAME));
        let by = how
            .filters
            .iter()
            .filter(|f| f.part.is_none())
            .map(|f| f.name)
            .chain(how.sorts.iter().map(|s| s.name));
        crate::field::not_by_ruled::<T>(by.chain(how.search.iter().copied()))?;
        let mut asked = Wanted::read(how, query)?;
        let mut params = Params::default();
        let mut wanted = vec![self.rule(&T::visible(), "", &mut params)];
        for (filter, said) in &asked.filters {
            wanted.push(
                filter
                    .sql(T::TABLE, said, &mut params)
                    .ok_or_else(|| wrong(filter.name))?,
            );
        }
        if let Some(words) = &asked.search {
            wanted.push(how.found_by(words, &mut params));
        }
        let Some(page) = asked.page else {
            let list = self.name_of::<T>(query);
            if let Some(cursor) = asked.cursor.take() {
                let last = self.context().keys.back(CURSOR, &cursor);
                let last = last.and_then(|l| serde_json::from_slice::<Cursor>(&l).ok());
                let last = last.filter(|l| l.list == list && l.until >= self.now().as_second());
                let after = last.and_then(|l| asked.order.after(&l, &mut params));
                wanted.push(after.ok_or_else(|| Refusal::new(400, "cursor_invalid"))?);
            }
            // One more tells whether there are any.
            let limit = params.add(asked.size + 1);
            let columns = crate::field::select::<T>(self, &mut params, false, false);
            let sql = format!(
                "SELECT {columns} FROM {} WHERE {} ORDER BY {} LIMIT {limit}",
                T::TABLE,
                wanted.join(" AND "),
                asked.order.sql()
            );
            let with: Vec<_> = params.refs().collect();
            let mut data: Vec<T> = self.all_of(&sql, &with).await?;
            let size = usize::try_from(asked.size).unwrap_or_default();
            let more = data.len() > size;
            data.truncate(size);
            let next_cursor = match data.last().filter(|_| more) {
                None => None,
                Some(last) => Some(self.cursor(&asked.order, list, last)?),
            };
            return Ok(Page {
                data,
                page: None,
                page_size: None,
                total: None,
                total_is_capped: None,
                next_cursor,
            });
        };
        // Counted, where it is, and read in one trip: the parameters are made again for the count, as each statement owns its own.
        let wanted = wanted.join(" AND ");
        let count = format!(
            "SELECT count(*) FROM (SELECT FROM {} WHERE {wanted} LIMIT {}) AS counted",
            T::TABLE,
            MOST_COUNTED + 1
        );
        let columns = crate::field::select::<T>(self, &mut params, false, false);
        let some = format!(
            "SELECT {columns} FROM {} WHERE {wanted} ORDER BY {} LIMIT {} OFFSET {}",
            T::TABLE,
            asked.order.sql(),
            asked.size,
            (page - 1) * asked.size
        );
        let mut batch = roka_database::Batch::default();
        if asked.count {
            let mut again = Params::default();
            self.rule(&T::visible(), "", &mut again);
            for (filter, said) in &asked.filters {
                filter.sql(T::TABLE, said, &mut again);
            }
            if let Some(words) = &asked.search {
                how.found_by(words, &mut again);
            }
            batch.read("count", count, again.into_vec());
        }
        batch.read("list", some, params.into_vec());
        let mut got = self
            .send_batch(batch)
            .await?
            .into_iter()
            .map(roka_database::Got::rows);
        let total: Option<i64> = match asked.count {
            false => None,
            true => Some(match got.next().as_deref() {
                Some([row, ..]) => row.try_get(0)?,
                Some([]) | None => 0,
            }),
        };
        let rows = got.next().unwrap_or_default();
        let data = rows.iter().map(T::read).collect::<Result<Vec<T>, _>>()?;
        Ok(Page {
            data,
            page: Some(page),
            page_size: Some(asked.size),
            total: total.map(|t| t.min(MOST_COUNTED)),
            total_is_capped: total.map(|t| t > MOST_COUNTED),
            next_cursor: None,
        })
    }

    fn cursor<T: Resource>(&self, order: &Order<'_>, list: String, last: &T) -> Result<String> {
        let by = match order.by {
            None => Json::Null,
            Some(sort) => serde_json::to_value(last)?
                .get(sort.name)
                .cloned()
                .unwrap_or_default(),
        };
        let last = Cursor {
            list,
            until: (self.now() + CURSOR_LASTS).as_second(),
            by,
            id: last.id().unwrap_or_default(),
        };
        Ok(self
            .context()
            .keys
            .lend(CURSOR, &serde_json::to_vec(&last)?)?)
    }

    fn name_of<T: Resource>(&self, query: &ListQuery) -> String {
        let mut said: Vec<_> = query
            .0
            .iter()
            .filter(|(name, _)| name != "cursor" && name != "limit")
            .collect();
        said.sort();
        let all = json!([T::NAME, self.caller().account, said]);
        hex::encode(Sha256::digest(all.to_string()))
    }
}

/// What was asked for, read.
struct Wanted<'a> {
    filters: Vec<(&'a Filter, &'a str)>,
    search: Option<String>,
    order: Order<'a>,
    /// None when it is read on and on.
    page: Option<i64>,
    size: i64,
    cursor: Option<String>,
    /// How many there are is counted: on the first page, or where it is asked for (`count=1`).
    count: bool,
}

impl<'a> Wanted<'a> {
    fn read<T>(how: &'a Listing<T>, query: &'a ListQuery) -> Result<Self> {
        let mut all = Self {
            filters: Vec::new(),
            search: None,
            order: Order {
                by: None,
                down: true,
            },
            page: Some(1),
            size: USUAL,
            cursor: None,
            count: false,
        };
        for (name, said) in &query.0 {
            let number = |most: i64| {
                said.parse::<i64>()
                    .ok()
                    .filter(|n| (1..=most).contains(n))
                    .ok_or_else(|| wrong(name))
            };
            match name.as_str() {
                "page" => all.page = Some(number(MOST_COUNTED)?),
                "page_size" => all.size = number(LARGEST)?,
                "limit" => (all.page, all.size) = (None, number(LARGEST)?),
                "cursor" => (all.page, all.cursor) = (None, Some(said.clone())),
                "count" => all.count = matches!(said.as_str(), "1" | "true"),
                "search" if !how.search.is_empty() => {
                    if said.chars().count() > LONGEST_SEARCH {
                        return Err(wrong(name));
                    }
                    all.search = Some(said.trim().to_owned()).filter(|s| !s.is_empty());
                }
                "sort" => {
                    let (down, name) = said
                        .strip_prefix('-')
                        .map_or((false, said.as_str()), |n| (true, n));
                    let by = how
                        .sorts
                        .iter()
                        .find(|s| s.name == name)
                        .ok_or_else(|| wrong("sort"))?;
                    all.order = Order { by: Some(by), down };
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
        if all
            .page
            .is_some_and(|page| (page - 1) * all.size >= MOST_COUNTED)
        {
            return Err(wrong("page"));
        }
        all.count |= all.page == Some(1);
        Ok(all)
    }
}

/// The pairs of letters of some columns together, as their index has them.
fn letter_pairs(columns: &[&'static str]) -> String {
    let joined = match columns {
        [one] => (*one).to_owned(),
        more => {
            let each: Vec<_> = more.iter().map(|c| format!("coalesce({c}, '')")).collect();
            each.join(" || ' ' || ")
        }
    };
    format!("roka.letter_pairs({joined})")
}

/// That every word is in one of the columns. The pairs of letters in them are in an index, which leaves few to look at.
fn searched(columns: &[&'static str], words: &str, params: &mut Params) -> String {
    let mut all = Vec::new();
    let pairs = pairs(words);
    if !pairs.is_empty() {
        all.push(format!(
            "{} @> {}",
            letter_pairs(columns),
            params.add(pairs)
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
            .map(|c| format!("{c} ILIKE {mark}"))
            .collect();
        all.push(format!("({})", any.join(" OR ")));
    }
    format!("({})", all.join(" AND "))
}

/// What of the index something has to have for all the words. Of a word longer than one letter only the pairs: the database takes
/// each to be there or not whatever the others are, and would think there are none with `上`, `海` and `上海` where there are many.
/// One letter of ASCII alone is in no index, and most texts have it.
fn pairs(words: &str) -> Vec<String> {
    let mut all = Vec::new();
    for word in words.split_whitespace() {
        let letters: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
        match letters.as_slice() {
            [one] if !one.is_ascii() => all.push(one.to_string()),
            more => all.extend(more.windows(2).map(String::from_iter)),
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::{Params, searched};

    #[test]
    fn a_field_that_is_empty_leaves_the_others_to_be_searched() {
        let mut params = Params::default();
        let said = searched(&["name", "city"], "tea", &mut params);
        assert!(
            said.contains("roka.letter_pairs(coalesce(name, '') || ' ' || coalesce(city, ''))"),
            "{said}"
        );
        let mut params = Params::default();
        assert!(searched(&["name"], "tea", &mut params).contains("roka.letter_pairs(name)"));
    }
}
