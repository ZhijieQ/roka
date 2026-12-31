use std::{collections::BTreeSet, future::Future, sync::Arc};

use futures_util::future::BoxFuture;
use roka_core::{Once, Reader, Result, Said, Topic, Tx};

use crate::{Argument, Described, Incoming, Output, Reply, Visit};

/// An `async fn` that answers a route: it takes a [`Reader`], a [`Tx`] or a [`Visit`] first, then what it needs of the request, and
/// gives back a `Result`.
#[diagnostic::on_unimplemented(
    message = "this is no handler of a route",
    note = "a handler is an `async fn(Reader or Tx, …) -> Result<…>`, with at most four of Path, Query and Json behind the first",
    note = "what it waits for has to be Send"
)]
pub trait Handler<S, A>: Send + Sync + 'static {
    type Answer: Output;
    fn ready(self, described: &mut Described) -> Result<Ready<S>, String>;
}

/// A handler with its arguments read for it.
pub type Ready<S> =
    Arc<dyn Fn(S, &Incoming) -> Result<BoxFuture<'static, Result<Reply>>> + Send + Sync>;

macro_rules! handler {
    ($($arg:ident $plan:ident),*) => {
        #[allow(non_snake_case, unused_variables, reason = "written for every number of arguments")]
        impl<F, Fut, S, O, $($arg),*> Handler<S, ($($arg,)*)> for F
        where
            F: Fn(S, $($arg),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<O>> + Send + 'static,
            O: Output,
            S: 'static,
            $($arg: Argument,)*
        {
            type Answer = O;
            fn ready(self, described: &mut Described) -> Result<Ready<S>, String> {
                $(let $plan = $arg::plan(described)?;)*
                Ok(Arc::new(move |stage, incoming| {
                    $(let $arg = $arg::take(&$plan, incoming)?;)*
                    let (work, secret) = (self(stage, $($arg),*), incoming.shown_once);
                    Ok(Box::pin(async move {
                        let mut reply = work.await?.reply()?;
                        reply.secret = secret;
                        Ok(reply)
                    }))
                }))
            }
        }
    };
}
handler!();
handler!(A1 p1);
handler!(A1 p1, A2 p2);
handler!(A1 p1, A2 p2, A3 p3);
handler!(A1 p1, A2 p2, A3 p3, A4 p4);

/// How an answer came about.
pub struct Answered {
    pub reply: Reply,
    /// What it hangs on, for who wants it live; an error where that is not all said.
    pub watched: Result<BTreeSet<Topic>>,
}

/// What a route that changes nothing (GET) can be answered with.
#[diagnostic::on_unimplemented(
    message = "a GET changes nothing: its handler takes a `Reader` first, not `{Self}`"
)]
pub trait Look: Send + Sized + 'static {
    /// It is no one transaction: what it does outside of any is done before anybody looks whether it asked over what the
    /// permission is held.
    const BY_ITSELF: bool = false;
    fn look(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
    ) -> BoxFuture<'static, Result<Answered>>;
}

impl Look for Reader {
    fn look(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
    ) -> BoxFuture<'static, Result<Answered>> {
        Box::pin(async move {
            let reader = visit.reader().await?;
            let reply = ready(reader.clone(), &incoming)?.await?;
            reader.check_weighed()?;
            let reply = reply.labelled(&reader).await?;
            Ok(Answered {
                reply,
                watched: reader.hangs_on(),
            })
        })
    }
}
/// What a report or an export reads with, first in its handler instead of a [`Reader`]: the copy that follows the database where
/// there is one that soon has all that was committed by now, else the database itself ([`Reader::for_reports`]). Nothing that decides anything reads
/// with it: the copy may not have what was just done.
#[derive(Clone)]
pub struct Report(pub Reader);

impl std::ops::Deref for Report {
    type Target = Reader;
    fn deref(&self) -> &Reader {
        &self.0
    }
}
impl AsRef<Reader> for Report {
    fn as_ref(&self) -> &Reader {
        &self.0
    }
}

impl Look for Report {
    fn look(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
    ) -> BoxFuture<'static, Result<Answered>> {
        Box::pin(async move {
            let reader = visit.report().await?;
            let reply = ready(Self(reader.clone()), &incoming)?.await?;
            reader.check_weighed()?;
            let reply = reply.labelled(&reader).await?;
            Ok(Answered {
                reply,
                watched: reader.hangs_on(),
            })
        })
    }
}

