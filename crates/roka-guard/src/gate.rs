use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{sync::oneshot, time::Instant};

use crate::lock;

/// Lets so many requests be worked on at once. One more waits for a place, in turn, for as
/// long as `patience`: a burst gets in. Once somebody waited that long for nothing, more comes than can be done, and
/// waiting only makes everyone late: until nobody has been refused for as long as `patience`, one waits only `SHORT`, and
/// the newest goes first, whose caller is the likeliest still there. Who does something goes before who only looks.
///
/// After CoDel with adaptive LIFO, as at Facebook, which takes the line having been empty for the end of it: places that
/// come free together empty it for a moment, and it goes back and forth between the two.
#[derive(Debug)]
pub struct Gate {
    patience: Duration,
    state: Mutex<State>,
}

const SHORT: Duration = Duration::from_millis(5);

#[derive(Debug)]
struct State {
    free: usize,
    acting: VecDeque<Waiter>,
    looking: VecDeque<Waiter>,
    /// When somebody waited for nothing last.
    refused: Option<Instant>,
    next: u64,
}

#[derive(Debug)]
struct Waiter {
    id: u64,
    go: oneshot::Sender<Pass>,
}

/// What a request is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// It changes something: handing in, agreeing.
    Act,
    Look,
}

/// A place, given back when it is dropped.
#[derive(Debug)]
pub struct Pass(Option<Arc<Gate>>);

/// No place came free in time: answer 503 and say when to try again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

impl Gate {
    pub fn new(places: usize, patience: Duration) -> Arc<Self> {
        Arc::new(Self {
            patience,
            state: Mutex::new(State {
                free: places,
                acting: VecDeque::new(),
                looking: VecDeque::new(),
                refused: None,
                next: 0,
            }),
        })
    }

    /// A place now, or within a short while, or not at all. One who stops waiting is out of the line.
    pub async fn enter(self: &Arc<Self>, what: What) -> Result<Pass, Busy> {
        let (mut waiting, wait) = {
            let mut s = lock(&self.state);
            if s.free > 0 {
                s.free -= 1;
                return Ok(Pass(Some(self.clone())));
            }
            let now = Instant::now();
            let wait = if s.crowded(now, self.patience) {
                SHORT
            } else {
                self.patience
            };
            let (go, gone) = oneshot::channel();
            let id = s.next;
            s.next += 1;
            s.line(what).push_back(Waiter { id, go });
            (
                Waiting {
                    gate: self,
                    what,
                    id,
                    gone,
                    through: false,
                },
                wait,
            )
        };
        match tokio::time::timeout(wait, &mut waiting.gone).await {
            Ok(Ok(pass)) => {
                waiting.through = true;
                Ok(pass)
            }
            // A place may have been given at this very moment; it comes back by itself otherwise.
            Ok(Err(_)) | Err(_) => waiting.gone.try_recv().map_err(|_| {
                lock(&self.state).refused = Some(Instant::now());
                Busy
            }),
        }
    }

    /// How many wait now, for the metrics.
    pub fn waiting(&self) -> usize {
        let s = lock(&self.state);
        s.acting.len() + s.looking.len()
    }

    fn give_back(self: &Arc<Self>) {
        loop {
            let next = {
                let mut s = lock(&self.state);
                let now = Instant::now();
                let newest = s.crowded(now, self.patience);
                let line = if s.acting.is_empty() {
                    &mut s.looking
                } else {
                    &mut s.acting
                };
                let next = if newest {
                    line.pop_back()
                } else {
                    line.pop_front()
                };
                if next.is_none() {
                    s.free += 1;
                }
                next
            };
            let Some(waiter) = next else { return };
            match waiter.go.send(Pass(Some(self.clone()))) {
                Ok(()) => return,
                // He went away meanwhile: the place is for the next. Dropped here, it would come back to this function.
                Err(mut pass) => pass.0 = None,
            }
        }
    }
}

impl State {
    fn line(&mut self, what: What) -> &mut VecDeque<Waiter> {
        match what {
            What::Act => &mut self.acting,
            What::Look => &mut self.looking,
        }
    }
    fn crowded(&self, now: Instant, patience: Duration) -> bool {
        self.refused
            .is_some_and(|at| now.duration_since(at) <= patience)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        if let Some(gate) = self.0.take() {
            gate.give_back();
        }
    }
}

/// One in the line, out of it when he stops waiting.
struct Waiting<'a> {
    gate: &'a Gate,
    what: What,
    id: u64,
    gone: oneshot::Receiver<Pass>,
    /// He has his place, and is in the line no more.
    through: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.through {
            return;
        }
        let mut s = lock(&self.gate.state);
        // They stand by their numbers, so nobody walks the line to find himself: thousands give up at once.
        let line = s.line(self.what);
        if let Ok(at) = line.binary_search_by_key(&self.id, |w| w.id) {
            line.remove(at);
        }
    }
}
