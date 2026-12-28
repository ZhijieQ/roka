use std::sync::{Arc, Mutex, PoisonError, Weak};

use jiff::Timestamp;
use tokio::sync::Notify;

use crate::{Said, Topic};

/// What is told of a task that was put in, with the moment it is due from: `roka.due/<tenths of a second>`.
const DUE: &str = "roka.due/";

/// What is told of tasks that were put in. The smaller says all that the larger does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TaskDue {
    /// Something was not heard: whoever looks for tasks looks through all.
    Anything,
    /// None of what this is about is due before.
    From(Timestamp),
}

impl TaskDue {
    pub(crate) fn topic(at: Timestamp) -> Topic {
        Topic::from(format!("{DUE}{}", at.as_millisecond().div_euclid(100)))
    }
    /// What another instance told, as it was heard.
    pub fn heard(said: &Said) -> Option<Self> {
        let Said::Changed(topics) = said else {
            return Some(Self::Anything);
        };
        let tenths = topics.iter().filter_map(|t| t.as_str().strip_prefix(DUE));
        let first = tenths.map(|n| n.parse::<i64>().ok()).min()?;
        let at = first.and_then(|n| Timestamp::from_millisecond(n.checked_mul(100)?).ok());
        Some(at.map_or(Self::Anything, Self::From))
    }
}

/// Tells whoever looks for tasks here that some were put in. Each finds what came since he last asked as one: he may ask seldom, and
/// miss nothing.
#[derive(Default)]
pub struct Dues(Mutex<Vec<Weak<Heard>>>);

#[derive(Default)]
struct Heard {
    first: Mutex<Option<TaskDue>>,
    more: Notify,
}

impl Dues {
    pub fn tell(&self, due: TaskDue) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|one| {
            let Some(one) = one.upgrade() else {
                return false;
            };
            let mut first = one.first.lock().unwrap_or_else(PoisonError::into_inner);
            *first = Some(first.map_or(due, |first| first.min(due)));
            drop(first);
            one.more.notify_one();
            true
        });
    }

    pub fn listen(&self) -> Listens {
        let one = Arc::new(Heard::default());
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(Arc::downgrade(&one));
        Listens(one)
    }
}

/// One who is told ([`Dues::listen`]).
pub struct Listens(Arc<Heard>);

impl Listens {
    /// What was told since this was asked last.
    pub fn told(&self) -> Option<TaskDue> {
        let mut first = self.0.first.lock().unwrap_or_else(PoisonError::into_inner);
        first.take()
    }

    /// The same, once there is something.
    pub async fn next(&self) -> TaskDue {
        loop {
            if let Some(due) = self.told() {
                return due;
            }
            self.0.more.notified().await;
        }
    }
}
