//! What has to be filled in for something that is done: asked before it is done, and asked again where it is. What it looks like follows
//! from what is sent for it; what hangs on the record it is done to, or on who does it (what there is to choose from, how much at
//! most), is said once, by [`Asks::form`], for the page that asks and for the check of what came. So a page offers nothing that is
//! refused, and nobody sends what no page would have offered him.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    future::Future,
    marker::PhantomData,
};

use anyhow::anyhow;
use jiff::{
    Timestamp,
    civil::{Date, DateTime, Time},
};
use roka_database::{Batch, Got};
use roka_schema::{
    AMOUNT, ANSWERED_FOR, Entry, Fault, Fields, Holds, LABEL_OF, MayBeLeftOut, OF, Shape,
    is_nullable,
};
use roka_values::{Decimal, Money, Quantity};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::{
    Can, Id, Operation, Params, Reader, Refusal, Resource, Result, Rule, Schema, Tx, WhyNot,
    label::Called, nobody,
};

/// So many are given to choose from; the rest is found by some letters of what it is called.
const MOST_CHOICES: usize = 200;
/// Whoever sends a thousand things wrong needs no thousand answers.
const MOST_FAULTS: usize = 50;
/// What stands before a field in the address, to look for what there is to choose from there: `like.product_id=tea`.
const LIKE: &str = "like.";
/// What stands before a field in the address, to say what stands in it so far: `given.store_id=…`.
const GIVEN: &str = "given.";

/// What is sent for something, with what is asked of whoever fills it in: `Route::asks::<Refund>()`. Where it is done, [`Tx::lock_for`]
/// or [`Tx::fits`] checks by the same.
pub trait Asks: Fields + Sized + Send + Sync + 'static {
    /// The record it is done to, which its address names; [`New`] where it makes something.
    type Of: Standing;
    /// The operation of that record it is, as [`Resource::operations`] has it. Nothing is said of it where it makes something new.
    fn operation() -> Operation<Self::Of> {
        Operation::from(nobody())
    }
    /// Says of its fields what does not follow from what they are. `of` is the record as the caller sees it where the form is asked,
    /// and all of it where it is done: a bound worked out of a field he does not see is kept, and not told.
    ///
    /// What is refused here (`check(open, "closed_today")?`) cannot be done now, and the page is told why.
    fn form(
        form: &mut Form<Self>,
        of: &Self::Of,
        db: &Reader,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// What something is done to: a record, or [`New`].
pub trait Standing: Sized + Send + Sync + 'static {
    /// The type of record it is.
    const RECORD: Option<fn() -> &'static str>;
    #[doc(hidden)]
    fn about(
        db: &Reader,
        id: Option<Uuid>,
        operation: &Operation<Self>,
    ) -> impl Future<Output = Result<(Self, Option<Can>)>> + Send;
}

/// Nothing is there yet: it is made.
#[derive(Clone, Copy, Debug)]
pub struct New;

impl Standing for New {
    const RECORD: Option<fn() -> &'static str> = None;
    async fn about(
        _: &Reader,
        _: Option<Uuid>,
        _: &Operation<Self>,
    ) -> Result<(Self, Option<Can>)> {
        Ok((Self, None))
    }
}
impl<T: Resource> Standing for T {
    const RECORD: Option<fn() -> &'static str> = Some(std::any::type_name::<T>);
    async fn about(
        db: &Reader,
        id: Option<Uuid>,
        operation: &Operation<Self>,
    ) -> Result<(Self, Option<Can>)> {
        let id = id.ok_or_else(Refusal::not_found)?;
        let (it, can) = db.about_to(Id::new(id), operation).await?;
        Ok((it, Some(can)))
    }
}

/// One value that is less than another, or more. Money is compared with money of the same currency alone, a quantity with one of the
/// same unit.
pub trait Measured: Serialize + DeserializeOwned + Send + Sync + 'static {
    fn beside(&self, other: &Self) -> Option<Ordering>;
}
macro_rules! measured {
    ($($ty:ty),*) => {$(
        impl Measured for $ty {
            fn beside(&self, other: &Self) -> Option<Ordering> {
                self.partial_cmp(other)
            }
        }
    )*};
}
measured!(
    i16, i32, i64, u16, u32, u64, usize, f32, f64, Decimal, Date, DateTime, Time, Timestamp
);
impl Measured for Money {
    fn beside(&self, other: &Self) -> Option<Ordering> {
        (self.currency == other.currency).then(|| self.amount.cmp(&other.amount))
    }
}
impl Measured for Quantity {
    fn beside(&self, other: &Self) -> Option<Ordering> {
        (self.unit == other.unit).then(|| self.amount.cmp(&other.amount))
    }
}

/// What is asked of whoever fills in a `T`: said by [`Asks::form`], field by field (`form.most(Refund::amount, order.total)`).
pub struct Form<T> {
    asked: Asked,
    /// What stands in it so far.
    given: Map<String, Json>,
    looked_at: BTreeSet<&'static str>,
    wrong: Option<String>,
    of: PhantomData<fn() -> T>,
}

/// What is said of each field, by its name.
type Asked = BTreeMap<&'static str, Asking>;

#[derive(Default)]
struct Asking {
    choices: Option<Choices>,
    least: Option<Bound>,
    most: Option<Bound>,
    fewest: Option<usize>,
    count: Option<usize>,
    required: bool,
    not_asked: bool,
    usual: Option<Json>,
    not_now: Vec<(Json, WhyNot)>,
    within: Asked,
}

enum Choices {
    These(Vec<Json>),
    Records(Box<dyn Chosen>),
}

