//! One request while it is worked on. A place at the gate is for what is worked on, not for what is awaited: while the sender is
//! waited for the place is another's, and only when all of it has come is one taken again. A sender may take his time, not all of
//! it, and what is kept of all those who do has an end too. Nothing is worked on for ever.

use std::{
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    body::{Body, BodyDataStream, HttpBody},
    extract::Request,
    response::{IntoResponse, Response},
};
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, stream};
use roka_core::{Refusal, Result};
use roka_guard::{Gate, Pass, What};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, timeout},
};

use crate::{Problem, Server};

/// How long one request is worked on at most; waiting for its sender does not count.
pub(crate) const LONGEST: Duration = Duration::from_mins(1);

/// How long whoever sent a request waits for the answer, where the way it came by tells so: put beside it (an extension), it is
/// worked on no longer, and neither is what it asks of the database.
#[derive(Clone, Copy, Debug)]
pub struct Waits(pub Duration);
/// A body is mostly there with its head or right behind it: so long the place is kept.
const RIGHT_BEHIND: Duration = Duration::from_millis(10);
/// A sender who stops for so long is not waited for.
const IDLE: Duration = Duration::from_secs(15);
/// Nor one who has been waited for longer than [`IDLE`] and what he sent takes at so many bytes a second.
const SLOWEST: u64 = 8 << 10;
/// What is kept at most of all the bodies that are still coming.
pub(crate) const MOST_KEPT: usize = 64 << 20;

/// Why a body is not taken to its end.
#[derive(Clone, Copy, Debug, thiserror::Error)]
enum Cut {
    #[error("the body comes too slowly")]
    Slow,
    #[error("too much is being worked on")]
    Busy,
}

/// What a request has of the gate, and what is known of its sender.
pub(crate) struct Coming {
    begun: Instant,
    longest: Duration,
    gate: Arc<Gate>,
    what: What,
    kept: Arc<Semaphore>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pass: Option<Pass>,
    /// Goes on to where it is kept as it comes: it takes no memory here.
    passed_on: bool,
    came: u64,
    keeps: Option<OwnedSemaphorePermit>,
    waited: Duration,
    waits_since: Option<Instant>,
    cut: Option<Cut>,
}

