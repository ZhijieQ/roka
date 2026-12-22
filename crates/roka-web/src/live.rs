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
use roka_core::{Origin, Refusal, Result, Said, Topic};
use roka_guard::What;
use tokio::sync::{broadcast, mpsc};

use crate::{Incoming, Problem, Server, Visit, endpoint::Endpoint};

/// Not sent again sooner than this: each time is a question to the database.
const APART: Duration = Duration::from_secs(1);
/// Something is sent at least so often, for no proxy to take the connection for dead.
const BEATS: Duration = Duration::from_secs(15);
/// Asked again after so long though nothing was said, for what is told can be lost and a right can run out.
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
    async fn ask(&self) -> Result<(Bytes, BTreeSet<Topic>)> {
        let Self {
            endpoint,
            server,
            incoming,
            origin,
        } = self;
        let caller = endpoint
            .let_in(server, &incoming.headers, origin.clone(), false)
            .await?;
        let visit = Visit::new(server.cx.clone(), caller, endpoint.action.clone());
        let answered = endpoint.look(visit, incoming.clone()).await?;
        Ok((answered.reply.body, answered.watched))
    }

    async fn again(&self) -> Result<(Bytes, BTreeSet<Topic>)> {
        // As any other who looks: where too much is asked of the program it waits.
        let place = self.server.gate.enter(What::Look).await;
        let _place = place.map_err(|_| Refusal::new(503, "busy"))?;
        self.ask().await
    }
}

/// The first answer, and what is sent after it. Where the first is a no, that is the answer.
pub(crate) fn stream(
    endpoint: Arc<Endpoint>,
    server: Arc<Server>,
    incoming: Arc<Incoming>,
    origin: Origin,
) -> Result<Response> {
    let place = server.live.clone().try_acquire_owned();
    let place = place.map_err(|_| Refusal::new(503, "busy").again_in(Duration::from_secs(10)))?;
    let asks = Asks {
        endpoint,
        server,
        incoming,
        origin,
    };
    let (out, sent) = mpsc::channel(4);
    // Heard from before the first answer on: what changes meanwhile is not missed.
    let heard = asks.server.cx.events.listen();
    tokio::spawn(async move {
        pass_on(&asks, heard, &out).await;
        drop(place);
    });
    let sent = futures_util::stream::unfold(sent, |mut sent| async {
        let event: Event = sent.recv().await?;
        Some((Ok::<_, Infallible>(event), sent))
    });
    Ok(Sse::new(sent)
        .keep_alive(KeepAlive::new().interval(BEATS))
        .into_response())
}

/// Until he goes, the program stops, or he may not see it any more: that he is told.
async fn pass_on(asks: &Asks, mut heard: broadcast::Receiver<Said>, out: &mpsc::Sender<Event>) {
    let mut stops = asks.server.draining.subscribe();
    let (mut last, mut watched): (Option<Bytes>, _) = (None, BTreeSet::new());
    loop {
        let mut anyway = ANYWAY;
        match asks.again().await {
            Ok((answer, hangs_on)) => {
                watched = hangs_on;
                if last.as_ref() != Some(&answer) {
                    let event = Event::default().data(String::from_utf8_lossy(&answer));
                    last = Some(answer);
                    if out.send(event).await.is_err() {
                        return;
                    }
                }
            }
            // It passes: he keeps what he has, and it is asked again soon.
            Err(error) if error.refusal().is_none_or(|no| no.status == 503) => {
                anyway = APART * 5;
            }
            Err(error) => {
                let problem = Problem(error).json();
                let event = Event::default()
                    .event("end")
                    .data(String::from_utf8_lossy(&problem));
                let _ = out.send(event).await;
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