struct Bound {
    is: Json,
    beside: fn(&Json, &Json) -> Option<Ordering>,
}
impl Bound {
    fn new<V: Measured>(is: &V) -> serde_json::Result<Self> {
        Ok(Self {
            is: serde_json::to_value(is)?,
            beside: |one, other| {
                let read = |json: &Json| V::deserialize(json).ok();
                read(one)?.beside(&read(other)?)
            },
        })
    }
}

/// The records of a kind that can be chosen.
trait Chosen: Send + Sync {
    /// `(id, label)`, in the order of what they are called.
    fn choices(&self, db: &Reader, like: Option<&str>, params: &mut Params) -> Result<String>;
    /// Those of these that can be: `(id)`.
    fn among(&self, db: &Reader, these: Vec<Uuid>, params: &mut Params) -> Result<String>;
}

impl<O: Resource> Chosen for Rule<O> {
    fn choices(&self, db: &Reader, like: Option<&str>, params: &mut Params) -> Result<String> {
        db.known::<O>()?;
        db.watch_table(O::TABLE);
        let called = Called::by::<O>(db, "chosen", params);
        let mut may = self.chosen(db, params);
        if let Some(like) = like {
            may = format!("{may} AND {}", called.like(like, params));
        }
        Ok(format!(
            "SELECT chosen.id, {} FROM {} AS chosen WHERE {may} ORDER BY {}chosen.id LIMIT {}",
            called.label(),
            O::TABLE,
            called.order(),
            MOST_CHOICES + 1
        ))
    }
    fn among(&self, db: &Reader, these: Vec<Uuid>, params: &mut Params) -> Result<String> {
        db.known::<O>()?;
        let these = params.add(these);
        Ok(format!(
            "SELECT chosen.id FROM {} AS chosen WHERE chosen.id = ANY ({these}) AND {}",
            O::TABLE,
            self.chosen(db, params)
        ))
    }
}
impl<O: Resource> Rule<O> {
    /// That he sees one, and that it can be chosen.
    fn chosen(&self, db: &Reader, params: &mut Params) -> String {
        let sees = crate::label::sees::<O>(db, "chosen", params);
        format!("{sees} AND {}", db.rule_at(self, "chosen.", params))
    }
}

impl<T> Form<T> {
    fn new(given: Map<String, Json>) -> Self {
        Self {
            asked: Asked::new(),
            given,
            looked_at: BTreeSet::new(),
            wrong: None,
            of: PhantomData,
        }
    }
    fn of(&mut self, name: &'static str) -> &mut Asking {
        self.asked.entry(name).or_default()
    }
    fn is_wrong(&mut self, why: String) {
        self.wrong.get_or_insert(why);
    }
    fn json(&mut self, name: &str, value: impl Serialize) -> Json {
        serde_json::to_value(value).unwrap_or_else(|error| {
            self.is_wrong(format!("{name}: {error}"));
            Json::Null
        })
    }

    /// What stands in another field so far, for what hangs on it: `form.given(PlaceOrder::store_id)`. A page is told to ask again when
    /// that changes. None: nothing yet, or nothing that can be. It is a plain value, or some of one: what an address can say.
    pub fn given<V: Holds<I>, I: DeserializeOwned>(&mut self, field: Entry<T, V>) -> Option<I> {
        self.looked_at.insert(field.name);
        let is = self.given.get(field.name).filter(|is| !is.is_null())?;
        serde_json::from_value(is.clone()).ok()
    }
    /// One of the records this rule lets, of those he sees: `form.among(Refund::account, Account::of.is(order.customer_id))`.
    pub fn among<V: Holds<Id<O>>, O: Resource>(
        &mut self,
        field: Entry<T, V>,
        rule: Rule<O>,
    ) -> &mut Self {
        self.choices(field.name, Choices::Records(Box::new(rule)))
    }
    /// One of these.
    pub fn one_of<V: Holds<I>, I: Serialize>(
        &mut self,
        field: Entry<T, V>,
        these: impl IntoIterator<Item = I>,
    ) -> &mut Self {
        let these = these.into_iter().map(|one| self.json(field.name, one));
        let these = these.collect();
        self.choices(field.name, Choices::These(these))
    }
    /// This one of those there are to choose from cannot be chosen now, for this reason: it stands among them and tells it. Sent all the
    /// same it is `not_among` them. What he may never have is left out of them, and not told of.
    pub fn not_now<V: Holds<I>, I: Serialize>(
        &mut self,
        field: Entry<T, V>,
        this: I,
        why: impl Into<WhyNot>,
    ) -> &mut Self {
        let this = self.json(field.name, this);
        self.of(field.name).not_now.push((this, why.into()));
        self
    }
    fn choices(&mut self, name: &'static str, choices: Choices) -> &mut Self {
        if self.of(name).choices.replace(choices).is_some() {
            self.is_wrong(format!(
                "{name}: what there is to choose from is said twice, and one of both would not count"
            ));
        }
        self
    }
    pub fn least<V: Holds<I>, I: Measured>(&mut self, field: Entry<T, V>, is: I) -> &mut Self {
        match Bound::new(&is) {
            Ok(bound) => self.of(field.name).least = Some(bound),
            Err(error) => self.is_wrong(format!("{}: {error}", field.name)),
        }
        self
    }
    pub fn most<V: Holds<I>, I: Measured>(&mut self, field: Entry<T, V>, is: I) -> &mut Self {
        match Bound::new(&is) {
            Ok(bound) => self.of(field.name).most = Some(bound),
            Err(error) => self.is_wrong(format!("{}: {error}", field.name)),
        }
        self
    }
    /// Of several: so many at least, and at most.
    pub fn count<V: Holds<Vec<I>>, I>(
        &mut self,
        field: Entry<T, V>,
        range: std::ops::RangeInclusive<usize>,
    ) -> &mut Self {
        let of = self.of(field.name);
        (of.fewest, of.count) = (Some(*range.start()), Some(*range.end()));
        self
    }
    /// It is needed this time, though not always.
    pub fn required<V: MayBeLeftOut>(&mut self, field: Entry<T, V>) -> &mut Self {
        self.of(field.name).required = true;
        self
    }
    /// It is not asked this time: a page has no field for it, and whoever sends it all the same is refused.
    pub fn not_asked<V: MayBeLeftOut>(&mut self, field: Entry<T, V>) -> &mut Self {
        self.of(field.name).not_asked = true;
        self
    }
    /// What stands there before he writes anything. A record he does not see is not told. Not of a field somebody answers for
    /// (`#[form(answered_for)]`): what stands there he would no longer choose.
    pub fn usual<V: Holds<I>, I: Serialize>(&mut self, field: Entry<T, V>, is: I) -> &mut Self {
        let is = self.json(field.name, is);
        self.of(field.name).usual = Some(is);
        self
    }
    /// What is asked in each of several rows, or within one that is a thing by itself: `form.each(PlaceOrder::lines, |line:
    /// &mut Form<WantedLine>| …)`. It is said once, and the same for every row.
    pub fn each<V: Holds<R>, R: Fields>(
        &mut self,
        field: Entry<T, V>,
        says: impl FnOnce(&mut Form<R>),
    ) -> &mut Self {
        let mut within = Form::new(Map::new());
        says(&mut within);
        let looked_at = within.looked_at.first().map(|name| {
            format!(
                "{}: what stands in {name} is looked at, and what is asked in a row is the same for all of them",
                field.name
            )
        });
        if let Some(why) = within.wrong.or(looked_at) {
            self.is_wrong(why);
        }
        self.of(field.name).within = within.asked;
        self
    }
}

