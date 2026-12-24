//! The fields of what is sent, each by a name the code knows: what a form says of one is said of a field there is, and of a value it can
//! hold.

use std::marker::PhantomData;

use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::{Edit, Schema};

/// What is sent, with a [`Entry`] for each of its fields, such as `Refund::amount`: `#[derive(Fields)]` writes it, beside `Schema`.
pub trait Fields: Schema {
    /// What is in each of them, as it was sent; one that says nothing is not there.
    fn sent(&self) -> serde_json::Result<Map<String, Json>>;
}

/// A field of `T` that holds a `V`, as `#[derive(Fields)]` gives them. Its name is the one it is sent by.
pub struct Entry<T, V> {
    pub name: &'static str,
    of: PhantomData<fn() -> (T, V)>,
}

impl<T, V> Entry<T, V> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            of: PhantomData,
        }
    }
}
impl<T, V> Clone for Entry<T, V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, V> Copy for Entry<T, V> {}

/// What a field holds is an `I`, may be one, or is several of them.
#[diagnostic::on_unimplemented(
    message = "a field that holds a `{Self}` holds no `{I}`",
    note = "it is the value itself, or an `Option`, a `Vec` or an `Edit` of it"
)]
pub trait Holds<I> {}
impl<I> Holds<I> for I {}
impl<I> Holds<I> for Option<I> {}
impl<I> Holds<I> for Edit<I> {}
impl<I> Holds<I> for Vec<I> {}
impl<I> Holds<I> for Option<Vec<I>> {}
impl<I> Holds<I> for Edit<Vec<I>> {}

/// A field nothing need be said of.
#[diagnostic::on_unimplemented(
    message = "a field that holds a `{Self}` always says something",
    note = "only an `Option` or an `Edit` can be left out, or be needed this time"
)]
pub trait MayBeLeftOut {}
impl<I> MayBeLeftOut for Option<I> {}
impl<I> MayBeLeftOut for Edit<I> {}

/// What a field says as it was sent.
pub trait Sent {
    fn sent(&self) -> serde_json::Result<Option<Json>>;
}
impl<V: Serialize> Sent for V {
    fn sent(&self) -> serde_json::Result<Option<Json>> {
        serde_json::to_value(self).map(Some)
    }
}
impl<V: Serialize> Sent for Edit<V> {
    fn sent(&self) -> serde_json::Result<Option<Json>> {
        self.as_said().map(serde_json::to_value).transpose()
    }
}
