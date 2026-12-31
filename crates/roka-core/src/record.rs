use std::marker::PhantomData;

use jiff::{
    Timestamp,
    civil::{Date, DateTime, Time},
};
use roka_database::Param;
use roka_values::{Decimal, Money, Quantity, Serial};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use tokio_postgres::{
    Error as PgError, Row,
    types::{FromSql, ToSql},
};
use uuid::Uuid;

use crate::Params;

pub use tokio_postgres::types::{IsNull, Type, private::BytesMut};

pub type SqlError = Box<dyn std::error::Error + Sync + Send>;

/// A row: `#[derive(Record)]` writes this.
pub trait Record: Sized + Send + Sync + 'static {
    /// Its JSON has all its fields, each as it is (no `#[serde(skip)]`, `with` and such). What changed of a
    /// [`Resource`](crate::Resource) is told by its JSON, so one has to be: a field left out would not be saved.
    const WHOLE: bool;
    /// Fields that are left out of the audit.
    const SECRET: &'static [&'static str];
    /// Fields that are kept sealed ([`crate::Sealed`]), each with whether it is found by a mark ([`crate::Marked`]).
    const SEALED: &'static [(&'static str, bool)];
    /// Fields that are personal data of whom the record is about (`#[record(personal)]`): what the audit kept of them goes with him.
    const PERSONAL: &'static [&'static str];
    /// What each of those becomes when the account it is of goes: `NULL` or `''`.
    const PERSONAL_EMPTY: &'static [&'static str];
    /// Each field, with how many columns it has, in order.
    fn fields() -> &'static [(&'static str, usize)];
    /// The columns of all fields, in order.
    fn columns() -> &'static [String];
    /// How each of those columns has to be, in order.
    fn kept() -> Vec<Kept>;
    /// Its fields that hold the id of another record, the field `id` not among them.
    fn points() -> &'static [Pointer];
    fn read(row: &Row) -> Result<Self, PgError>;
    /// The same out of columns named `whole <column>`, which stand at the end: what is there, where he who asks does not see all.
    fn read_whole(row: &Row) -> Result<Self, PgError>;
    fn write(&self, into: &mut Vec<Param>);
    /// What is in its field `id`, if it has one that is an id.
    fn id(&self) -> Option<Uuid> {
        None
    }
    /// The id in the field of this name, if it has one that holds an id.
    fn uuid_in(&self, field: &str) -> Option<Uuid>;
    /// The field of this name, if it is a whole number of eight bytes.
    fn number_in(&mut self, field: &str) -> Option<&mut i64>;
}

/// A field that holds the id of another record.
#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    pub field: &'static str,
    /// The type it is the id of, as the code calls it.
    pub to: &'static str,
    /// Which types of file it takes (`#[record(types = PICTURES)]`), where that is less than all the system takes.
    pub types: Option<&'static [&'static str]>,
    /// The file belongs to another record, and is only named here (`#[record(elsewhere)]`).
    pub elsewhere: bool,
    /// It is answered with what that one is called ([`crate::Ref`]).
    pub labelled: bool,
}

/// What a column has to be for a field to be kept in it.
#[derive(Clone)]
pub struct Kept {
    /// The field, which has more columns than this one if it is a [`Money`] or a [`Quantity`].
    pub field: &'static str,
    pub column: String,
    /// The field can be empty.
    pub optional: bool,
    /// It is, for those it is hidden from ([`crate::hidden`]): whether anything is empty in the table it does not say.
    pub hidden: bool,
    /// The words it can be, where it is one of a few the program has.
    pub words: &'static [&'static str],
    /// It is a [`Serial`]: an index of it is one of `roka.serial(…)`.
    pub serial: bool,
    /// Whether it can be read out of a column of this type, and written into one.
    pub reads: fn(&Type) -> bool,
    pub writes: fn(&Type) -> bool,
}