impl<T: Asks> Form<T> {
    /// What is said of it, for what stands in it so far.
    async fn said(given: Map<String, Json>, of: &T::Of, db: &Reader) -> Result<Self> {
        let mut form = Self::new(given);
        T::form(&mut form, of, db).await?;
        form.right()
    }
    fn right(self) -> Result<Self> {
        match self.wrong {
            Some(why) => Err(anyhow!("the form of {}: {why}", std::any::type_name::<T>()).into()),
            None => Ok(self),
        }
    }
}

/// What a form is asked of, worked out once: when the program starts.
pub struct Plan {
    schema: Json,
    shape: Shape,
}

impl Plan {
    pub fn of<T: Asks>() -> Result<Self, String> {
        let schema = T::schema();
        let shape = Shape::new(&schema)?;
        Ok(Self { schema, shape })
    }
    /// What cannot be asked so, though the form looks at it: no address says what stands there.
    fn not_said(&self, looked_at: &BTreeSet<&'static str>) -> Option<String> {
        let mut all = fields_of(&self.schema);
        let (name, _) =
            all.find(|(name, schema)| looked_at.contains(name.as_str()) && !is_plain(schema))?;
        Some(format!(
            "it looks at what stands in {name}, which is no plain value: an address cannot say it"
        ))
    }
    /// What is said to stand usually in a field somebody answers for.
    fn chosen_for_him(&self, said: &Asked) -> Option<String> {
        chosen_for_him(&self.schema, said).map(|name| {
            format!("somebody answers for {name}, and what stands there usually is said for him")
        })
    }
    /// What an address can say of it: what stands there so far, and what is looked for among what there is to choose from.
    pub fn parameters(&self) -> Vec<Json> {
        let mut all = Vec::new();
        for (name, schema) in fields_of(&self.schema) {
            if is_plain(schema) {
                all.push(json!({"name": format!("{GIVEN}{name}"), "in": "query", "required": false, "schema": schema,
                    "description": "What stands there so far: only of a field that says `again` is it asked."}));
            }
        }
        let mut named = Vec::new();
        ids_at(&self.schema, "", &mut named);
        for at in named {
            all.push(json!({"name": format!("{LIKE}{at}"), "in": "query", "required": false, "schema": {"type": "string", "maxLength": 100},
                "description": "Some letters of what it is called, to choose from where there are more than are given."}));
        }
        all
    }

    /// Takes the address apart. What stands in a field and cannot be there is as if nothing did: he is still writing.
    fn read(&self, query: &[(String, String)]) -> Result<(Map<String, Json>, Likes)> {
        let Shape::Object { members, .. } = &self.shape else {
            return Err(anyhow!("a form is of a struct").into());
        };
        let mut named = Vec::new();
        ids_at(&self.schema, "", &mut named);
        let (mut given, mut likes, mut faults) = (Map::new(), Likes::new(), Vec::new());
        for (name, word) in query {
            if let Some(at) = name
                .strip_prefix(LIKE)
                .filter(|at| named.iter().any(|n| n == at))
            {
                let word = word.trim();
                if !word.is_empty() {
                    likes.insert(at.to_owned(), word.to_owned());
                }
                continue;
            }
            let member = name.strip_prefix(GIVEN).and_then(|name| {
                let (_, schema) = fields_of(&self.schema).find(|(field, _)| *field == name)?;
                let member = members.iter().find(|m| m.name == name)?;
                is_plain(schema).then_some(member)
            });
            let Some(member) = member else {
                faults.push(Fault::new(name.clone(), "unknown"));
                continue;
            };
            let is = member.shape.from_word(word);
            if member.shape.check(&is).is_empty() {
                given.insert(member.name.clone(), is);
            }
        }
        if faults.is_empty() {
            return Ok((given, likes));
        }
        Err(Refusal {
            faults,
            ..Refusal::new(400, "query_invalid")
        }
        .into())
    }
}
/// What is looked for, by the field it is to stand in.
type Likes = BTreeMap<String, String>;

