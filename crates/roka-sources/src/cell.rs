use std::cmp::Ordering;

use jiff::{
    Timestamp,
    civil::{Date, DateTime, Time},
};
use roka_values::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, private::BytesMut};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Cell {
    Null,
    Truth(bool),
    Int(i64),
    Decimal(Decimal),
    Real(#[serde(with = "exact")] f64),
    Text(String),
    Bytes(Vec<u8>),
    Uuid(Uuid),
    Day(Date),
    Clock(Time),
    Local(DateTime),
    Moment(Timestamp),
    Json(Json),
    Many(Vec<Cell>),
}

mod exact {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(it: &f64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(it.to_bits())
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        u64::deserialize(d).map(f64::from_bits)
    }
}

pub type Values = Vec<Cell>;

#[macro_export]
macro_rules! values {
    ($($value:expr),* $(,)?) => {
        ::std::vec::Vec::<$crate::Cell>::from([$($crate::InCell::cell(&$value)),*])
    };
}

impl Cell {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
    pub(crate) fn text(&self) -> Option<&str> {
        let Self::Text(it) = self else { return None };
        Some(it)
    }

    pub(crate) fn against(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Truth(a), Self::Truth(b)) => a.partial_cmp(b),
            (Self::Int(a), Self::Int(b)) => a.partial_cmp(b),
            (Self::Int(a), Self::Decimal(b)) => Decimal::from(*a).partial_cmp(b),
            (Self::Decimal(a), Self::Int(b)) => a.partial_cmp(&Decimal::from(*b)),
            (Self::Decimal(a), Self::Decimal(b)) => a.partial_cmp(b),
            (Self::Real(a), Self::Real(b)) => a.partial_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.partial_cmp(b),
            (Self::Bytes(a), Self::Bytes(b)) => a.partial_cmp(b),
            (Self::Uuid(a), Self::Uuid(b)) => a.partial_cmp(b),
            (Self::Day(a), Self::Day(b)) => a.partial_cmp(b),
            (Self::Clock(a), Self::Clock(b)) => a.partial_cmp(b),
            (Self::Local(a), Self::Local(b)) => a.partial_cmp(b),
            (Self::Moment(a), Self::Moment(b)) => a.partial_cmp(b),
            _ => None,
        }
    }

    pub(crate) fn in_words(&self) -> Json {
        match self {
            Self::Null => Json::Null,
            Self::Truth(it) => (*it).into(),
            Self::Int(it) => (*it).into(),
            Self::Decimal(it) => it.to_string().into(),
            Self::Real(it) => (*it).into(),
            Self::Text(it) => it.as_str().into(),
            Self::Bytes(it) => format!("{} bytes", it.len()).into(),
            Self::Uuid(it) => it.to_string().into(),
            Self::Day(it) => it.to_string().into(),
            Self::Clock(it) => it.to_string().into(),
            Self::Local(it) => it.to_string().into(),
            Self::Moment(it) => it.to_string().into(),
            Self::Json(it) => it.clone(),
            Self::Many(all) => all.iter().map(Self::in_words).collect(),
        }
    }
}

pub trait InCell: Sized + Send + Sync + 'static {
    const OPTIONAL: bool = false;
    const RANGED: bool = false;
    fn cell(&self) -> Cell;
    fn out_of(cell: &Cell) -> Option<Self>;
    fn parse(_said: &str) -> Option<Self> {
        None
    }
}

macro_rules! whole {
    ($($ty:ty),*) => {$(
        impl InCell for $ty {
            const RANGED: bool = true;
            fn cell(&self) -> Cell {
                Cell::Int(i64::from(*self))
            }
            fn out_of(cell: &Cell) -> Option<Self> {
                let whole = match cell {
                    Cell::Int(n) => *n,
                    Cell::Truth(yes) => i64::from(*yes),
                    Cell::Decimal(n) if n.is_whole() => n.rounded(0).to_string().parse().ok()?,
                    _ => return None,
                };
                Self::try_from(whole).ok()
            }
            fn parse(said: &str) -> Option<Self> {
                said.parse().ok()
            }
        }
    )*};
}
whole!(i16, i32, i64);

impl InCell for bool {
    fn cell(&self) -> Cell {
        Cell::Truth(*self)
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        if let Cell::Truth(yes) = cell {
            return Some(*yes);
        }
        let Cell::Int(it @ 0..=1) = cell else {
            return None;
        };
        Some(*it == 1)
    }
    fn parse(said: &str) -> Option<Self> {
        said.parse().ok()
    }
}