impl Kept {
    /// A value of type `T` in the column this field has with this added to its name.
    pub fn of<T: ToSql + FromSql<'static>>(
        field: &'static str,
        suffix: &str,
        optional: bool,
    ) -> Self {
        Self {
            field,
            column: format!("{field}{suffix}"),
            optional,
            hidden: false,
            words: &[],
            serial: false,
            reads: <T as FromSql>::accepts,
            writes: <T as ToSql>::accepts,
        }
    }
    /// The type a column made for it has, as SQL says it; none where it is a type of the system's own that none of the usual fits.
    pub fn usual(&self) -> Option<&'static str> {
        let usual = [
            (Type::TEXT, "text"),
            (Type::BOOL, "boolean"),
            (Type::INT2, "smallint"),
            (Type::INT4, "integer"),
            (Type::INT8, "bigint"),
            (Type::FLOAT4, "real"),
            (Type::FLOAT8, "double precision"),
            (Type::NUMERIC, "numeric"),
            (Type::DATE, "date"),
            (Type::TIME, "time"),
            (Type::TIMESTAMPTZ, "timestamptz"),
            (Type::TIMESTAMP, "timestamp"),
            (Type::UUID, "uuid"),
            (Type::JSONB, "jsonb"),
            (Type::BYTEA, "bytea"),
            (Type::INET, "inet"),
            (Type::TEXT_ARRAY, "text[]"),
            (Type::UUID_ARRAY, "uuid[]"),
            (Type::INT8_ARRAY, "bigint[]"),
        ];
        let mut fits = usual
            .into_iter()
            .filter(|(ty, _)| (self.reads)(ty) && (self.writes)(ty));
        fits.next().map(|(_, name)| name)
    }
}

/// What a field of a [`Record`] can be: kept in the column of its name, or in several as [`Money`] is (`price` and
/// `price_currency`) and [`Quantity`] (`weight` and `weight_unit`).
pub trait Field: Sized {
    /// What is added to the name of the field for each of its columns.
    const SUFFIXES: &'static [&'static str] = &[""];
    /// One can be more than another, and the database orders them as everybody does: a filter may say from where to where.
    const RANGED: bool = false;
    /// It can be empty: a filter may ask for those that are, and for those that are not.
    const OPTIONAL: bool = false;
    /// It is one of a few there are, of which an index finds none faster.
    const FEW: bool = false;
    /// It names another record, and only whoever sees that one learns which ([`crate::Ref`]).
    const REF: bool = false;
    /// Two are the same however they are written ([`Serial`]): the database compares them by `roka.serial(…)`.
    const SERIAL: bool = false;
    /// How one of several columns is written in a filter, for whoever reads what a list takes.
    const WRITTEN: &'static str = "";

    fn columns(name: &str, into: &mut Vec<String>) {
        into.extend(
            Self::SUFFIXES
                .iter()
                .map(|suffix| format!("{name}{suffix}")),
        );
    }
    /// What each of those columns has to be.
    fn kept(field: &'static str, into: &mut Vec<Kept>);
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError>;
    fn write(&self, into: &mut Vec<Param>);
    /// How it stands in a statement where it is compared, for each of its columns: as parameters.
    fn marks(&self, params: &mut Params) -> Vec<String> {
        let mut all = Vec::new();
        self.write(&mut all);
        all.into_iter().map(|value| params.push(value)).collect()
    }
    /// What stands in a statement where this column of it is compared, ordered or searched: itself, but of a [`Serial`] which one it is.
    fn compared(column: &str) -> String {
        if Self::SERIAL {
            format!("roka.serial({column})")
        } else {
            column.to_owned()
        }
    }
    /// That its columns hold one of these, of which there is one at least.
    fn one_of(values: &[Self], columns: &[String], params: &mut Params) -> String {
        let one = |value: &Self| {
            let marks = value.marks(params);
            let all = columns.iter().zip(marks);
            let all: Vec<_> = all.map(|(c, mark)| format!("{c} = {mark}")).collect();
            format!("({})", all.join(" AND "))
        };
        let any: Vec<_> = values.iter().map(one).collect();
        format!("({})", any.join(" OR "))
    }
    /// One value out of a filter; none where it is no such thing.
    fn parse(_: &str) -> Option<Self> {
        None
    }
    /// The same for what is kept as JSON in a cursor; none where it is empty.
    fn again(_: &Json) -> Option<Self> {
        None
    }
    /// The id it holds, where it is one.
    fn uuid(&self) -> Option<Uuid> {
        None
    }
    /// The type it is the id of, where it is one.
    fn points_to() -> Option<&'static str> {
        None
    }
    fn number(&mut self) -> Option<&mut i64> {
        None
    }
}