/// What is in an `Option`, or the schema itself.
fn inner(schema: &Json) -> &Json {
    if is_nullable(schema) {
        schema.pointer("/anyOf/0").unwrap_or(schema)
    } else {
        schema
    }
}
/// What is in a list, of an `Option` of one too; none where it is none.
fn items(schema: &Json) -> Option<&Json> {
    inner(schema).get("items").map(inner)
}
/// What is said of the amount, where it is money: beside it, or in its place already.
fn amount_of(schema: &Json) -> Option<&Json> {
    let there = || schema.pointer("/properties/amount");
    let money = there()?.is_object() && schema.pointer("/properties/currency").is_some();
    money.then(|| schema.get(AMOUNT).or_else(there)).flatten()
}
/// The first field somebody answers for, with a usual value said of it all the same.
fn chosen_for_him(schema: &Json, said: &Asked) -> Option<String> {
    fields_of(schema).find_map(|(name, schema)| {
        let said = said.get(name.as_str())?;
        if said.usual.is_some() && is_answered_for(schema) {
            return Some(name.clone());
        }
        let one = items(schema).unwrap_or(inner(schema));
        chosen_for_him(one, &said.within).map(|within| format!("{name}.{within}"))
    })
}
fn is_answered_for(schema: &Json) -> bool {
    schema.get(ANSWERED_FOR).is_some()
}
fn fields_of(schema: &Json) -> impl Iterator<Item = (&String, &Json)> {
    let all = inner(schema).get("properties").and_then(Json::as_object);
    all.into_iter().flatten()
}
/// It can stand in an address: a value, or some of them.
fn is_plain(schema: &Json) -> bool {
    let one = items(schema).unwrap_or(inner(schema));
    let kind = one.get("type").and_then(Json::as_str);
    kind.is_some_and(|kind| !matches!(kind, "object" | "array"))
}
/// The way to each field in it that names a record.
fn ids_at(schema: &Json, within: &str, into: &mut Vec<String>) {
    for (name, schema) in fields_of(schema) {
        let at = format!("{within}{name}");
        let one = items(schema).unwrap_or(inner(schema));
        if one.get(OF).is_some() {
            into.push(at);
        } else {
            ids_at(one, &format!("{at}."), into);
        }
    }
}

/// What has to be filled in for something, for this one and now.
#[derive(Clone, Debug, Serialize)]
pub struct AskedForm {
    /// He can do it now.
    pub can: bool,
    /// What it needs first, as it would be refused; none where he can.
    #[serde(flatten)]
    pub why: Option<WhyNot>,
    /// Why not by the rights of those he stands in for, where that is something else.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<WhyNot>,
    pub fields: Vec<AskedField>,
    /// What the records are called that stand there usually: by their kind, and by their ids.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<&'static str, BTreeMap<Uuid, Option<String>>>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AskedField {
    pub name: String,
    #[serde(rename = "type")]
    pub what: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<&'static str>,
    pub required: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub many: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub again: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub answered_for: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Choosable>>,
    #[serde(skip_serializing_if = "is_false")]
    pub more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub least: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub most: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usual: Option<Json>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Self>,
    /// Which of the statements asks for what there is to choose from.
    #[serde(skip)]
    asks: Option<usize>,
    #[serde(skip)]
    not_now: Vec<(Json, WhyNot)>,
}
#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde gives a reference")]
fn is_false(it: &bool) -> bool {
    !it
}

