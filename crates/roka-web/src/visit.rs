use std::{borrow::Cow, future::Future, sync::Arc};

use axum::{extract::FromRequestParts, http::request::Parts};
use roka_core::{Action, Caller, Context, Reader, Result, Tx};

/// One request, with who is calling: for a handler that is no transaction, because it asks another system in between or sends what
/// is no JSON. It is also what a plain axum handler takes to know who is there. A request that comes twice is done twice.
#[derive(Clone)]
pub struct Visit(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub cx: Context,
    pub caller: Caller,
    pub action: Action,
}

impl Visit {
    pub(crate) fn new(cx: Context, caller: Caller, action: Action) -> Self {
        Self(Arc::new(Inner { cx, caller, action }))
    }
    pub fn context(&self) -> &Context {
        &self.0.cx
    }
    pub fn caller(&self) -> &Caller {
        &self.0.caller
    }
    pub async fn reader(&self) -> Result<Reader> {
        Reader::begin(&self.0.cx, self.0.caller.clone(), self.0.action.clone()).await
    }
    /// The same for a report or an export ([`Reader::for_reports`]).
    pub async fn report(&self) -> Result<Reader> {
        Reader::for_reports(&self.0.cx, self.0.caller.clone(), self.0.action.clone()).await
    }
    /// Changes something in one transaction; it may be done more than once, and only the last counts.
    pub async fn transaction<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let Inner { cx, caller, action } = &*self.0;
        cx.transaction(caller, action, work).await
    }
    /// The same under a name of its own in the audit.
    pub async fn transaction_as<O, F, Fut>(
        &self,
        name: impl Into<Cow<'static, str>>,
        work: F,
    ) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let Inner { cx, caller, .. } = &*self.0;
        cx.transaction(caller, &Action::new(name), work).await
    }
}

/// Only behind [`crate::Module::axum`], which puts it there.
impl<S: Send + Sync> FromRequestParts<S> for Visit {
    type Rejection = crate::Problem;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let there = parts.extensions.get::<Self>().cloned();
        there.ok_or_else(|| anyhow::anyhow!("a Visit is only there behind Module::axum").into())
    }
}
