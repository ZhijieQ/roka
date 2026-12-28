use futures_util::future::BoxFuture;

use crate::{Context, Result};

pub trait ProofPlace: Send + Sync {
    fn is_set(&self, cx: &Context) -> bool;
    fn has_any<'a>(&'a self, cx: &'a Context) -> BoxFuture<'a, Result<bool>>;
    fn read<'a>(&'a self, cx: &'a Context, name: &'a str)
    -> BoxFuture<'a, Result<Option<Vec<u8>>>>;
    fn write<'a>(
        &'a self,
        cx: &'a Context,
        name: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<()>>;
}

pub struct ProofOutside(pub Box<dyn ProofPlace>);

pub fn has_outside(cx: &Context) -> bool {
    place(cx).is_some()
}

pub(super) fn place(cx: &Context) -> Option<std::sync::Arc<ProofOutside>> {
    let place = cx.shared::<ProofOutside>().ok()?;
    place.0.is_set(cx).then_some(place)
}
