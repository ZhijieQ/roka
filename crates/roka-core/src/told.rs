//! What a refusal tells besides its code: the values a page puts into its words (how much is left, how many at most). Said of a code
//! once, where it is said that something is refused with it, and in the description of the interface by that; one that is missing is a
//! mistake of the program, which is seen the first time.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use tokio_postgres::Row;

use crate::{Column, Field, Reader, Resource, Result, Rule, Schema, StandsFor, rule::Asked};

/// The values told with a code, by their names.
pub type Tells = Map<String, Json>;

/// A code something is refused with, and what is told with it: `Code::new("over_the_limit").tells::<Money>("left")`. One that tells
/// nothing is its name alone, `"order_not_open"`.
#[derive(Clone, Debug)]
pub struct Code {
    name: &'static str,
    forbids: bool,
    tells: BTreeMap<&'static str, fn() -> Json>,
}

impl Code {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            forbids: false,
            tells: BTreeMap::new(),
        }
    }
    /// One that says that he may not, whatever the state of what he wants to do it to (403), and not that it cannot be done now (422).
    pub const fn forbidden(name: &'static str) -> Self {
        Self {
            name,
            forbids: true,
            tells: BTreeMap::new(),
        }
    }
    /// What something is refused with that is refused with it.
    pub const fn status(&self) -> u16 {
        if self.forbids { 403 } else { 422 }
    }
    /// A value that is told with it each time, under this name; one that may be missing is an `Option`.
    #[must_use]
    pub fn tells<V: Schema>(mut self, value: &'static str) -> Self {
        self.tells.insert(value, V::schema);
        self
    }
    pub(crate) fn telling(
        mut self,
        tells: impl IntoIterator<Item = (&'static str, fn() -> Json)>,
    ) -> Self {
        self.tells.extend(tells);
        self
    }
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// What is told with it, as a schema; none where that is nothing.
    pub fn schema(&self) -> Option<Json> {
        if self.tells.is_empty() {
            return None;
        }
        let each: Map<_, _> = self
            .tells
            .iter()
            .map(|(name, is)| ((*name).to_owned(), is()))
            .collect();
        let names: Vec<_> = self.tells.keys().collect();
        Some(json!({"type": "object", "required": names, "properties": each}))
    }
    /// It tells these and no other.
    pub fn is_told_by(&self, values: &Tells) -> bool {
        values.len() == self.tells.len() && self.tells.keys().all(|name| values.contains_key(*name))
    }
    /// The names of what it tells, for whoever has to put it right.
    pub fn names(&self) -> Vec<&'static str> {
        self.tells.keys().copied().collect()
    }
}
impl From<&'static str> for Code {
    fn from(name: &'static str) -> Self {
        Self::new(name)
    }
}

/// Why something cannot be done: a code, and what is told with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhyNot {
    pub code: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub values: Tells,
}
impl WhyNot {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            values: Tells::new(),
        }
    }
    /// With this told, for `{name}` in the words of the page.
    pub fn telling(mut self, name: &str, value: impl Into<Json>) -> Self {
        self.values.insert(name.to_owned(), value.into());
        self
    }
}
impl From<&str> for WhyNot {
    fn from(code: &str) -> Self {
        Self::new(code)
    }
}

/// The first is why, and the others are why not by the rights of those he stands in for, each said once. The furthest is the first.
pub(crate) fn whys(all: impl IntoIterator<Item = WhyNot>) -> Option<(WhyNot, Vec<WhyNot>)> {
    let mut each: Vec<WhyNot> = Vec::new();
    for one in all {
        if !each.contains(&one) {
            each.push(one);
        }
    }
    (!each.is_empty()).then(|| {
        let others = each.split_off(1);
        (each.remove(0), others)
    })
}