#[derive(Clone, Debug, Serialize)]
pub struct Choosable {
    pub value: Json,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Why it cannot be chosen now.
    #[serde(flatten)]
    pub why: Option<WhyNot>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Range {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub least: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub most: Option<u64>,
}
impl Range {
    fn of(schema: &Json, least: &str, most: &str) -> Self {
        let end = |key: &str| schema.get(key).and_then(Json::as_u64);
        Self {
            least: end(least).filter(|least| *least > 0),
            most: end(most),
        }
    }
    fn said(self) -> Option<Self> {
        (self != Self::default()).then_some(self)
    }
}

impl Schema for AskedForm {
    fn schema() -> Json {
        json!({"type": "object", "title": "AskedForm", "description": "What has to be filled in for something, for this one and now.", "required": ["can", "fields"], "properties": {
            "can": {"type": "boolean", "description": "He can do it now."},
            "code": {"type": "string", "description": "What it needs first, as it would be refused; left out where he can."},
            "values": {"type": "object", "description": "What is told with the code, by name."},
            "others": {"type": "array", "items": WhyNot::schema(), "description": "Why not by the rights of those he stands in for, where that is something else."},
            "fields": {"type": "array", "items": AskedField::schema(), "description": "What is asked, in its order; a field that is not for him, or not asked this time, is not there."},
            "labels": {"type": "object", "additionalProperties": {"type": "object", "additionalProperties": {"anyOf": [{"type": "string"}, {"type": "null"}]}}, "description": "What the records are called that stand there usually: by their kind (`of`), and by their ids."}
        }})
    }
}
impl Schema for AskedField {
    fn schema() -> Json {
        let range = |about: &str| json!({"type": "object", "description": about, "properties": {"least": {"type": "integer"}, "most": {"type": "integer"}}});
        json!({"type": "object", "title": "AskedField", "description": "One field of what is sent.", "required": ["name", "type", "required"], "properties": {
            "name": {"type": "string", "description": "What it is sent by."},
            "type": {"type": "string", "enum": TYPES, "description": "What is written there: `id` names a record, of the kind that `of` says; `choice` is one of the options; `row` has fields of its own."},
            "of": {"type": "string", "description": "The kind of record it names."},
            "required": {"type": "boolean"},
            "many": {"type": "boolean", "description": "Several of them, as a list."},
            "again": {"type": "boolean", "description": "What else is asked hangs on it: when it has changed, the form is asked again with it."},
            "answered_for": {"type": "boolean", "description": "Somebody answers for what is chosen here: a page chooses nothing beforehand, not even where there is only one."},
            "options": {"type": "array", "description": "What there is to choose from; left out where that is not said.", "items": {"type": "object", "title": "AskedOption", "required": ["value"], "properties": {
                "value": {}, "label": {"type": "string", "description": "What a record is called; a word is put into the language of the page by the page."},
                "code": {"type": "string", "description": "Why it cannot be chosen now; left out where it can."},
                "values": {"type": "object", "description": "What is told with the code, by name."}
            }}},
            "more": {"type": "boolean", "description": "There are more to choose from: `like.<name>=` finds them by some letters."},
            "least": {"description": "Not less than this."},
            "most": {"description": "Not more than this."},
            "length": range("How many letters."),
            "count": range("How many of them, where they are several."),
            "usual": {"description": "What stands there before he writes anything."},
            "fields": {"type": "array", "items": {"$ref": "#/components/schemas/AskedField"}, "description": "What a row has."}
        }})
    }
}

/// What can be written in a field.
const TYPES: &[&str] = &[
    "any",
    "boolean",
    "choice",
    "currency",
    "date",
    "decimal",
    "email",
    "id",
    "integer",
    "local_date_time",
    "money",
    "number",
    "quantity",
    "rate",
    "row",
    "text",
    "time",
    "timestamp",
    "unit",
    "uuid",
];
fn what(schema: &Json) -> &'static str {
    let is = |key: &str| schema.get(key).and_then(Json::as_str).unwrap_or_default();
    match (is("type"), is("format"), is("title")) {
        ("object", _, "Money") => "money",
        ("object", _, "Quantity") => "quantity",
        ("object", _, _) if schema.get("properties").is_some() => "row",
        ("boolean", _, _) => "boolean",
        ("integer", _, _) => "integer",
        ("number", _, _) => "number",
        ("string", _, _) if schema.get("enum").is_some() => "choice",
        ("string", "uuid", _) if schema.get(OF).is_some() => "id",
        ("string", "uuid", _) => "uuid",
        ("string", "date-time", _) => "timestamp",
        ("string", "date", _) => "date",
        ("string", "local-date-time", _) => "local_date_time",
        ("string", "local-time", _) => "time",
        ("string", "currency", _) => "currency",
        ("string", "unit", _) => "unit",
        ("string", "decimal", _) => "decimal",
        ("string", "rate", _) => "rate",
        ("string", "email", _) => "email",
        ("string", _, _) => "text",
        _ => "any",
    }
}
/// The bound a type has anyway: nobody is told that a number has 32 bits.
fn of_its_type(bound: &Json) -> bool {
    let ends = [
        i64::from(i16::MIN),
        i64::from(i16::MAX),
        i64::from(i32::MIN),
        i64::from(i32::MAX),
        i64::from(u16::MAX),
        i64::from(u32::MAX),
    ];
    bound.as_i64().is_some_and(|bound| ends.contains(&bound))
}

/// What is still to be asked of the database for a form, all in one trip.
struct Asker<'a> {
    db: &'a Reader,
    likes: &'a Likes,
    batch: Batch,
    statements: usize,
    /// The records that stand somewhere usually, each of its type.
    usual: Vec<(String, Uuid)>,
}

impl Asker<'_> {
    /// The fields in the order they are written in.
    fn fields(
        &mut self,
        schema: &Json,
        said: &Asked,
        within: &str,
        (without, again): (&[&'static str], &BTreeSet<&'static str>),
    ) -> Result<Vec<AskedField>> {
        let nothing = Asking::default();
        let required = inner(schema).get("required").and_then(Json::as_array);
        let mut all = Vec::new();
        for (name, schema) in fields_of(schema) {
            let said = said.get(name.as_str()).unwrap_or(&nothing);
            if said.not_asked || without.contains(&name.as_str()) {
                continue;
            }
            let needed = required.is_some_and(|all| all.iter().any(|one| one == name));
            let at = format!("{within}{name}");
            let mut field = self.field(schema, said, &at)?;
            field.name.clone_from(name);
            field.required = said.required || needed;
            field.again = again.contains(name.as_str());
            all.push(field);
        }
        Ok(all)
    }

    fn field(&mut self, schema: &Json, said: &Asking, at: &str) -> Result<AskedField> {
        let several = items(schema);
        let one = several.unwrap_or(inner(schema));
        let mut field = AskedField {
            what: what(one),
            many: several.is_some(),
            answered_for: is_answered_for(schema),
            not_now: said.not_now.clone(),
            length: Range::of(one, "minLength", "maxLength").said(),
            count: several.and_then(|_| {
                let is = Range::of(inner(schema), "minItems", "maxItems");
                let number = |n: Option<usize>| n.and_then(|n| u64::try_from(n).ok());
                Range {
                    least: is.least.max(number(said.fewest).filter(|least| *least > 0)),
                    most: [is.most, number(said.count)].into_iter().flatten().min(),
                }
                .said()
            }),
            ..AskedField::default()
        };
        if let Some(of) = one.get(OF).and_then(Json::as_str) {
            // One that is no kind of a module is a plain id to whoever fills it in.
            field.of = self.db.context().kinds.of_type(of).map(|kind| kind.name);
        }
        let end = |said: &Option<Bound>, key: &str, tighter: Ordering| {
            let own = one.get(key).filter(|own| !of_its_type(own));
            match (said, own) {
                (Some(said), Some(own)) if (said.beside)(own, &said.is) == Some(tighter) => {
                    Some(own.clone())
                }
                (Some(said), _) => Some(said.is.clone()),
                (None, own) => own.cloned(),
            }
        };
        field.least = end(&said.least, "minimum", Ordering::Greater);
        field.most = end(&said.most, "maximum", Ordering::Less);
        // Of money its amount is bounded where it is written, whatever the currency.
        if let Some(amount) = amount_of(one) {
            for (at, key, tighter) in [
                (&mut field.least, "minimum", Ordering::Greater),
                (&mut field.most, "maximum", Ordering::Less),
            ] {
                let Some(own) = amount.get(key).and_then(Json::as_i64) else {
                    continue;
                };
                let said = at.as_ref().and_then(|said| said["amount"].as_i64());
                if said.is_none_or(|said| own.cmp(&said) == tighter) {
                    *at = Some(json!({ "amount": own }));
                }
            }
        }
        match &said.choices {
            Some(Choices::These(these)) => {
                let each = these.iter().map(|value| Choosable {
                    value: value.clone(),
                    label: None,
                    why: None,
                });
                field.options = Some(each.collect());
            }
            Some(Choices::Records(records)) => {
                let mut params = Params::default();
                let like = self.likes.get(at).map(String::as_str);
                let sql = records.choices(self.db, like, &mut params)?;
                self.batch
                    .read(format!("choices {at}"), sql, params.into_vec());
                field.asks = Some(self.statements);
                self.statements += 1;
            }
            None => {
                let words = one.get("enum").and_then(Json::as_array);
                field.options = words.map(|words| {
                    let each = words.iter().map(|word| Choosable {
                        value: word.clone(),
                        label: None,
                        why: None,
                    });
                    each.collect()
                });
            }
        }
        if let Some(usual) = &said.usual {
            named_in(schema, usual, &mut self.usual);
            field.usual = Some(usual.clone());
        }
        field.fields = self.fields(
            one,
            &said.within,
            &format!("{at}."),
            (&[], &BTreeSet::new()),
        )?;
        if !matches!(field.what, "row") {
            field.fields.clear();
        }
        Ok(field)
    }
}