impl Coming {
    /// What the program asks itself, for an answer that is sent live: in a place as any other's. None where too much is worked on.
    pub(crate) async fn within(gate: &Arc<Gate>, kept: &Arc<Semaphore>) -> Option<Arc<Self>> {
        let coming = Self::new(gate, kept, What::Look, None);
        coming.enter().await.ok()?;
        Some(Arc::new(coming))
    }
    fn new(gate: &Arc<Gate>, kept: &Arc<Semaphore>, what: What, waits: Option<&Waits>) -> Self {
        Self {
            begun: Instant::now(),
            longest: waits.map_or(LONGEST, |waits| waits.0.min(LONGEST)),
            gate: gate.clone(),
            what,
            kept: kept.clone(),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The body goes on as it comes, and whoever takes it sees to how much of it there is.
    pub(crate) fn passed_on(&self) {
        self.state().passed_on = true;
    }

    /// How long its sender has been waited for.
    pub(crate) fn waited(&self) -> Duration {
        let s = self.state();
        s.waited + s.waits_since.map_or(Duration::ZERO, |at| at.elapsed())
    }

    /// How much longer it is worked on.
    pub(crate) fn left(&self) -> Duration {
        self.longest
            .saturating_sub(self.begun.elapsed().saturating_sub(self.waited()))
    }

    /// Its place is another's while something elsewhere is waited for. Afterwards it has one again or, where there is none, goes on
    /// all the same: what was done elsewhere is not to be thrown away.
    pub(crate) async fn aside<O>(&self, other: impl Future<Output = O>) -> O {
        let pass = self.state().pass.take();
        let had = pass.is_some();
        drop(pass);
        let done = other.await;
        if had && let Ok(pass) = self.gate.enter(self.what).await {
            self.state().pass = Some(pass);
        }
        done
    }

    fn cut(&self, why: Cut) -> Cut {
        self.state().cut = Some(why);
        why
    }

    async fn enter(&self) -> Result<(), Cut> {
        match self.gate.enter(self.what).await {
            Ok(pass) => {
                let mut s = self.state();
                (s.pass, s.keeps) = (Some(pass), None);
                Ok(())
            }
            Err(roka_guard::Busy) => Err(self.cut(Cut::Busy)),
        }
    }

    /// What comes next, and none at the end.
    async fn next(&self, body: &mut BodyDataStream) -> anyhow::Result<Option<Bytes>> {
        self.state().waits_since = Some(Instant::now());
        let mut next = pin!(body.next());
        let some = match timeout(RIGHT_BEHIND, &mut next).await {
            Ok(some) => some,
            Err(_) => {
                self.lets_go()?;
                let some = timeout(self.patience(), next).await;
                some.map_err(|_| self.cut(Cut::Slow))?
            }
        };
        {
            let mut s = self.state();
            if let Some(at) = s.waits_since.take() {
                s.waited += at.elapsed();
            }
        }
        let Some(some) = some.transpose()? else {
            let mut there = self.state().pass.is_some();
            if !there {
                there = self.enter().await.is_ok();
            }
            // What was kept as it came is not thrown away for want of a place: there are only so many of those.
            if !there && self.state().passed_on {
                self.state().cut = None;
                there = true;
            }
            return if there {
                Ok(None)
            } else {
                Err(Cut::Busy.into())
            };
        };
        self.state().came += some.len() as u64;
        if self.state().pass.is_none() {
            self.keeps(some.len())?;
        }
        Ok(Some(some))
    }

    /// Whoever waits at the gate goes on in its place.
    fn lets_go(&self) -> Result<(), Cut> {
        let (pass, came) = {
            let mut s = self.state();
            (s.pass.take(), s.came)
        };
        if pass.is_some() {
            self.keeps(usize::try_from(came).unwrap_or(usize::MAX))?;
        }
        Ok(())
    }

    /// So many bytes more are kept while the rest is waited for.
    fn keeps(&self, more: usize) -> Result<(), Cut> {
        if self.state().passed_on {
            return Ok(());
        }
        let more = u32::try_from(more).unwrap_or(u32::MAX);
        let Ok(more) = self.kept.clone().try_acquire_many_owned(more) else {
            return Err(self.cut(Cut::Busy));
        };
        let mut s = self.state();
        match &mut s.keeps {
            Some(all) => all.merge(more),
            none => *none = Some(more),
        }
        Ok(())
    }

    /// How much longer the next bytes are waited for.
    fn patience(&self) -> Duration {
        let waited = self.waited();
        let in_all = IDLE + Duration::from_secs(self.state().came / SLOWEST);
        in_all.saturating_sub(waited).min(IDLE)
    }
}

impl Server {
    /// Takes all of a body before it is known what it asks for: at most so many bytes, no slower than any other may come, and no more
    /// of all of them together than is kept of those.
    pub async fn whole(&self, body: Body, most: usize) -> Result<Bytes> {
        let coming = Coming::new(&self.gate, &self.kept, What::Look, None);
        let mut body = body.into_data_stream();
        let mut all = BytesMut::new();
        loop {
            coming.state().waits_since = Some(Instant::now());
            let next = timeout(coming.patience(), body.next()).await;
            let next = next.map_err(|_| refusal(Cut::Slow))?;
            {
                let mut s = coming.state();
                if let Some(at) = s.waits_since.take() {
                    s.waited += at.elapsed();
                }
            }
            let Some(some) = next.transpose().map_err(anyhow::Error::from)? else {
                return Ok(all.freeze());
            };
            if all.len() + some.len() > most {
                return Err(Refusal::new(413, "body_too_large").into());
            }
            coming.state().came += some.len() as u64;
            coming.keeps(some.len()).map_err(refusal)?;
            all.extend_from_slice(&some);
        }
    }
}

/// Works on a request, in a place among those worked on at once.
pub(crate) async fn worked_on<F: Future<Output = Response>>(
    gate: &Arc<Gate>,
    kept: &Arc<Semaphore>,
    what: What,
    mut request: Request,
    work: impl FnOnce(Request) -> F,
) -> Response {
    let coming = Arc::new(Coming::new(gate, kept, what, request.extensions().get()));
    if let Err(why) = coming.enter().await {
        return refused(why);
    }
    if !request.body().is_end_stream() {
        let body = std::mem::take(request.body_mut()).into_data_stream();
        let with = (body, coming.clone());
        *request.body_mut() =
            Body::from_stream(stream::try_unfold(with, |(mut body, coming)| async move {
                let some = coming.next(&mut body).await?;
                anyhow::Ok(some.map(|some| (some, (body, coming))))
            }));
    }
    request.extensions_mut().insert(coming.clone());
    let mut work = pin!(work(request));
    let response = loop {
        let left = coming.left();
        if left.is_zero() {
            return Problem::from(Refusal::new(503, "took_too_long")).into_response();
        }
        if let Ok(response) = timeout(left, &mut work).await {
            break response;
        }
    };
    // Whoever read it knows only that it broke off.
    let cut = coming.state().cut;
    cut.map_or(response, refused)
}

fn refused(why: Cut) -> Response {
    Problem::from(refusal(why)).into_response()
}

fn refusal(why: Cut) -> Refusal {
    match why {
        Cut::Slow => Refusal::new(408, "body_too_slow").passing(),
        Cut::Busy => {
            crate::around::shed();
            Refusal::new(503, "busy").again_in(Duration::from_secs(1))
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where it is not as it should be"
)]
mod tests {
    use axum::body::to_bytes;

    use super::*;

    const PATIENCE: Duration = Duration::from_millis(50);

    /// A body of so many pieces, one after each pause.
    fn sent(pieces: usize, piece: usize, pause: Duration) -> Request {
        let pieces = stream::iter(0..pieces).then(move |_| async move {
            tokio::time::sleep(pause).await;
            Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; piece]))
        });
        Request::new(Body::from_stream(pieces))
    }

