//! An answer sent again whenever it has become another. What it hangs on is what it opened, listed or said with `watch`; when that
//! changes, the handler is asked again as if somebody had asked it, with who he is and what he may see as it is then. So nothing
//! is ever sent that a new request would not get.

use std::{collections::BTreeSet, convert::Infallible, sync::Arc, time::Duration};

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
    Caller, CallersOf, Error, Origin, RIGHTS_CHANGED, Refusal, Result, Said, Topic, rights_of,
};
use roka_guard::What;
use tokio::sync::{broadcast, mpsc};

use crate::{Incoming, Problem, Server, Visit, endpoint::Endpoint};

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

/// What asks, again and again.
struct Asks {
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
}

impl Asks {
    /// The answer, what it hangs on, and when next what he may do becomes another by the clock.
    async fn ask(&self) -> Result<(Bytes, BTreeSet<Topic>, Option<Timestamp>)> {
        let Self {
            endpoint,
            server,
            incoming,
            origin,
        } = self;
        let caller = endpoint
            .let_in(server, &incoming.headers, origin.clone(), false)
            .await?;
        // Looked up before the answer: what begins or ends meanwhile is not missed.
        let account = caller.account;
        let until = match (account, server.cx.shared::<CallersOf>()) {
            (Some(account), Ok(callers)) => callers.0.changes_at(&server.cx, account).await?,
            _ => None,
        };
        let visit = Visit::new(None, server.cx.clone(), caller, endpoint.action.clone());
        let mut answered = endpoint.look(visit, incoming.clone()).await?;
        if let Some(account) = account {
            let watched = &mut answered.watched;
            watched.extend([rights_of(account), Topic::new(RIGHTS_CHANGED)]);
        }
        Ok((answered.reply.body, answered.watched, until))
    }

    async fn again(&self) -> Result<(Bytes, BTreeSet<Topic>, Option<Timestamp>)> {
        // As any other who looks: where too much is asked of the program it waits.
        let place = self.server.gate.enter(What::Look).await;
        let _place = place.map_err(|_| Refusal::new(503, "busy"))?;
        self.ask().await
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
    };
    let (out, sent) = mpsc::channel(1);
    // Heard from before the first answer on: what changes meanwhile is not missed.
    let heard = asks.server.cx.events.listen();
    tokio::spawn(async move {
        tokio::select! {
            () = pass_on(&asks, heard, &out) => {}
            Ok(()) = ended => {
                let no = Refusal::new(429, "too_many_live");
                let _ = tokio::time::timeout(TAKES, out.send(end(no.into()))).await;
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
fn end(error: Error) -> Event {
    let problem = Problem(error).json();
    let said = String::from_utf8_lossy(&problem);
    Event::default().event("end").data(said)
}

/// Until he goes, the program stops, or he may not see it any more: that he is told.
async fn pass_on(asks: &Asks, mut heard: broadcast::Receiver<Said>, out: &mpsc::Sender<Event>) {
    let mut stops = asks.server.draining.subscribe();
    // Of what was sent only the print is kept: there may be thousands of these.
    let (mut last, mut watched) = (None, BTreeSet::new());
    loop {
        let mut anyway = ANYWAY;
        match asks.again().await {
            Ok((answer, hangs_on, until)) => {
                watched = hangs_on;
                if let Some(until) = until {
                    // At the moment itself, not a hair before it.
                    let left = until.duration_since(asks.server.cx.now());
                    let left = Duration::try_from(left).unwrap_or_default();
                    anyway = anyway.min(left + Duration::from_millis(5));
                }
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
                anyway = APART * 5;
            }
            Err(error) => {
                let _ = tokio::time::timeout(TAKES, out.send(end(error))).await;
                return;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(APART) => {}
            () = out.closed() => return,
            _ = stops.wait_for(|stops| *stops) => return,
        }
        let changed = async {
            loop {
                match heard.recv().await {
                    Ok(said) if said.is_about(&watched) => return,
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => return,
                    Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
                }
            }
        };
        tokio::select! {
            () = changed => {}
            () = tokio::time::sleep(anyway) => {}
            () = out.closed() => return,
            _ = stops.wait_for(|stops| *stops) => return,
        }
    }
}