/// Tells of what cannot be chosen now why.
fn tell_why_not(fields: &mut [AskedField]) {
    for field in fields {
        for one in field.options.iter_mut().flatten() {
            let its = field.not_now.iter().find(|(this, _)| *this == one.value);
            one.why = its.map(|(_, why)| why.clone());
        }
        tell_why_not(&mut field.fields);
    }
}

/// Puts in what there is to choose from, as it came.
fn put_in(fields: &mut [AskedField], got: &[Vec<Choosable>]) {
    for field in fields {
        if let Some(asks) = field.asks {
            let mut all = got.get(asks).cloned().unwrap_or_default();
            field.more = all.len() > MOST_CHOICES;
            all.truncate(MOST_CHOICES);
            field.options = Some(all);
        }
        put_in(&mut field.fields, got);
    }
}

/// The records a value names, each with the type it is of.
fn named_in(schema: &Json, value: &Json, into: &mut Vec<(String, Uuid)>) {
    let schema = inner(schema);
    match value {
        Json::String(id) => {
            let of = schema.get(OF).or_else(|| schema.get(LABEL_OF));
            if let (Some(of), Ok(id)) = (of.and_then(Json::as_str), id.parse()) {
                into.push((of.to_owned(), id));
            }
        }
        Json::Array(all) => {
            let one = schema.get("items").unwrap_or(&Json::Null);
            all.iter().for_each(|value| named_in(one, value, into));
        }
        Json::Object(all) => {
            for (name, schema) in fields_of(schema) {
                if let Some(value) = all.get(name) {
                    named_in(schema, value, into);
                }
            }
        }
        Json::Null | Json::Bool(_) | Json::Number(_) => {}
    }
}
/// The value without the records he does not see: as if they were not there.
fn only_seen(schema: &Json, value: &Json, sees: &impl Fn(&str, Uuid) -> bool) -> Option<Json> {
    let schema = inner(schema);
    match value {
        Json::String(id) => {
            let named = schema.get(OF).and_then(Json::as_str).zip(id.parse().ok());
            let seen = named.is_none_or(|(of, id)| sees(of, id));
            seen.then(|| value.clone())
        }
        Json::Array(all) => {
            let one = schema.get("items").unwrap_or(&Json::Null);
            let all = all.iter().filter_map(|value| only_seen(one, value, sees));
            Some(all.collect())
        }
        Json::Object(all) => {
            let mut left = all.clone();
            for (name, schema) in fields_of(schema) {
                if let Some(value) = all.get(name) {
                    let is = only_seen(schema, value, sees).unwrap_or(Json::Null);
                    left.insert(name.clone(), is);
                }
            }
            Some(left.into())
        }
        Json::Null | Json::Bool(_) | Json::Number(_) => Some(value.clone()),
    }
}

/// What a refusal says of why it cannot be done now; none where it is another matter (not his, not there, a mistake).
fn why_not(error: crate::Error) -> Result<WhyNot> {
    match error {
        crate::Error::Refused(no) if matches!(no.status, 409 | 422) => Ok(WhyNot {
            code: no.code,
            values: no.values,
        }),
        other @ (crate::Error::Refused(_) | crate::Error::Failed(_)) => Err(other),
    }
}

