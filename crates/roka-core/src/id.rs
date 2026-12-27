use std::{
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    str::FromStr,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value as Json, json};
use tokio_postgres::types::{FromSql, ToSql};
use uuid::Uuid;

use crate::{
    Resource, Schema, Single,
    record::{BytesMut, IsNull, SqlError, Type},
};

/// The id of a `T`, which is not to be taken for that of anything else. Outside and in the database it is a UUID.
pub struct Id<T>(Uuid, PhantomData<fn() -> T>);

/// Somebody who can sign in, or a program that can. What it is called and all else there is to know of it is kept by whoever
/// uses this, in a table of its own with this id.
#[derive(Debug)]
pub enum Account {}

impl<T> Id<T> {
    pub const fn new(id: Uuid) -> Self {
        Self(id, PhantomData)
    }
    pub const fn uuid(self) -> Uuid {
        self.0
    }
}

/// A kind of which each is somebody's account, and has its id: a person who works here. An id of one is that of the account, so that a
/// field that names him says whose the record is ([`Resource::owner`](crate::Resource::owner)).
pub trait IsAccount: Resource {}

impl<O: IsAccount> Id<O> {
    /// The one whose account this is, if there is one.
    pub const fn of(account: Id<Account>) -> Self {
        Self::new(account.0)
    }
}
impl<O: IsAccount> From<Id<O>> for Id<Account> {
    fn from(one: Id<O>) -> Self {
        Self::new(one.0)
    }
}

impl<T> Clone for Id<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Id<T> {}
impl<T> PartialEq for Id<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T> Eq for Id<T> {}
impl<T> PartialOrd for Id<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Id<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}
impl<T> Hash for Id<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
impl<T> fmt::Debug for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> fmt::Display for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> FromStr for Id<T> {
    type Err = uuid::Error;
    fn from_str(id: &str) -> Result<Self, uuid::Error> {
        id.parse().map(Self::new)
    }
}
impl<T> From<Uuid> for Id<T> {
    fn from(id: Uuid) -> Self {
        Self::new(id)
    }
}
impl<T> From<Id<T>> for Uuid {
    fn from(id: Id<T>) -> Self {
        id.0
    }
}
impl<T> Serialize for Id<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}
impl<'de, T> Deserialize<'de> for Id<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Uuid::deserialize(d).map(Self::new)
    }
}
impl<T> Schema for Id<T> {
    fn schema() -> Json {
        // Of what, for whoever describes the interface: he says the kind of record by its name.
        json!({"type": "string", "format": "uuid", (roka_schema::OF): std::any::type_name::<T>()})
    }
}
impl<T> ToSql for Id<T> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.0.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <Uuid as ToSql>::accepts(ty)
    }
    fn to_sql_checked(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.0.to_sql_checked(ty, out)
    }
}
impl<'a, T> FromSql<'a> for Id<T> {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, SqlError> {
        Uuid::from_sql(ty, raw).map(Self::new)
    }
    fn accepts(ty: &Type) -> bool {
        <Uuid as FromSql>::accepts(ty)
    }
}
impl<T: 'static> Single for Id<T> {
    fn parse(raw: &str) -> Option<Self> {
        raw.parse().ok()
    }
    fn uuid(&self) -> Option<Uuid> {
        Some(self.0)
    }
    fn points_to() -> Option<&'static str> {
        Some(std::any::type_name::<T>())
    }
}
