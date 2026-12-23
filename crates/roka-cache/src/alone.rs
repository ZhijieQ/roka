//! Without the feature `redis`: there is no service beside the instances, and each keeps its own.

use std::{convert::Infallible, marker::PhantomData, time::Duration};

#[derive(Clone, Default)]
pub struct Shared(());

pub(crate) struct Far<V>(Infallible, PhantomData<V>);

#[expect(dead_code, reason = "what is not there finds nothing")]
pub(crate) enum Found<V> {
    Kept(V),
    Not(String),
    Away,
}

impl<V> Far<V> {
    pub(crate) fn new(_: &Shared, _: &'static str, _: Duration) -> Option<Self> {
        None
    }
    pub(crate) async fn find(&self, _: &str) -> Found<V> {
        match self.0 {}
    }
    pub(crate) async fn keep(&self, _: &str, _: &str, _: &V) {
        match self.0 {}
    }
    pub(crate) async fn forget(&self, _: &str) {
        match self.0 {}
    }
}
