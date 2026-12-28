use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use hyper::rt::{Sleep, Timer};
use tokio::{sync::Semaphore, time};

/// How long a client may take to send the head of a request, once it has begun.
pub(crate) const HEAD: Duration = Duration::from_secs(10);

/// How long a connection nobody says anything on is kept. A proxy in front has to let go of it first: whoever closes while the
/// other sends loses a request, and one that alters something is not sent again by a proxy. Caddy keeps one for two minutes,
/// most others for a minute or a minute and a half.
pub const KEPT: Duration = Duration::from_secs(150);

/// How long one connection may be quiet, by what was heard on it since a request was waited for.
#[derive(Clone)]
pub(crate) struct Quiet {
    heard: Arc<AtomicBool>,
    room: Arc<Semaphore>,
    most: usize,
}

impl Quiet {
    pub fn new(room: Arc<Semaphore>, most: usize) -> Self {
        Self {
            heard: Arc::default(),
            room,
            most,
        }
    }
    pub fn hears(&self) {
        self.heard.store(true, Ordering::Relaxed);
    }
    fn until(&self, end: Instant) -> Lasts {
        self.heard.store(false, Ordering::Relaxed);
        Lasts {
            quiet: self.clone(),
            end: end.into(),
            begun: false,
            sleep: Box::pin(time::sleep(HEAD)),
        }
    }
    /// So many are there that a place is worth more than a connection somebody may come back to.
    fn crowded(&self) -> bool {
        self.room.available_permits() < self.most / 2
    }
}

/// Over when a connection was quiet for too long.
pub(crate) struct Lasts {
    quiet: Quiet,
    end: time::Instant,
    begun: bool,
    sleep: Pin<Box<time::Sleep>>,
}

impl Future for Lasts {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if !self.begun && self.quiet.heard.load(Ordering::Relaxed) {
            self.begun = true;
            self.sleep.as_mut().reset(time::Instant::now() + HEAD);
        }
        loop {
            ready!(self.sleep.as_mut().poll(cx));
            let now = time::Instant::now();
            if self.begun || now >= self.end || self.quiet.crowded() {
                return Poll::Ready(());
            }
            let next = self.end.min(now + HEAD);
            self.sleep.as_mut().reset(next);
        }
    }
}

impl Sleep for Lasts {}

impl Timer for Quiet {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        self.sleep_until(self.now() + duration)
    }
    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        Box::pin(self.until(deadline))
    }
    fn now(&self) -> Instant {
        time::Instant::now().into_std()
    }
    fn reset(&self, sleep: &mut Pin<Box<dyn Sleep>>, deadline: Instant) {
        let Some(lasts) = sleep.as_mut().downcast_mut_pin::<Lasts>() else {
            *sleep = self.sleep_until(deadline);
            return;
        };
        let lasts = lasts.get_mut();
        self.heard.store(false, Ordering::Relaxed);
        lasts.end = deadline.into();
        lasts.begun = false;
        lasts.sleep.as_mut().reset(time::Instant::now() + HEAD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn took(waits: impl Future<Output = ()>) -> u64 {
        let begun = time::Instant::now();
        waits.await;
        begun.elapsed().as_secs()
    }

    #[tokio::test(start_paused = true)]
    async fn a_quiet_line_is_kept_longer_than_a_proxy_keeps_it_and_a_head_that_has_begun_is_not() {
        let room = Arc::new(Semaphore::new(4));
        let quiet = Quiet::new(room.clone(), 4);
        assert_eq!(took(quiet.sleep(KEPT)).await, KEPT.as_secs());

        let mut timer = quiet.sleep(KEPT);
        let begins = async {
            time::sleep(Duration::from_secs(95)).await;
            quiet.hears();
        };
        let waits = async {
            tokio::select! { () = &mut timer => {}, () = async { begins.await; std::future::pending().await } => {} }
        };
        let head = took(waits).await;
        assert!((105..=115).contains(&head), "{head}");

        let _places = room.clone().acquire_many_owned(3).await.unwrap();
        quiet.reset(&mut timer, quiet.now() + KEPT);
        assert_eq!(took(timer).await, HEAD.as_secs(), "few places are left");
    }
}