/// A value an [`crate::Operation`] tells of a record it cannot be done with yet: a field of it, or worked out in SQL.
pub struct Told<T> {
    schema: fn() -> Json,
    says: Box<Says>,
    suffixes: &'static [&'static str],
    read: fn(&Row, &str) -> Result<Json>,
    /// The field it is, for whom its rule lets see it.
    field: Option<&'static str>,
    of: std::marker::PhantomData<fn() -> T>,
}
type Says = dyn Fn(&mut Asked<'_>) -> Vec<String> + Send + Sync;

fn read<V: Field + Serialize>(row: &Row, name: &str) -> Result<Json> {
    // By their names: they do not stand where a record has its fields.
    let mut nowhere = usize::MAX;
    Ok(serde_json::to_value(V::read(row, name, &mut nowhere)?)?)
}

impl<T> Told<T> {
    /// Worked out in SQL, as [`Rule::new`] is written: `Told::new::<i64, _>(|asked| [format!("{}most - {}taken", asked.prefix,
    /// asked.prefix)])`. A `Money` or a `Quantity` is two, the amount and its currency or unit. Whoever may do the operation is told
    /// it, whatever it is worked out of: nothing in it may be what he does not see. Where it may be empty, it is an `Option`.
    pub fn new<V: Field + Schema + Serialize, const N: usize>(
        says: impl Fn(&mut Asked<'_>) -> [String; N] + Send + Sync + 'static,
    ) -> Self {
        const {
            assert!(
                N == V::SUFFIXES.len(),
                "one expression for each column of the value: two of money, two of a quantity, else one"
            );
        }
        Self {
            schema: V::schema,
            says: Box::new(move |asked| says(asked).into()),
            suffixes: V::SUFFIXES,
            read: read::<V>,
            field: None,
            of: std::marker::PhantomData,
        }
    }
}

/// A field of the record itself. Who does not see it whole is told nothing in its place, `null`.
impl<T: 'static, V: Field + Schema + Serialize + 'static> From<Column<T, V>> for Told<T> {
    fn from(column: Column<T, V>) -> Self {
        const {
            assert!(
                !V::REF,
                "a refusal tells no Ref: what it names is told by the record itself, to whom sees it"
            );
        }
        Self {
            schema: V::schema,
            says: Box::new(move |asked| {
                let columns = V::SUFFIXES.iter();
                columns
                    .map(|suffix| format!("{}{}{suffix}", asked.prefix, column.name))
                    .collect()
            }),
            suffixes: V::SUFFIXES,
            read: read::<V>,
            field: Some(column.name),
            of: std::marker::PhantomData,
        }
    }
}

impl<T: Resource> Told<T> {
    pub(crate) fn schema(&self) -> fn() -> Json {
        self.schema
    }
    /// The columns that say it, called so, asked by the rights of one.
    pub(crate) fn columns(
        &self,
        db: &Reader,
        (turn, prefix): (Option<&StandsFor>, &str),
        name: &str,
        params: &mut crate::Params,
    ) -> Vec<String> {
        let says = (self.says)(&mut Asked {
            caller: db.caller(),
            now: db.now(),
            params,
            prefix,
            places: &db.context().places,
            turn,
            denied: false,
            somebody: None,
            unshared: false,
        });
        let each = says.iter().zip(self.suffixes);
        let mut all: Vec<_> = each
            .map(|(says, suffix)| format!("({says}) AS \"{name}{suffix}\""))
            .collect();
        if let Some(rule) = self.ruled() {
            let sees = rule.said(db.here(), prefix, params);
            all.push(format!("({sees}) IS TRUE AS \"sees {name}\""));
        }
        all
    }
    fn ruled(&self) -> Option<Rule<T>> {
        let field = self.field?;
        let mut rules = T::fields_seen().into_iter();
        rules.find(|one| one.name() == field).map(|one| one.who)
    }
    pub(crate) fn read(&self, row: &Row, name: &str) -> Result<Json> {
        if self.ruled().is_some() && !row.try_get::<_, bool>(format!("sees {name}").as_str())? {
            return Ok(Json::Null);
        }
        (self.read)(row, name)
    }
}
