use std::marker::PhantomData;

use serde::Serialize;

use crate::{InCell, Rowed};

pub trait Elsewhere: Rowed + Clone + Serialize + Sync {
    const NAME: &'static str;
    const TABLE: &'static str;
    const COLUMNS: &'static [(&'static str, &'static str)];
    const ID: &'static str;
    const VERSION: Option<&'static str>;
    type Id: InCell + Clone;
    fn id(&self) -> Self::Id;
}

pub struct Field<T, V> {
    pub name: &'static str,
    pub column: &'static str,
    of: PhantomData<fn() -> (T, V)>,
}

impl<T, V> Clone for Field<T, V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, V> Copy for Field<T, V> {}

impl<T, V> Field<T, V> {
    #[doc(hidden)]
    pub const fn new(name: &'static str, column: &'static str) -> Self {
        Self {
            name,
            column,
            of: PhantomData,
        }
    }
}
