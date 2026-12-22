use std::{collections::VecDeque, sync::Mutex, time::Duration};

use tokio::time::Instant;

use crate::lock;

/// Stops calling another program that is down. It goes by the last calls, not by the last
/// seconds: a customer's system is called a few times a minute, where a window of time holds too little to tell. It is
/// shut when the last five failed, over a second or more, or sixteen of the last twenty; then one call is let through now
/// and then, at intervals that double from one second up to fifteen; three answers in a row and it is open again.
#[derive(Debug)]
pub struct Breaker(Mutex<State>);

const KEPT: usize = 20;
const MOST_FAILED: usize = 16;
const IN_A_ROW: usize = 5;
const OVER: Duration = Duration::from_secs(1);
const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(15);
/// Once it answers again, until it is open.
const SOON: Duration = Duration::from_millis(200);
const ANSWERS: u32 = 3;

#[derive(Debug)]
enum State {
    Open {
        last: VecDeque<(Instant, bool)>,
    },
    Shut {
        next: Instant,
        gap: Duration,
        answers: u32,
    },
}

impl Default for Breaker {
    fn default() -> Self {
        Self(Mutex::new(State::Open {
            last: VecDeque::with_capacity(KEPT),
        }))
    }
}

impl Breaker {
    /// Whether to call now. `false`: not called; the work is put back for later and this is no failed try of it.
    pub fn allow(&self) -> bool {
        let now = Instant::now();
        match &mut *lock(&self.0) {
            State::Open { .. } => true,
            State::Shut { next, gap, .. } => {
                let due = now >= *next;
                if due {
                    // Only this one: the others wait for what it brings, or for the next.
                    *next = now + *gap;
                }
                due
            }
        }
    }

    /// How a call ended. That the other side refused, or found the input wrong, is an answer: it is up.
    pub fn done(&self, answered: bool) {
        let now = Instant::now();
        let state = &mut *lock(&self.0);
        match state {
            State::Open { last } => {
                if last.len() == KEPT {
                    last.pop_front();
                }
                last.push_back((now, answered));
                let failed = last.iter().filter(|(_, answered)| !answered).count();
                let row = last
                    .iter()
                    .rev()
                    .take(IN_A_ROW)
                    .take_while(|(_, answered)| !answered);
                let long = last.len().checked_sub(IN_A_ROW).and_then(|i| last.get(i));
                let in_a_row = row.count() == IN_A_ROW
                    && long.is_some_and(|(at, _)| now.duration_since(*at) >= OVER);
                if in_a_row || failed >= MOST_FAILED {
                    *state = State::Shut {
                        next: now + FIRST,
                        gap: FIRST,
                        answers: 0,
                    };
                }
            }
            State::Shut { next, gap, answers } if answered => {
                *answers += 1;
                (*gap, *next) = (SOON, now + SOON);
                if *answers >= ANSWERS {
                    *state = State::Open {
                        last: VecDeque::with_capacity(KEPT),
                    };
                }
            }
            State::Shut { next, gap, answers } => {
                *gap = (*gap * 2).clamp(FIRST, LONGEST);
                (*next, *answers) = (now + *gap, 0);
            }
        }
    }
}