impl InCell for f64 {
    const RANGED: bool = true;
    fn cell(&self) -> Cell {
        Cell::Real(*self)
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        let Cell::Real(it) = cell else { return None };
        Some(*it)
    }
    fn parse(said: &str) -> Option<Self> {
        said.parse::<Self>().ok().filter(|it| it.is_finite())
    }
}

impl InCell for Decimal {
    const RANGED: bool = true;
    fn cell(&self) -> Cell {
        Cell::Decimal(*self)
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        if let Cell::Decimal(it) = cell {
            return Some(*it);
        }
        let Cell::Int(it) = cell else { return None };
        Some((*it).into())
    }
    fn parse(said: &str) -> Option<Self> {
        said.parse().ok()
    }
}

impl InCell for String {
    fn cell(&self) -> Cell {
        Cell::Text(self.clone())
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        cell.text().map(str::to_owned)
    }
    fn parse(said: &str) -> Option<Self> {
        (!said.contains('\0')).then(|| said.to_owned())
    }
}

impl InCell for Uuid {
    fn cell(&self) -> Cell {
        Cell::Uuid(*self)
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        if let Cell::Uuid(it) = cell {
            return Some(*it);
        }
        if let Cell::Bytes(it) = cell {
            return Self::from_slice(it).ok();
        }
        cell.text()?.parse().ok()
    }
    fn parse(said: &str) -> Option<Self> {
        said.parse().ok()
    }
}

impl InCell for Vec<u8> {
    fn cell(&self) -> Cell {
        Cell::Bytes(self.clone())
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        let Cell::Bytes(it) = cell else { return None };
        Some(it.clone())
    }
}

impl InCell for Json {
    fn cell(&self) -> Cell {
        Cell::Json(self.clone())
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        if let Cell::Json(it) = cell {
            return Some(it.clone());
        }
        serde_json::from_str(cell.text()?).ok()
    }
}

macro_rules! by_the_clock {
    ($($ty:ty: $as:ident),*) => {$(
        impl InCell for $ty {
            const RANGED: bool = true;
            fn cell(&self) -> Cell {
                Cell::$as(*self)
            }
            fn out_of(cell: &Cell) -> Option<Self> {
                let Cell::$as(it) = cell else { return None };
                Some(*it)
            }
            fn parse(said: &str) -> Option<Self> {
                said.parse().ok()
            }
        }
    )*};
}
by_the_clock!(Date: Day, Time: Clock, DateTime: Local, Timestamp: Moment);

impl<V: InCell> InCell for Option<V> {
    const OPTIONAL: bool = true;
    const RANGED: bool = V::RANGED;
    fn cell(&self) -> Cell {
        self.as_ref().map_or(Cell::Null, InCell::cell)
    }
    fn out_of(cell: &Cell) -> Option<Self> {
        match cell.is_null() {
            true => Some(None),
            false => V::out_of(cell).map(Some),
        }
    }
    fn parse(said: &str) -> Option<Self> {
        V::parse(said).map(Some)
    }
}

impl InCell for &'static str {
    fn cell(&self) -> Cell {
        Cell::Text((*self).to_owned())
    }
    fn out_of(_: &Cell) -> Option<Self> {
        None
    }
}

type SqlError = Box<dyn std::error::Error + Sync + Send>;

fn unfit(what: &str, ty: &Type) -> SqlError {
    format!("{what} is given where the column is {ty}").into()
}

fn is_text(ty: &Type) -> bool {
    let known = [Type::TEXT, Type::VARCHAR, Type::BPCHAR, Type::NAME];
    known.contains(ty) || matches!(ty.kind(), Kind::Enum(_)) || ty.name() == "citext"
}

fn plain(ty: &Type) -> &Type {
    if let Kind::Domain(of) = ty.kind() {
        return plain(of);
    }
    ty
}

