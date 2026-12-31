use std::{ops::Deref, sync::Arc};

pub(crate) struct Closed<T>(Arc<dyn Holds<T> + Send + Sync>);

trait Holds<T> {
    fn it(&self) -> &T;
}
impl<T> Holds<T> for T {
    fn it(&self) -> &T {
        self
    }
}

impl<T: Send + Sync + 'static> Closed<T> {
    pub fn new(it: T) -> Self {
        Self(Arc::new(it))
    }
}
impl<T> Clone for Closed<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Deref for Closed<T> {
    type Target = T;
    fn deref(&self) -> &T {
        (*self.0).it()
    }
}
