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
    Account, BOUNDS_CHANGED, BoundedBy, Caller, CallersOf, Clock, Error, Id, Origin,
    PLACES_CHANGED, RIGHTS_CHANGED, Refusal, Result, Said, SentLive, Topic, rights_of,
};
use tokio::{
    sync::{broadcast, mpsc},
    time::Instant,
};

use crate::{Incoming, Problem, Server, Visit, around::print, coming::Coming, endpoint::Endpoint};

/// Not sent again sooner than this ([`crate::Settings::live_apart`]): each time is a question to the database.
pub const APART: Duration = Duration::from_secs(1);
const BEATS: Duration = Duration::from_secs(15);
const ANYWAY: Duration = Duration::from_mins(5);

pub(crate) fn wants(headers: &HeaderMap) -> bool {
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    accept.is_some_and(|accept| accept.contains("text/event-stream"))
}

#[derive(Default)]
pub(crate) struct Between(Mutex<Known>);

#[derive(Default)]
struct Known {
    changed: Option<Vec<Said>>,
    kept: Option<Box<dyn Any + Send>>,
    whose: (Option<Id<Account>>, Option<Id<Account>>),
    again: Option<Duration>,
    until: Option<Timestamp>,
}

impl Between {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn begins(&self, changed: Option<Vec<Said>>) {
        let mut known = self.known();
        (known.changed, known.again, known.until) = (changed, None, None);
    }
    fn asked_by(&self, caller: &Caller) {
        let mut known = self.known();
        let whose = (caller.account, caller.acting);
        if known.whose != whose {
            (known.whose, known.kept) = (whose, None);
        }
    }
    pub(crate) fn before<K: Any>(&self) -> Option<(K, Vec<Said>)> {
        let mut known = self.known();
        let (kept, changed) = (known.kept.take()?, known.changed.take()?);
        Some((*kept.downcast().ok()?, changed))
    }
    pub(crate) fn keeps(
        &self,
        kept: impl Any + Send,
        again: Option<Duration>,
        until: Option<Timestamp>,
    ) {
        let mut known = self.known();
        known.kept = Some(Box::new(kept));
        (known.again, known.until) = (again, until);
    }
}

struct Asked {
    answer: Bytes,
    watched: Result<BTreeSet<Topic>>,
    rights: BTreeSet<Topic>,
    until: Option<Timestamp>,
    holds: Option<Timestamp>,
    again: Option<Duration>,
}

struct Asks {
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
    between: Arc<Between>,
    live: Arc<SentLive>,
}

impl Asks {
    async fn ask(&self, coming: &Arc<Coming>, whole: bool, first: bool) -> Result<Asked> {
        let Self {
            endpoint,
            server,
            incoming,
            origin,
            between,
            ..
        } = self;
        let since = server.cx.now();
        let caller = endpoint
            .let_in(server, &incoming.headers, origin.clone(), false)
            .await?;
        let (account, himself) = (caller.account, caller.acting);
        let mut until = caller.until;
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
        let visit = Visit::live((coming, between), cx, caller.clone(), action);
        let answered = endpoint.look(visit, incoming.clone()).await;
        if let (Err(error), true) = (&answered, first) {
            let cx = &server.cx;
            cx.record_error(&caller, &endpoint.action.name, false, error)
                .await;
        }
        let answered = answered?;
        let rights = account.map(|his| [rights_of(his), Topic::new(RIGHTS_CHANGED)]);
        let mut rights: BTreeSet<_> = rights.into_iter().flatten().collect();
        if server.cx.shared::<BoundedBy>().is_ok() {
            rights.insert(Topic::new(BOUNDS_CHANGED));
        }
        rights.extend(himself.map(rights_of));
        if account.is_some() && by_places {
            rights.insert(Topic::new(PLACES_CHANGED));
        }
        let mut watched = answered.watched;
        let not_all = self.live.not_all.load(Ordering::Relaxed);
        let holds = *self
            .live
            .until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Ok(watched) = &mut watched {
            watched.extend(rights.iter().cloned());
        }
        let known = between.known();
        Ok(Asked {
            answer: answered.reply.body,
            watched,
            rights,
            until,
            holds: holds.into_iter().chain(known.until).min(),
            again: known
                .again
                .into_iter()
                .chain(not_all.then_some(server.live_apart))
                .min(),
        })
    }

    async fn again(&self, changed: Option<Vec<Said>>, first: bool) -> Result<Asked> {
        let whole = changed.is_none();
        self.between.begins(changed);
        self.live.not_all.store(false, Ordering::Relaxed);
        *self
            .live
            .until
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let coming = Coming::within(&self.server.anew, &self.server.kept).await;
        let coming = coming.ok_or_else(|| Refusal::new(503, "busy"))?;
        self.ask(&coming, whole, first).await
    }
}

pub(crate) enum Given {
    Now(Bytes, String),
    End(Vec<u8>),
}

/// The answers of an address that is sent live, for what passes them on in a way of its own: asked for beside the request
/// ([`LiveAnswers::wanted`]), and taken from beside what that is answered with.
pub struct LiveAnswers(mpsc::Receiver<Given>);