impl ToSql for Cell {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        let ty = plain(ty);
        match self {
            Self::Null => Ok(IsNull::Yes),
            Self::Truth(it) if *ty == Type::BOOL => it.to_sql(ty, out),
            Self::Truth(it) => Self::Int(i64::from(*it)).to_sql(ty, out),
            Self::Int(it) => match *ty {
                Type::INT8 => it.to_sql(ty, out),
                Type::INT4 => i32::try_from(*it)?.to_sql(ty, out),
                Type::INT2 => i16::try_from(*it)?.to_sql(ty, out),
                Type::OID => u32::try_from(*it)?.to_sql(ty, out),
                Type::NUMERIC => Decimal::from(*it).to_sql(ty, out),
                _ => Err(unfit("a whole number", ty)),
            },
            Self::Decimal(it) if *ty == Type::NUMERIC => it.to_sql(ty, out),
            Self::Decimal(it) if it.is_whole() => {
                let whole = it.rounded(0).to_string().parse()?;
                Self::Int(whole).to_sql(ty, out)
            }
            Self::Decimal(_) => Err(unfit("a number with decimals", ty)),
            Self::Real(it) => match *ty {
                Type::FLOAT8 => it.to_sql(ty, out),
                Type::FLOAT4 => (*it as f32).to_sql(ty, out),
                _ => Err(unfit("a fraction", ty)),
            },
            Self::Text(it) if is_text(ty) => {
                out.extend_from_slice(it.as_bytes());
                Ok(IsNull::No)
            }
            Self::Text(_) => Err(unfit("a text", ty)),
            Self::Bytes(it) if *ty == Type::BYTEA => it.to_sql(ty, out),
            Self::Bytes(_) => Err(unfit("bytes", ty)),
            Self::Uuid(it) if *ty == Type::UUID => it.to_sql(ty, out),
            Self::Uuid(it) => Self::Text(it.to_string()).to_sql(ty, out),
            Self::Day(it) if *ty == Type::DATE => it.to_sql(ty, out),
            Self::Day(_) => Err(unfit("a day", ty)),
            Self::Clock(it) if *ty == Type::TIME => it.to_sql(ty, out),
            Self::Clock(_) => Err(unfit("a time of day", ty)),
            Self::Local(it) if *ty == Type::TIMESTAMP => it.to_sql(ty, out),
            Self::Local(_) => Err(unfit("a time without a zone", ty)),
            Self::Moment(it) if *ty == Type::TIMESTAMPTZ => it.to_sql(ty, out),
            Self::Moment(_) => Err(unfit("a moment", ty)),
            Self::Json(it) if [Type::JSON, Type::JSONB].contains(ty) => it.to_sql(ty, out),
            Self::Json(it) => Self::Text(it.to_string()).to_sql(ty, out),
            Self::Many(all) if matches!(ty.kind(), Kind::Array(_)) => all.to_sql(ty, out),
            Self::Many(_) => Err(unfit("several", ty)),
        }
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    tokio_postgres::types::to_sql_checked!();
}

impl<'a> FromSql<'a> for Cell {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, SqlError> {
        let ty = plain(ty);
        Ok(match *ty {
            Type::BOOL => Self::Truth(FromSql::from_sql(ty, raw)?),
            Type::INT8 => Self::Int(FromSql::from_sql(ty, raw)?),
            Type::INT4 => Self::Int(i32::from_sql(ty, raw)?.into()),
            Type::INT2 => Self::Int(i16::from_sql(ty, raw)?.into()),
            Type::OID => Self::Int(u32::from_sql(ty, raw)?.into()),
            Type::NUMERIC => Self::Decimal(FromSql::from_sql(ty, raw)?),
            Type::FLOAT8 => Self::Real(FromSql::from_sql(ty, raw)?),
            Type::FLOAT4 => Self::Real(f32::from_sql(ty, raw)?.into()),
            Type::BYTEA => Self::Bytes(raw.to_vec()),
            Type::UUID => Self::Uuid(FromSql::from_sql(ty, raw)?),
            Type::DATE => Self::Day(FromSql::from_sql(ty, raw)?),
            Type::TIME => Self::Clock(FromSql::from_sql(ty, raw)?),
            Type::TIMESTAMP => Self::Local(FromSql::from_sql(ty, raw)?),
            Type::TIMESTAMPTZ => Self::Moment(FromSql::from_sql(ty, raw)?),
            Type::JSON | Type::JSONB => Self::Json(FromSql::from_sql(ty, raw)?),
            _ if is_text(ty) => Self::Text(std::str::from_utf8(raw)?.to_owned()),
            _ if matches!(ty.kind(), Kind::Array(_)) => {
                let all: Vec<Option<Self>> = FromSql::from_sql(ty, raw)?;
                let all = all.into_iter().map(|one| one.unwrap_or(Self::Null));
                Self::Many(all.collect())
            }
            _ => return Err(format!("a column of the type {ty} is not read").into()),
        })
    }
    fn from_sql_null(_: &Type) -> Result<Self, SqlError> {
        Ok(Self::Null)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}