    async fn status(gate: &Arc<Gate>, kept: &Arc<Semaphore>, request: Request) -> (u16, usize) {
        let read = async |request: Request| match to_bytes(request.into_body(), usize::MAX).await {
            Ok(all) => ([("size", all.len().to_string())], "").into_response(),
            Err(_) => axum::http::StatusCode::BAD_REQUEST.into_response(),
        };
        let answer = worked_on(gate, kept, What::Act, request, read).await;
        let size = answer.headers().get("size");
        let size = size.and_then(|v| v.to_str().ok()?.parse().ok());
        (answer.status().as_u16(), size.unwrap_or_default())
    }

    fn place(places: usize) -> (Arc<Gate>, Arc<Semaphore>) {
        (
            Gate::new(places, PATIENCE),
            Arc::new(Semaphore::new(1 << 20)),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_sender_may_take_longer_than_the_work_and_not_stop() {
        let (gate, kept) = place(1);
        let steady = sent(50, 20_000, Duration::from_secs(2));
        assert_eq!(status(&gate, &kept, steady).await, (200, 1_000_000));
        let stopped = sent(2, 20_000, Duration::from_secs(16));
        assert_eq!(status(&gate, &kept, stopped).await.0, 408);
        let trickle = sent(1000, 1, Duration::from_secs(1));
        let begun = Instant::now();
        assert_eq!(status(&gate, &kept, trickle).await.0, 408);
        assert!(
            begun.elapsed() < Duration::from_secs(17),
            "{:?}",
            begun.elapsed()
        );
        assert_eq!(kept.available_permits(), 1 << 20, "nothing is held on to");
    }

    #[tokio::test(start_paused = true)]
    async fn who_is_waited_for_holds_no_place() {
        let (gate, kept) = place(2);
        let slow = (0..200).map(|_| status(&gate, &kept, sent(8, 1, Duration::from_secs(1))));
        let slow = futures_util::future::join_all(slow);
        let quick = async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let begun = Instant::now();
            let got = status(&gate, &kept, Request::new(Body::empty())).await;
            (got.0, begun.elapsed())
        };
        let (_, (got, took)) = tokio::join!(slow, quick);
        assert_eq!((got, took), (200, Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_kept_of_those_still_coming_has_an_end() {
        let (gate, kept) = place(8);
        let two = [(); 2].map(|()| status(&gate, &kept, sent(6, 100_000, Duration::from_secs(1))));
        let [a, b] = futures_util::future::join_all(two)
            .await
            .try_into()
            .unwrap();
        assert_eq!((a.0.min(b.0), a.0.max(b.0)), (200, 503));
        assert_eq!(kept.available_permits(), 1 << 20);
    }

    #[tokio::test(start_paused = true)]
    async fn work_ends_after_a_minute_of_its_own() {
        let (gate, kept) = place(1);
        let begun = Instant::now();
        let slow = async |request: Request| {
            let _ = to_bytes(request.into_body(), usize::MAX).await;
            tokio::time::sleep(Duration::from_secs(100)).await;
            "".into_response()
        };
        let request = sent(10, 20_000, Duration::from_secs(2));
        let answer = worked_on(&gate, &kept, What::Act, request, slow).await;
        assert_eq!(
            (answer.status().as_u16(), begun.elapsed().as_secs()),
            (503, 80)
        );
    }
}