impl LiveAnswers {
    pub fn wanted(asked: &mut axum::http::Extensions) {
        asked.insert(OnLine(None));
    }
    /// None where it was refused before the first: the answer says why.
    pub fn of(answered: &Response) -> Option<Self> {
        let given: &ForLine = answered.extensions().get()?;
        given.taken().map(Self)
    }
    /// The next, each a JSON; or why there are no more, as a problem is told. None: the program stops.
    pub async fn next(&mut self) -> Option<Result<Bytes, Vec<u8>>> {
        Some(match self.0.recv().await? {
            Given::Now(answer, _) => Ok(answer),
            Given::End(why) => Err(why),
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct OnLine(pub Option<String>);

#[derive(Clone)]
pub(crate) struct ForLine(Arc<Mutex<Option<mpsc::Receiver<Given>>>>);

impl ForLine {
    pub(crate) fn taken(&self) -> Option<mpsc::Receiver<Given>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

pub(crate) fn stream(
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
    caller: &Caller,
    line: Option<OnLine>,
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
    let (out, given) = mpsc::channel(1);
    let heard = asks.server.cx.events.listen();
    let (on_line, has) = (line.is_some(), line.and_then(|line| line.0));
    tokio::spawn(async move {
        tokio::select! {
            () = pass_on(&asks, heard, &out, has) => {}
            Ok(()) = ended => {
                let no = Refusal::new(429, "too_many_live");
                let _ = out.send(end(no.into(), asks.server.cx.strict)).await;
            }
        }
        drop((place, his));
    });
    if on_line {
        let mut response = Response::default();
        let for_line = ForLine(Arc::new(Mutex::new(Some(given))));
        response.extensions_mut().insert(for_line);
        return Ok(response);
    }
    let events = futures_util::stream::unfold(given, |mut given| async {
        let event = match given.recv().await? {
            Given::Now(answer, _) => Event::default().data(String::from_utf8_lossy(&answer)),
            Given::End(why) => Event::default()
                .event("end")
                .data(String::from_utf8_lossy(&why)),
        };
        Some((Ok::<_, Infallible>(event), given))
    });
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(BEATS))
        .into_response())
}

async fn comes(clock: &Clock, at: Option<Timestamp>) {
    match at {
        Some(at) => clock.comes(at).await,
        None => std::future::pending().await,
    }
}

fn end(error: Error, strict: bool) -> Given {
    Given::End(Problem(error).said(strict))
}

async fn pass_on(
    asks: &Asks,
    mut heard: broadcast::Receiver<Said>,
    out: &mpsc::Sender<Given>,
    mut last: Option<String>,
) {
    let mut stops = asks.server.ends();
    let (strict, clock) = (asks.server.cx.strict, &asks.server.cx.clock);
    let apart = asks.server.live_apart;
    let (mut first, mut watched, mut rights) = (true, BTreeSet::new(), BTreeSet::new());
    let (mut changed, mut anyway, mut over) = (None, Instant::now(), None);
    loop {
        let whole = changed.is_none();
        let (mut next, mut holds, mut came) = (None, None, true);
        let asked = tokio::select! {
            biased;
            () = stops.come() => return,
            () = out.closed() => return,
            asked = asks.again(changed.take(), first) => asked,
        };
        match asked {
            Ok(asked) => {
                let Asked { answer, until, .. } = asked;
                holds = asked.holds;
                (watched, rights) = match asked.watched {
                    Ok(watched) => (watched, asked.rights),
                    Err(error) => {
                        tracing::error!(%error, action = %asks.endpoint.action.name, "sent live no more");
                        let _ = out.send(end(error, strict)).await;
                        return;
                    }
                };
                if whole {
                    (anyway, over) = (Instant::now() + ANYWAY, None);
                }
                over = over.into_iter().chain(until).min();
                next = asked.again.map(|after| Instant::now() + after);
                let print = print(&answer);
                first = false;
                if last.as_ref() != Some(&print) {
                    last = Some(print.clone());
                    tokio::select! {
                        sent = out.send(Given::Now(answer, print)) => {
                            if sent.is_err() {
                                return;
                            }
                        }
                        () = stops.come() => return,
                    }
                }
            }
            Err(error) if error.refusal().map_or(!first, |no| no.status == 503) => {
                (anyway, came) = (Instant::now() + apart * 5, false);
            }
            Err(error) => {
                let _ = out.send(end(error, strict)).await;
                return;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(apart) => {}
            () = out.closed() => return,
            () = stops.come() => return,
        }
        let wakes = next.map_or(anyway, |next| next.min(anyway));
        tokio::select! {
            said = said_of(&mut heard, &watched) => changed = said,
            () = tokio::time::sleep_until(wakes) => changed = Some(Vec::new()),
            () = comes(clock, holds) => changed = Some(Vec::new()),
            () = comes(clock, over) => changed = None,
            () = out.closed() => return,
            () = stops.come() => return,
        }
        let stands = |said: &Vec<Said>| !said.iter().any(|one| one.is_about(&rights));
        let is_over = over.is_some_and(|over| over <= clock.now());
        changed =
            changed.filter(|said| came && stands(said) && !is_over && Instant::now() < anyway);
    }
}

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
