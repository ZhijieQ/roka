//! What many put into a transaction one by one, and what goes with its commit in one statement.

use std::any::Any;

use roka_database::Batch;

use crate::Tx;

/// Something of which all that a transaction gathered goes with the commit together ([`Tx::together`]): in one statement, and in an
/// order that is the same whoever sends it, so that two that send the same rows do not wait for each other.
pub trait Together: Send + Sized + 'static {
    /// By which the sorts are ordered among each other.
    const NAME: &'static str;
    /// All of them, in the order they were given.
    fn into_batch(all: Vec<Self>, last: &mut Batch);
}

/// All that was gathered of one sort.
pub(super) trait Gathered: Send {
    fn into_batch(self: Box<Self>, last: &mut Batch);
    fn all(&mut self) -> &mut dyn Any;
    fn len(&self) -> usize;
    /// Only the first so many stay.
    fn only(&mut self, first: usize);
}

impl<T: Together> Gathered for Vec<T> {
    fn into_batch(self: Box<Self>, last: &mut Batch) {
        T::into_batch(*self, last);
    }
    fn all(&mut self) -> &mut dyn Any {
        self
    }
    fn len(&self) -> usize {
        self.len()
    }
    fn only(&mut self, first: usize) {
        self.truncate(first);
    }
}

impl Tx {
    /// Goes with the commit, together with all others of its sort.
    pub fn together<T: Together>(&self, it: T) {
        let mut changes = self.changes();
        let all = changes
            .together
            .entry(T::NAME)
            .or_insert_with(|| Box::new(Vec::<T>::new()));
        if let Some(all) = all.all().downcast_mut::<Vec<T>>() {
            all.push(it);
        }
    }
}