/// A value kept in one column. A type of one's own is one by `#[derive(Single)]`, which keeps it as another that is one:
/// `#[single(as = Decimal)]`.
pub trait Single: ToSql + for<'a> FromSql<'a> + Clone + Send + Sync + 'static {
    const RANGED: bool = false;
    const OPTIONAL: bool = false;
    const FEW: bool = false;
    /// It names another record, and only whoever sees that one learns which ([`crate::Ref`]).
    const REF: bool = false;
    /// Two are the same however they are written ([`Serial`]): the database compares them by `roka.serial(…)`.
    const SERIAL: bool = false;
    /// The words it can be, where it is one of a few the program has.
    const WORDS: &'static [&'static str] = &[];
    fn parse(_: &str) -> Option<Self> {
        None
    }
    fn uuid(&self) -> Option<Uuid> {
        None
    }
    fn points_to() -> Option<&'static str> {
        None
    }
    fn number(&mut self) -> Option<&mut i64> {
        None
    }
    /// The word it is, where it is one of a few the program has: it stands in a statement itself, so that an index of only some
    /// of them (`WHERE status IN ('placed', 'paid')`) can serve, which one asked with a parameter cannot.
    fn word(&self) -> Option<&'static str> {
        None
    }
}

/// A [`Field`] of which one can be more than another: what [`Column::at_least`] and the like compare. An amount of money is
/// more only than one in the same currency, a quantity than one in the same unit.
pub trait Ordered: Field + Clone + Send + Sync + 'static {}
impl<T: Ordered + Single> Ordered for Option<T> {}
impl Ordered for Money {}
impl Ordered for Option<Money> {}
impl Ordered for Quantity {}
impl Ordered for Option<Quantity> {}

impl<T: Single> Field for T {
    const RANGED: bool = <T as Single>::RANGED;
    const OPTIONAL: bool = <T as Single>::OPTIONAL;
    const FEW: bool = <T as Single>::FEW;
    const REF: bool = <T as Single>::REF;
    const SERIAL: bool = <T as Single>::SERIAL;

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept {
            words: T::WORDS,
            serial: <T as Single>::SERIAL,
            ..Kept::of::<T>(field, "", <T as Single>::OPTIONAL)
        });
    }
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError> {
        one(row, name, "", at)
    }
    fn write(&self, into: &mut Vec<Param>) {
        into.push(Box::new(self.clone()));
    }
    fn uuid(&self) -> Option<Uuid> {
        <T as Single>::uuid(self)
    }
    fn points_to() -> Option<&'static str> {
        <T as Single>::points_to()
    }
    fn number(&mut self) -> Option<&mut i64> {
        <T as Single>::number(self)
    }
    fn marks(&self, params: &mut Params) -> Vec<String> {
        vec![match self.word() {
            Some(word) => format!("'{word}'"),
            None => Self::compared(&params.add(self.clone())),
        }]
    }
    fn one_of(values: &[Self], columns: &[String], params: &mut Params) -> String {
        let column = Self::compared(&columns.join(", "));
        let words: Option<Vec<_>> = values.iter().map(Single::word).collect();
        match (words, values) {
            (Some(words), _) => format!("{column} IN ('{}')", words.join("', '")),
            (None, [one]) => format!("{column} = {}", Self::compared(&params.add(one.clone()))),
            (None, _) if <T as Single>::SERIAL => format!(
                "{column} = ANY (ARRAY(SELECT roka.serial(one) FROM unnest({}::text[]) AS one))",
                params.add(values.to_vec())
            ),
            (None, _) => format!("{column} = ANY ({})", params.add(values.to_vec())),
        }
    }
    fn parse(raw: &str) -> Option<Self> {
        <T as Single>::parse(raw)
    }
    fn again(json: &Json) -> Option<Self> {
        let raw = match json {
            Json::String(text) => text.clone(),
            Json::Number(_) | Json::Bool(_) => json.to_string(),
            Json::Null | Json::Array(_) | Json::Object(_) => return None,
        };
        <Self as Field>::parse(&raw)
    }
}

fn one<T: for<'a> FromSql<'a>>(
    row: &Row,
    name: &str,
    suffix: &str,
    at: &mut usize,
) -> Result<T, PgError> {
    let here = row
        .columns()
        .get(*at)
        .is_some_and(|c| c.name().strip_prefix(name) == Some(suffix));
    if here {
        *at += 1;
        return row.try_get(*at - 1);
    }
    row.try_get(format!("{name}{suffix}").as_str())
}