impl Reader {
    /// What is asked of whoever does it, for the record at the address and for him now. `query`: what stands in the form so far.
    pub async fn form<T: Asks>(
        &self,
        plan: &Plan,
        at: Option<Uuid>,
        query: &[(String, String)],
    ) -> Result<AskedForm> {
        let (given, likes) = plan.read(query)?;
        let (of, can) = T::Of::about(self, at, &T::operation()).await?;
        let mut form = Form::<T>::new(given);
        let mut why = match T::form(&mut form, &of, self).await {
            Ok(()) => None,
            Err(error) => Some(why_not(error)?),
        };
        let slip = plan.not_said(&form.looked_at);
        if let Some(why) = slip.or_else(|| plan.chosen_for_him(&form.asked)) {
            form.is_wrong(why);
        }
        let form = form.right()?;
        let (mut others, mut without) = (Vec::new(), Vec::new());
        if let Some(can) = can {
            // What the operation needs is asked first where it is done, too.
            why = can.why.or(why);
            (others, without) = (can.others, can.without);
        }
        let mut asker = Asker {
            db: self,
            likes: &likes,
            batch: Batch::default(),
            statements: 0,
            usual: Vec::new(),
        };
        let sets = (without.as_slice(), &form.looked_at);
        let mut fields = asker.fields(&plan.schema, &form.asked, "", sets)?;
        let Asker {
            mut batch,
            statements,
            usual,
            ..
        } = asker;
        let kinds = &self.context().kinds;
        let named = usual
            .iter()
            .filter_map(|(of, id)| Some((kinds.of_type(of)?.type_name, *id)));
        let types = self.ask_labels(named, &mut batch)?;
        let mut labels = BTreeMap::new();
        if statements + types.len() > 0 {
            let mut got = self.send_batch(batch).await?;
            let named = got.split_off(statements);
            let read = |got: Got| -> Result<Vec<Choosable>> {
                let rows = got.rows();
                let each = rows.iter().map(|row| {
                    Ok(Choosable {
                        value: serde_json::to_value(row.try_get::<_, Uuid>(0)?)?,
                        label: row.try_get(1)?,
                        why: None,
                    })
                });
                each.collect()
            };
            let choices = got.into_iter().map(read).collect::<Result<Vec<_>>>()?;
            put_in(&mut fields, &choices);
            let seen = crate::label::read_labels(types, named)?;
            // Of what is no kind of a module there is no rule: whoever wrote the form knows whom he tells it.
            let sees = |of: &str, id: Uuid| {
                kinds
                    .of_type(of)
                    .is_none_or(|kind| seen.contains_key(&(kind.type_name, id)))
            };
            for (field, schema) in fields.iter_mut().filter_map(|field| {
                let (_, schema) = fields_of(&plan.schema).find(|(name, _)| **name == field.name)?;
                Some((field, schema))
            }) {
                see_usual(field, schema, &sees);
            }
            for ((of, id), label) in seen {
                if let Some(kind) = kinds.of_type(of) {
                    let of_it: &mut BTreeMap<_, _> = labels.entry(kind.name).or_default();
                    of_it.insert(id, label);
                }
            }
        }
        tell_why_not(&mut fields);
        Ok(AskedForm {
            can: why.is_none(),
            why,
            others,
            fields,
            labels,
        })
    }
}

/// Takes out of what stands there usually the records he does not see, in it and in what it has within.
fn see_usual(field: &mut AskedField, schema: &Json, sees: &impl Fn(&str, Uuid) -> bool) {
    let usual = field.usual.take();
    field.usual = usual.and_then(|usual| only_seen(schema, &usual, sees));
    let one = items(schema).unwrap_or(inner(schema));
    for inner in &mut field.fields {
        if let Some((_, schema)) = fields_of(one).find(|(name, _)| **name == inner.name) {
            see_usual(inner, schema, sees);
        }
    }
}

/// One value that is to be among some records: where it stands, and which one it is.
struct Named {
    statement: usize,
    at: String,
    id: Option<Uuid>,
}

/// The check of what came by what the form says of it.
struct Checker<'a> {
    db: &'a Reader,
    faults: Vec<Fault>,
    batch: Batch,
    statements: usize,
    named: Vec<Named>,
}

impl Checker<'_> {
    /// `told`: what the form says where it is worked out of what he sees; a bound that is another there is not told.
    fn look(
        &mut self,
        sent: &[(String, &Map<String, Json>)],
        said: &Asked,
        told: &Asked,
    ) -> Result<()> {
        let nothing = Asking::default();
        for (name, said) in said {
            let told = told.get(name).unwrap_or(&nothing);
            let (mut each, mut rows) = (Vec::new(), Vec::new());
            for (within, sent) in sent {
                let at = format!("{within}{name}");
                let is = sent.get(*name).filter(|is| !is.is_null());
                match is {
                    None if said.required => self.faults.push(Fault::new(at, "required")),
                    None => {}
                    Some(_) if said.not_asked => self.faults.push(Fault::new(at, "not_asked")),
                    Some(Json::Array(all)) => {
                        self.count(&at, all.len(), said);
                        let all = all.iter().enumerate();
                        each.extend(all.map(|(nth, one)| (format!("{at}.{nth}"), one)));
                    }
                    Some(one) => each.push((at, one)),
                }
            }
            for (at, one) in &each {
                self.bound(at, one, (&said.least, &told.least), ("too_small", "least"));
                self.bound(at, one, (&said.most, &told.most), ("too_large", "most"));
                if let Json::Object(fields) = one {
                    rows.push((format!("{at}."), fields));
                }
            }
            let not_now = |one: &Json| said.not_now.iter().any(|(this, _)| this == one);
            let faults = each.iter().filter(|(_, one)| not_now(one));
            self.faults
                .extend(faults.map(|(at, _)| Fault::new(at.clone(), "not_among")));
            each.retain(|(_, one)| !not_now(one));
            match &said.choices {
                Some(Choices::These(these)) => {
                    let others = each.iter().filter(|(_, one)| !these.contains(one));
                    let faults = others.map(|(at, _)| Fault::new(at.clone(), "not_among"));
                    self.faults.extend(faults);
                }
                Some(Choices::Records(records)) if !each.is_empty() => {
                    let id = |one: &Json| one.as_str().and_then(|id| id.parse().ok());
                    let statement = self.statements;
                    self.named.extend(each.iter().map(|(at, one)| Named {
                        statement,
                        at: at.clone(),
                        id: id(one),
                    }));
                    let mut ids: Vec<Uuid> = each.iter().filter_map(|(_, one)| id(one)).collect();
                    ids.sort_unstable();
                    ids.dedup();
                    let mut params = Params::default();
                    let sql = records.among(self.db, ids, &mut params)?;
                    self.batch
                        .read(format!("among {name}"), sql, params.into_vec());
                    self.statements += 1;
                }
                Some(Choices::Records(_)) | None => {}
            }
            if !said.within.is_empty() {
                self.look(&rows, &said.within, &told.within)?;
            }
        }
        Ok(())
    }

    fn count(&mut self, at: &str, is: usize, said: &Asking) {
        let fault = match (said.fewest, said.count) {
            (Some(least), _) if is < least => Fault::new(at, "too_short").telling("least", least),
            (_, Some(most)) if is > most => Fault::new(at, "too_long").telling("most", most),
            _ => return,
        };
        self.faults.push(fault);
    }

    fn bound(
        &mut self,
        at: &str,
        one: &Json,
        (said, told): (&Option<Bound>, &Option<Bound>),
        (code, name): (&str, &str),
    ) {
        let Some(said) = said else { return };
        let beyond = if name == "least" {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        let fault = match (said.beside)(one, &said.is) {
            // Another currency, or another unit: it is no such amount.
            None => Fault::new(at, "invalid"),
            Some(is) if is != beyond => return,
            Some(_) => match told {
                Some(told) if told.is == said.is => {
                    Fault::new(at, code).telling(name, said.is.clone())
                }
                _ => Fault::new(at, code),
            },
        };
        self.faults.push(fault);
    }
}

