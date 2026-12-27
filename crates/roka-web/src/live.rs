//! An answer sent again whenever it has become another. What it hangs on is what it opened, listed or said with `watch`; when that
//! changes, the handler is asked again as if somebody had asked it, with who he is and what he may see as it is then. So nothing
//! is ever sent that a new request would not get.

use std::{
    any::Any,
    collections::BTreeSet,
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::Ordering},
    time::Duration,
};

use axum::{
    http::{HeaderMap, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
};
use bytes::Bytes;
use jiff::Timestamp;
use roka_core::{
    Account, Caller, CallersOf, Error, Id, Origin, PLACES_CHANGED, RIGHTS_CHANGED, Refusal, Result,
    Said, SentLive, Topic, rights_of,
};
use tokio::{
    sync::{broadcast, mpsc},
    time::Instant,
};

use crate::{Incoming, Problem, Server, Visit, coming::Coming, endpoint::Endpoint};

/// Not sent again sooner than this: each time is a question to the database.
const APART: Duration = Duration::from_secs(1);
/// Something is sent at least so often, for no proxy to take the connection for dead.
const BEATS: Duration = Duration::from_secs(15);
/// Who takes nothing of what is sent for so long is gone, or as good as.
const TAKES: Duration = Duration::from_secs(30);
/// Asked again after so long though nothing was said, for what is told can be lost.
const ANYWAY: Duration = Duration::from_mins(5);

pub(crate) fn wants(headers: &HeaderMap) -> bool {
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    accept.is_some_and(|accept| accept.contains("text/event-stream"))
}

/// What a handler is told that answers live, and keeps from one time to the next: one whose answer is put together of several does
/// again only those that have changed ([`crate::Glance`]). Most do not ask, and answer anew.
#[derive(Default)]
pub(crate) struct Between(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// What was said since of all the answer hangs on; none where anything may be another.
    changed: Option<Vec<Said>>,
    kept: Option<Box<dyn Any + Send>>,
    /// Whose that is: the account, and who looks as it. One session may look as another from one moment to the next.
    whose: (Option<Id<Account>>, Option<Id<Account>>),
    again: Option<Duration>,
}

impl Between {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn begins(&self, changed: Option<Vec<Said>>) {
        let mut known = self.known();
        (known.changed, known.again) = (changed, None);
    }
    /// It is this one who asks now: nothing is kept for him of what another was answered.
    fn asked_by(&self, caller: &Caller) {
        let mut known = self.known();
        let whose = (caller.account, caller.acting);
        if known.whose != whose {
            (known.whose, known.kept) = (whose, None);
        }
    }
    /// What it kept the last time, with what was said since; none where all is to be done anew. What he may do is the same as then.
    pub(crate) fn before<K: Any>(&self) -> Option<(K, Vec<Said>)> {
        let mut known = self.known();
        let (kept, changed) = (known.kept.take()?, known.changed.take()?);
        Some((*kept.downcast().ok()?, changed))
    }
    /// Keeps this for the next time, which comes after so long at the latest where that is said.
    pub(crate) fn keeps(&self, kept: impl Any + Send, again: Option<Duration>) {
        let mut known = self.known();
        known.kept = Some(Box::new(kept));
        known.again = again;
    }
}

/// An answer, and what is to be known for the next.
struct Asked {
    answer: Bytes,
    /// What it hangs on; an error where the code does not say all of it, which asking again makes no better.
    watched: Result<BTreeSet<Topic>>,
    /// Those of them that say that what he may do is another.
    rights: BTreeSet<Topic>,
    /// When next that becomes another by the clock; only of one asked whole, and it holds for those after it.
    until: Option<Timestamp>,
    /// It is to be asked again after so long, though nothing is said.
    again: Option<Duration>,
}

/// What asks, again and again.
struct Asks {
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
    between: Arc<Between>,
    live: Arc<SentLive>,
}

impl Asks {
    /// `whole`: he may be let do other things than the last time, and until when that is so is asked too.
    async fn ask(&self, coming: &Arc<Coming>, whole: bool) -> Result<Asked> {
        let Self {
            endpoint,
            server,
            incoming,
            origin,
            between,
            ..
        } = self;
        // From before he is judged on: what begins or ends while he is, is not missed.
        let since = server.cx.now();
        let caller = endpoint
            .let_in(server, &incoming.headers, origin.clone(), false)
            .await?;
        let (account, himself) = (caller.account, caller.acting);
        let mut until = None;
        if whole && let Ok(callers) = server.cx.shared::<CallersOf>() {
            for one in account.into_iter().chain(himself) {
                let next = callers.0.changes_at(&server.cx, one, since).await?;
                until = until.into_iter().chain(next).min();
            }
        }
        between.asked_by(&caller);
        let by_places = caller.held.hangs_on_places();
        let (cx, mut action) = (server.cx.clone(), endpoint.action.clone());
        action.live = Some(self.live.clone());
        let visit = Visit::live((coming, between), cx, caller, action);
        let answered = endpoint.look(visit, incoming.clone()).await?;
        let rights = account.map(|his| [rights_of(his), Topic::new(RIGHTS_CHANGED)]);
        let mut rights: BTreeSet<_> = rights.into_iter().flatten().collect();
        // He is himself again as soon as he may not sit there any more.
        rights.extend(himself.map(rights_of));
        if account.is_some() && by_places {
            rights.insert(Topic::new(PLACES_CHANGED));
        }
        let mut watched = answered.watched;
        let not_all = self.live.not_all.load(Ordering::Relaxed);
        if let Ok(watched) = &mut watched {
            watched.extend(rights.iter().cloned());
        }
        Ok(Asked {
            answer: answered.reply.body,
            watched,
            rights,
            until,
            again: between.known().again.or(not_all.then_some(APART)),
        })
    }

    /// `changed`: what was said since the last answer, of what that hangs on; none where anything may be another.
    async fn again(&self, changed: Option<Vec<Said>>) -> Result<Asked> {
        let whole = changed.is_none();
        self.between.begins(changed);
        self.live.not_all.store(false, Ordering::Relaxed);
        // As any other who looks: where too much is asked of the program it waits.
        let coming = Coming::within(&self.server.gate, &self.server.kept).await;
        let coming = coming.ok_or_else(|| Refusal::new(503, "busy"))?;
        self.ask(&coming, whole).await
    }
}

/// The first answer, and what is sent after it. A no, also at first, is the last that is sent (`end`): the head of the answer has
/// gone by then.
pub(crate) fn stream(
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
    caller: &Caller,
) -> Result<Response> {
    let place = server.live.clone().try_acquire_owned();
    let place = place.map_err(|_| Refusal::new(503, "busy").again_in(Duration::from_secs(10)))?;
    let (his, ended) = server.lives.one_more(caller);
    let asks = Asks {
        endpoint,
        server,
        incoming,
        origin,
        between: Arc::default(),
        live: Arc::default(),
    };
    let (out, sent) = mpsc::channel(1);
    // Heard from before the first answer on: what changes meanwhile is not missed.
    let heard = asks.server.cx.events.listen();
    tokio::spawn(async move {
        tokio::select! {
            () = pass_on(&asks, heard, &out) => {}
            Ok(()) = ended => {
                let no = Refusal::new(429, "too_many_live");
                let _ = tokio::time::timeout(TAKES, out.send(end(no.into(), asks.server.cx.strict))).await;
            }
        }
        drop((place, his));
    });
    let sent = futures_util::stream::unfold(sent, |mut sent| async {
        let event: Event = sent.recv().await?;
        Some((Ok::<_, Infallible>(event), sent))
    });
    Ok(Sse::new(sent)
        .keep_alive(KeepAlive::new().interval(BEATS))
        .into_response())
}

/// The last that is sent: why nothing more is.
fn end(error: Error, strict: bool) -> Event {
    let problem = Problem(error).said(strict);
    let said = String::from_utf8_lossy(&problem);
    Event::default().event("end").data(said)
}

/// Until he goes, the program stops, or he may not see it any more: that he is told.
async fn pass_on(asks: &Asks, mut heard: broadcast::Receiver<Said>, out: &mpsc::Sender<Event>) {
    let mut stops = asks.server.draining.subscribe();
    let strict = asks.server.cx.strict;
    // Of what was sent only the print is kept: there may be thousands of these.
    let (mut last, mut watched, mut rights) = (None, BTreeSet::new(), BTreeSet::new());
    // What was said since the last answer, and when all of it is asked anew whatever was said.
    let (mut changed, mut anyway) = (None, Instant::now());
    loop {
        let whole = changed.is_none();
        let (mut next, mut came) = (None, true);
        match asks.again(changed.take()).await {
            Ok(asked) => {
                let Asked { answer, until, .. } = asked;
                (watched, rights) = match asked.watched {
                    Ok(watched) => (watched, asked.rights),
                    Err(error) => {
                        tracing::error!(%error, action = %asks.endpoint.action.name, "sent live no more");
                        let _ = tokio::time::timeout(TAKES, out.send(end(error, strict))).await;
                        return;
                    }
                };
                if whole {
                    anyway = Instant::now() + ANYWAY;
                }
                if let Some(until) = until {
                    // At the moment itself, not a hair before it.
                    let left = until.duration_since(asks.server.cx.now());
                    let left = Duration::try_from(left).unwrap_or_default();
                    anyway = anyway.min(Instant::now() + left + Duration::from_millis(5));
                }
                next = asked.again.map(|after| Instant::now() + after);
                let print = <sha2::Sha256 as sha2::Digest>::digest(&answer);
                if last.as_ref() != Some(&print) {
                    last = Some(print);
                    let event = Event::default().data(String::from_utf8_lossy(&answer));
                    drop(answer);
                    tokio::select! {
                        sent = tokio::time::timeout(TAKES, out.send(event)) => {
                            if !matches!(sent, Ok(Ok(()))) {
                                return;
                            }
                        }
                        _ = stops.wait_for(|stops| *stops) => return,
                    }
                }
            }
            // It passes: he keeps what he has, and it is asked again soon.
            Err(error) if error.refusal().is_none_or(|no| no.status == 503) => {
                (anyway, came) = (Instant::now() + APART * 5, false);
            }
            Err(error) => {
                let _ = tokio::time::timeout(TAKES, out.send(end(error, strict))).await;
                return;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(APART) => {}
            () = out.closed() => return,
            _ = stops.wait_for(|stops| *stops) => return,
        }
        let wakes = next.map_or(anyway, |next| next.min(anyway));
        tokio::select! {
            said = said_of(&mut heard, &watched) => changed = said,
            () = tokio::time::sleep_until(wakes) => changed = Some(Vec::new()),
            () = out.closed() => return,
            _ = stops.wait_for(|stops| *stops) => return,
        }
        // What was answered before is no more to go by where he may do another thing, it has stood for long, or the last came to nothing.
        let holds = |said: &Vec<Said>| !said.iter().any(|one| one.is_about(&rights));
        changed = changed.filter(|said| came && holds(said) && Instant::now() < anyway);
    }
}

/// Waits until something is said of these, and gives all that was; none where anything may be another.
async fn said_of(
    heard: &mut broadcast::Receiver<Said>,
    watched: &BTreeSet<Topic>,
) -> Option<Vec<Said>> {
    use broadcast::error::{RecvError, TryRecvError};
    let mut all = Vec::new();
    while all.is_empty() {
        match heard.recv().await {
            Ok(said) => all.extend(Some(said).filter(|said| said.is_about(watched))),
            Err(RecvError::Lagged(_)) => return None,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
    loop {
        match heard.try_recv() {
            Ok(said) => all.extend(Some(said).filter(|said| said.is_about(watched))),
            Err(TryRecvError::Lagged(_)) => return None,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    (!all.contains(&Said::Anything)).then_some(all)
}