macro_rules! single {
    ($ranged:literal: $($ty:ty),*) => {$(
        impl Single for $ty {
            const RANGED: bool = $ranged;
            fn parse(raw: &str) -> Option<Self> {
                raw.parse().ok()
            }
        }
    )*};
}
single!(true: i16, i32, f32, f64, Date, DateTime, Decimal, Time, Timestamp);
single!(false: String);
impl Single for Serial {
    const SERIAL: bool = true;
    fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
}

/// What is found by some of its letters ([`crate::Listing::search`]).
pub trait Lettered: Field {}
impl Lettered for String {}
impl Lettered for Serial {}
impl<T: Lettered + Single> Lettered for Option<T> {}

impl Single for i64 {
    const RANGED: bool = true;
    fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
    fn number(&mut self) -> Option<&mut i64> {
        Some(self)
    }
}
impl Single for bool {
    const FEW: bool = true;
    fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
}

macro_rules! ordered {
    ($($ty:ty),*) => {$( impl Ordered for $ty {} )*};
}
ordered!(
    i16, i32, i64, f32, f64, Date, DateTime, Decimal, Time, Timestamp
);

impl Single for Uuid {
    fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
    fn uuid(&self) -> Option<Uuid> {
        Some(*self)
    }
}
impl Single for Json {}
impl Single for std::net::IpAddr {}
impl Single for Vec<u8> {}
impl Single for Vec<String> {}
impl Single for Vec<Uuid> {}
impl<T: 'static> Single for Vec<crate::Id<T>> {}
impl Single for Vec<i64> {}
impl<T: Serialize + DeserializeOwned + std::fmt::Debug + Clone + Send + Sync + 'static> Single
    for tokio_postgres::types::Json<T>
{
}
impl<T: Single> Single for Option<T> {
    const RANGED: bool = T::RANGED;
    const OPTIONAL: bool = true;
    const FEW: bool = T::FEW;
    const REF: bool = T::REF;
    const SERIAL: bool = T::SERIAL;
    const WORDS: &'static [&'static str] = T::WORDS;

    fn parse(raw: &str) -> Option<Self> {
        T::parse(raw).map(Some)
    }
    fn uuid(&self) -> Option<Uuid> {
        self.as_ref()?.uuid()
    }
    fn points_to() -> Option<&'static str> {
        T::points_to()
    }
    fn word(&self) -> Option<&'static str> {
        self.as_ref()?.word()
    }
}

impl Field for Money {
    const SUFFIXES: &'static [&'static str] = &["", "_currency"];
    const RANGED: bool = true;
    const WRITTEN: &'static str = "currency and amount, `EUR:1250`";

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept::of::<i64>(field, "", false));
        into.push(Kept::of::<String>(field, "_currency", false));
    }
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError> {
        Ok(Self {
            amount: one(row, name, "", at)?,
            currency: one(row, name, "_currency", at)?,
        })
    }
    fn write(&self, into: &mut Vec<Param>) {
        into.push(Box::new(self.amount));
        into.push(Box::new(self.currency.clone()));
    }
    fn parse(raw: &str) -> Option<Self> {
        let (currency, amount) = raw.split_once(':')?;
        Some(Self::new(amount.parse().ok()?, currency))
    }
    fn again(json: &Json) -> Option<Self> {
        serde_json::from_value(json.clone()).ok()
    }
}

impl Field for Option<Money> {
    const OPTIONAL: bool = true;
    const SUFFIXES: &'static [&'static str] = Money::SUFFIXES;
    const RANGED: bool = true;
    const WRITTEN: &'static str = Money::WRITTEN;

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept::of::<i64>(field, "", true));
        into.push(Kept::of::<String>(field, "_currency", true));
    }
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError> {
        let amount: Option<i64> = one(row, name, "", at)?;
        let currency: Option<String> = one(row, name, "_currency", at)?;
        Ok(amount.zip(currency).map(|(a, c)| Money::new(a, c)))
    }
    fn write(&self, into: &mut Vec<Param>) {
        into.push(Box::new(self.as_ref().map(|m| m.amount)));
        into.push(Box::new(self.as_ref().map(|m| m.currency.clone())));
    }
    fn parse(raw: &str) -> Option<Self> {
        <Money as Field>::parse(raw).map(Some)
    }
    fn again(json: &Json) -> Option<Self> {
        <Money as Field>::again(json).map(Some)
    }
}

