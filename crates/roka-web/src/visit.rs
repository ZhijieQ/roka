use std::{
    borrow::Cow,
    collections::BTreeSet,
    future::Future,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use axum::{extract::FromRequestParts, http::request::Parts};
use roka_core::{Action, Caller, Context, Reader, Result, Topic, Tx, Weighed};

use crate::{coming::Coming, live::Between};

/// One request, with who is calling: for a handler that is no transaction, because it asks another system in between or sends what
/// is no JSON. It is also what a plain axum handler takes to know who is there. A request that comes twice is done twice.
#[derive(Clone)]
pub struct Visit(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub cx: Context,
    pub caller: Caller,
    pub action: Action,
    /// The request it is of, as long as that is worked on.
    pub coming: Weak<Coming>,
    /// What the answer hangs on, for who wants it live.
    watched: Mutex<BTreeSet<Topic>>,
    /// Where it is sent live: what is known from the time before.
    pub between: Option<Arc<Between>>,
}

impl Visit {
    /// `coming`: the request it is of, which takes only so long; none where it is asked from within.
    pub(crate) fn new(
        coming: Option<&Arc<Coming>>,
        cx: Context,
        caller: Caller,
        action: Action,
    ) -> Self {
        Self::made(coming, None, cx, caller, action)
    }
    /// The same for an answer that is sent live.
    pub(crate) fn live(
        (coming, between): (&Arc<Coming>, &Arc<Between>),
        cx: Context,
        caller: Caller,
        action: Action,
    ) -> Self {
        Self::made(Some(coming), Some(between.clone()), cx, caller, action)
    }
    fn made(
        coming: Option<&Arc<Coming>>,
        between: Option<Arc<Between>>,
        cx: Context,
        caller: Caller,
        mut action: Action,
    ) -> Self {
        action.weighed = Some(Weighed::default());
        Self(Arc::new(Inner {
            cx,
            caller,
            action,
            coming: coming.map(Arc::downgrade).unwrap_or_default(),
            watched: Mutex::default(),
            between,
        }))
    }
    /// The answer hangs on these too.
    pub(crate) fn watch(&self, topics: impl IntoIterator<Item = Topic>) {
        let watched = self.0.watched.lock();
        let mut watched = watched.unwrap_or_else(PoisonError::into_inner);
        watched.extend(topics);
    }
    pub(crate) fn watched(&self) -> BTreeSet<Topic> {
        let watched = self.0.watched.lock();
        watched.unwrap_or_else(PoisonError::into_inner).clone()
    }
    pub fn context(&self) -> &Context {
        &self.0.cx
    }
    pub fn caller(&self) -> &Caller {
        &self.0.caller
    }
    /// What it is called in the audit.
    pub fn action(&self) -> &str {
        &self.0.action.name
    }
    pub fn if_match(&self) -> Option<i64> {
        self.0.action.if_match.as_ref().map(|said| said.version)
    }
    /// Another route of the system, asked for him from here with all its checks: `visit.route("POST /api/orders")`. None where there
    /// is no such.
    pub fn route(&self, at: &str) -> Option<crate::Another> {
        let (method, path) = at.split_once(' ')?;
        let server = self.server()?;
        let endpoint = server
            .endpoints()
            .iter()
            .find(|e| e.path == path && e.method.as_str() == method)?
            .clone();
        Some(crate::Another {
            server,
            endpoint,
            caller: self.caller().clone(),
        })
    }
    pub(crate) fn server(&self) -> Option<Arc<crate::Server>> {
        self.0.cx.shared::<crate::Served>().ok()?.server()
    }
    /// Outside of production: a mistake of the program is not passed over.
    pub(crate) fn is_strict(&self) -> bool {
        self.server().is_none_or(|server| server.strict)
    }
    /// How long this request may still take: after that it is answered that it took too long. Once it is answered, or where it is
    /// none (a WebSocket, one asked from within), as long as any may.
    pub fn left(&self) -> Duration {
        let coming = self.0.coming.upgrade();
        coming.map_or(crate::coming::LONGEST, |coming| coming.left())
    }
    /// Waits for something elsewhere (another system) without the place among the requests that are worked on: `visit.aside(ask).await`.
    /// So many that wait for one that is slow do not keep all others out. Nothing of the database is held meanwhile.
    pub async fn aside<O>(&self, other: impl Future<Output = O>) -> O {
        match self.0.coming.upgrade() {
            Some(coming) => coming.aside(other).await,
            None => other.await,
        }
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
        let Inner {
            cx, caller, action, ..
        } = &*self.0;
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
        let Inner {
            cx, caller, action, ..
        } = &*self.0;
        let action = Action {
            access: action.access,
            weighed: action.weighed.clone(),
            until: action.until,
            ..Action::new(name)
        };
        cx.transaction(caller, &action, work).await
    }

    /// Waits until the program is to stop, or to take no more requests: what goes on by itself (a WebSocket) says goodbye then, for nobody waits for it.
    pub async fn stopping(&self) {
        let Some(server) = self.server() else {
            return std::future::pending().await;
        };
        let mut ends = server.ends();
        drop(server);
        ends.come().await;
    }

    /// Refuses where none of its readers and transactions was asked over what the route's permission is held.
    pub(crate) fn check_weighed(&self) -> Result<()> {
        let Inner { caller, action, .. } = &*self.0;
        action
            .weighed
            .as_ref()
            .map_or(Ok(()), |weighed| weighed.check(caller, action))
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