impl Tx {
    /// Opens the record at the address to do this to it, where the operation lets him ([`Tx::lock`]) and what was sent is as its form
    /// asks ([`Asks`]): 422 with what is wrong with each field otherwise. Of the fields that are only for some
    /// ([`Operation::only`]), those that were sent are his.
    pub async fn lock_for<T>(&self, id: Id<T::Of>, input: &T) -> Result<T::Of>
    where
        T: Asks,
        T::Of: Resource,
    {
        let sent = input.sent()?;
        let operation = T::operation();
        let is_there = |name: &&'static str| sent.get(*name).is_some_and(|is| !is.is_null());
        let given: Vec<_> = operation.only.iter().map(|(name, _)| *name).collect();
        let operation = operation.given(given.into_iter().filter(|name| is_there(name)));
        let (his, whole) = self.lock_whole(id, &operation).await?;
        self.fits_with::<T>(sent, &his, whole.as_ref()).await?;
        Ok(his)
    }

    /// Refuses what was sent to make something new where it is not as its form asks ([`Asks`]): 422 with what is wrong with each field.
    pub async fn fits<T: Asks<Of = New>>(&self, input: &T) -> Result<()> {
        self.fits_with::<T>(input.sent()?, &New, None).await
    }

    /// `his`: the record as he sees it; `whole`: all of it, where that is more.
    async fn fits_with<T: Asks>(
        &self,
        sent: Map<String, Json>,
        his: &T::Of,
        whole: Option<&T::Of>,
    ) -> Result<()> {
        self.asks_its_form(std::any::type_name::<T>());
        let mut told = None;
        let form = match Form::<T>::said(sent.clone(), whole.unwrap_or(his), self).await {
            Ok(form) => form,
            Err(error) if whole.is_none() => return Err(error),
            // Worked out of what he may not see: told as far as he does.
            Err(error) => return Err(as_he_sees::<T>(error, sent, his, self).await),
        };
        if whole.is_some() {
            told = Form::<T>::said(sent.clone(), his, self).await.ok();
        }
        let mut checker = Checker {
            db: self,
            faults: Vec::new(),
            batch: Batch::default(),
            statements: 0,
            named: Vec::new(),
        };
        let nothing = Asked::new();
        let told = match (whole, &told) {
            (None, _) => &form.asked,
            (Some(_), Some(told)) => &told.asked,
            (Some(_), None) => &nothing,
        };
        checker.look(&[(String::new(), &sent)], &form.asked, told)?;
        let Checker {
            mut faults,
            batch,
            statements,
            named,
            ..
        } = checker;
        if statements > 0 {
            let mut among = Vec::new();
            for got in self.send_batch(batch).await? {
                let rows = got.rows();
                let ids = rows.iter().map(|row| row.try_get(0));
                among.push(ids.collect::<Result<BTreeSet<Uuid>, _>>()?);
            }
            let others = named.into_iter().filter(|one| {
                let these = among.get(one.statement);
                !one.id
                    .is_some_and(|id| these.is_some_and(|these| these.contains(&id)))
            });
            faults.extend(others.map(|one| Fault::new(one.at, "not_among")));
        }
        if faults.is_empty() {
            return Ok(());
        }
        faults.truncate(MOST_FAULTS);
        Err(Refusal::invalid(faults).into())
    }
}

/// The same refusal with what is told where the form is worked out of what he sees; where it is none there, he is not told the values.
async fn as_he_sees<T: Asks>(
    error: crate::Error,
    sent: Map<String, Json>,
    his: &T::Of,
    db: &Reader,
) -> crate::Error {
    let crate::Error::Refused(mut no) = error else {
        return error;
    };
    if no.values.is_empty() && no.faults.iter().all(|one| one.values.is_empty()) {
        return crate::Error::Refused(no);
    }
    let told = Form::<T>::said(sent, his, db).await.err();
    if let Some(crate::Error::Refused(told)) = told
        && told.code == no.code
    {
        return crate::Error::Refused(told);
    }
    let hide = |values: &mut crate::Tells| values.values_mut().for_each(|one| *one = Json::Null);
    hide(&mut no.values);
    no.faults.iter_mut().for_each(|one| hide(&mut one.values));
    crate::Error::Refused(no)
}