impl Field for Quantity {
    const SUFFIXES: &'static [&'static str] = &["", "_unit"];
    const RANGED: bool = true;
    const WRITTEN: &'static str = "unit and amount, `kg:12.5`";

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept::of::<Decimal>(field, "", false));
        into.push(Kept::of::<String>(field, "_unit", false));
    }
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError> {
        Ok(Self {
            amount: one(row, name, "", at)?,
            unit: one(row, name, "_unit", at)?,
        })
    }
    fn write(&self, into: &mut Vec<Param>) {
        into.push(Box::new(self.amount));
        into.push(Box::new(self.unit.clone()));
    }
    fn parse(raw: &str) -> Option<Self> {
        let (unit, amount) = raw.split_once(':')?;
        Some(Self::new(amount.parse().ok()?, unit))
    }
    fn again(json: &Json) -> Option<Self> {
        serde_json::from_value(json.clone()).ok()
    }
}

impl Field for Option<Quantity> {
    const OPTIONAL: bool = true;
    const SUFFIXES: &'static [&'static str] = Quantity::SUFFIXES;
    const RANGED: bool = true;
    const WRITTEN: &'static str = Quantity::WRITTEN;

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept::of::<Decimal>(field, "", true));
        into.push(Kept::of::<String>(field, "_unit", true));
    }
    fn read(row: &Row, name: &str, at: &mut usize) -> Result<Self, PgError> {
        let amount: Option<Decimal> = one(row, name, "", at)?;
        let unit: Option<String> = one(row, name, "_unit", at)?;
        Ok(amount.zip(unit).map(|(a, u)| Quantity::new(a, u)))
    }
    fn write(&self, into: &mut Vec<Param>) {
        into.push(Box::new(self.as_ref().map(|q| q.amount)));
        into.push(Box::new(self.as_ref().map(|q| q.unit.clone())));
    }
    fn parse(raw: &str) -> Option<Self> {
        <Quantity as Field>::parse(raw).map(Some)
    }
    fn again(json: &Json) -> Option<Self> {
        <Quantity as Field>::again(json).map(Some)
    }
}

/// A column of the table of `T` that holds a `V`, as `#[derive(Record)]` gives them: `Order::store_id`.
pub struct Column<T, V> {
    pub name: &'static str,
    of: PhantomData<fn() -> (T, V)>,
}

impl<T, V> Column<T, V> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            of: PhantomData,
        }
    }
}
impl<T, V> Clone for Column<T, V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, V> Copy for Column<T, V> {}

impl<T, V: Field> Column<T, V> {
    pub(crate) fn sorted(self) -> Vec<String> {
        let all = V::SUFFIXES.iter().rev();
        all.map(|suffix| format!("{}{suffix}", self.name)).collect()
    }
    pub(crate) fn ordered_by(self) -> Vec<String> {
        self.sorted().iter().map(|c| V::compared(c)).collect()
    }
    pub(crate) fn columns(self) -> Vec<String> {
        let mut all = Vec::new();
        V::columns(self.name, &mut all);
        all
    }
}

/// A word that is none of those there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotOneOf(pub &'static str);
impl std::fmt::Display for NotOneOf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not one of {}", self.0)
    }
}
impl std::error::Error for NotOneOf {}

/// Rows that belong to one record of a [`Resource`](crate::Resource) and are seen as it is: the lines of an order. They are
/// read by [`crate::Reader::parts_of`], with the rule of what they belong to; a statement of one's own over their table is
/// stopped as over the table of a resource.
pub trait Part: Record {
    /// `shop.order_lines`.
    const TABLE: &'static str;
    /// The column with the id of the record they belong to.
    const OF: &'static str;
    /// The order they are given in: columns, as SQL has them after ORDER BY.
    const ORDER_BY: &'static str;
    /// The fields that tell one from the others of the same record, by their names: `&["id"]`, `&["line_no"]`. One of which the
    /// rest is another is changed then ([`crate::Tx::replace_parts`]), and rows of other tables that point at it stay. Without
    /// them it is taken away and a new one put in.
    const KEY: &'static [&'static str] = &[];
    type Of: crate::Resource;
    /// The id of the record it says it belongs to: what is in its column [`Part::OF`].
    fn of(&self) -> Option<Uuid> {
        self.uuid_in(Self::OF)
    }
}