async fn named(visit: &Visit, reply: Reply) -> Result<Reply> {
    if !reply.names_any() {
        return Ok(reply);
    }
    reply.labelled(&visit.reader().await?).await
}

/// A [`Visit`] whose answer is put together of parts that each say what they hang on ([`Visit::watch`]): it can be sent live.
#[doc(hidden)]
pub struct InParts(pub Visit);

impl InParts {
    /// The parts he was answered with the last time, but those that hang on something that has changed since. None where the answer is
    /// not sent live, and where any of it may be another.
    pub fn before<P: Send + 'static>(&self, hangs_on: impl Fn(&P) -> &BTreeSet<Topic>) -> Vec<P> {
        let between = self.0.0.between.as_ref();
        let before = between.and_then(|between| between.before::<Vec<P>>());
        let (mut parts, changed) = before.unwrap_or_default();
        parts.retain(|part| !changed.iter().any(|said| said.is_about(hangs_on(part))));
        parts
    }
    /// What was kept for him the last time ([`InParts::keeps`]), and what was said since: for parts that are not each done anew whole.
    pub fn kept<P: Send + 'static>(&self) -> Option<(Vec<P>, Vec<Said>)> {
        self.0.0.between.as_ref()?.before()
    }
    /// The answer is sent live.
    pub fn is_live(&self) -> bool {
        self.0.0.between.is_some()
    }
    /// Keeps the parts for the next time.
    pub fn keeps<P: Send + 'static>(&self, parts: Vec<P>) {
        if let Some(between) = &self.0.0.between {
            between.keeps(parts, None, None);
        }
    }
    /// The answer hangs on these.
    pub fn watch(&self, topics: impl IntoIterator<Item = Topic>) {
        self.0.watch(topics);
    }
}

impl Look for InParts {
    const BY_ITSELF: bool = false;
    fn look(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
    ) -> BoxFuture<'static, Result<Answered>> {
        Box::pin(async move {
            let reply = ready(Self(visit.clone()), &incoming)?.await?;
            Ok(Answered {
                reply,
                watched: Ok(visit.watched()),
            })
        })
    }
}

impl Look for Visit {
    const BY_ITSELF: bool = true;
    fn look(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
    ) -> BoxFuture<'static, Result<Answered>> {
        Box::pin(async move {
            let reply = ready(visit.clone(), &incoming)?.await?;
            visit.check_weighed()?;
            Ok(Answered {
                reply: named(&visit, reply).await?,
                watched: Ok(BTreeSet::new()),
            })
        })
    }
}

/// What a route that changes something can be answered with.
#[diagnostic::on_unimplemented(
    message = "the handler of a route that changes something takes a `Tx` first, not `{Self}`"
)]
pub trait Act: Send + Sized + 'static {
    /// It is one transaction: a request that comes twice is done once.
    const ONCE: bool;
    fn act(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
        once: Option<Once>,
    ) -> BoxFuture<'static, Result<Reply>>;
}

impl Act for Tx {
    const ONCE: bool = true;
    fn act(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
        once: Option<Once>,
    ) -> BoxFuture<'static, Result<Reply>> {
        Box::pin(async move {
            let work = |tx: Self| {
                let here = tx.clone();
                let work = ready(tx, &incoming);
                async move {
                    let mut reply = work?.await?.labelled(&here).await?;
                    let who = here.caller();
                    let himself = who.seat.is_some() && !who.is_seated();
                    reply.says_in_bin(&here.went_into_bin(), himself);
                    Ok(reply)
                }
            };
            let Some(once) = once else {
                return visit.transaction(work).await;
            };
            let crate::visit::Inner {
                cx, caller, action, ..
            } = &*visit.0;
            let done = cx.once(caller, action, &once, work).await?;
            Ok(if done.replayed {
                done.answer.again()
            } else {
                done.answer
            })
        })
    }
}
impl Act for Visit {
    const ONCE: bool = false;
    fn act(
        visit: Visit,
        ready: Ready<Self>,
        incoming: Arc<Incoming>,
        _: Option<Once>,
    ) -> BoxFuture<'static, Result<Reply>> {
        Box::pin(async move {
            let reply = ready(visit.clone(), &incoming)?.await?;
            visit.check_weighed()?;
            named(&visit, reply).await
        })
    }
}
