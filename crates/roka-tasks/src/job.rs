use std::{
    future::Future,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use roka_core::{Action, Caller, Context, Error, Outcome, Reader, Result, Tx};
use roka_database::{Batch, Got};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use tokio::{sync::watch, time::Instant};

/// It is given back for another instance to go on with: this one is to stop, or it is not this one's any more.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("given back")]
pub(crate) struct GivenBack;

/// Another system did not do what it was asked, and not because it refused: what went wrong is on its side, or on the way there.
#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum Away {
    /// It is down and was not called: it was not tried, and is put off without a try being used up.
    #[error("{0} is down: not called")]
    Down(String),
    #[error("{0} took too long")]
    Slow(String),
    /// It gave no answer, or none that is one: what there was of it stands behind this.
    #[error("{0}")]
    Unwell(String),
}

fn why_away(error: &Error) -> Option<&Away> {
    match error {
        Error::Failed(error) => error.downcast_ref(),
        Error::Refused(_) => None,
    }
}

/// Whether another system was not asked at all, for it is known to be down: `job.call` gave this error without calling it. Who counts how
/// often the other side was asked does not count this one.
pub fn not_called(error: &Error) -> bool {
    matches!(why_away(error), Some(Away::Down(_)))
}

/// Which other system it was that could not be reached, or did not answer as it should, where that is why something came to nothing.
pub fn away(error: &Error) -> Option<&str> {
    why_away(error).map(|(Away::Down(side) | Away::Slow(side) | Away::Unwell(side))| side.as_str())
}

/// A piece of work in the hands of who does it.
#[derive(Clone)]
pub struct Job(pub(crate) Arc<Inner>);

pub(crate) struct Inner {
    pub cx: Context,
    pub id: i64,
    pub name: &'static str,
    pub cause: String,
    pub tries: i64,
    pub so_far: Json,
    pub within: Duration,
    pub ends: Mutex<Instant>,
    pub stops: Option<watch::Receiver<bool>>,
}

impl Job {
    /// The same however often it is tried: for another system to know it by.
    pub fn id(&self) -> i64 {
        self.0.id
    }
    /// 1 the first time.
    pub fn tries(&self) -> i64 {
        self.0.tries
    }
    pub fn context(&self) -> &Context {
        &self.0.cx
    }
    /// Something the system was given at the start, by its type.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.0.cx.shared()
    }

    /// Changes something in one transaction, as the system. It may be done more than once, where another transaction was in its
    /// way; only the last counts. Nothing that takes long belongs in it.
    pub async fn transaction<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let caller = Caller::system(self.0.cause.clone());
        self.0
            .cx
            .transaction(&caller, &Action::new(self.0.name), work)
            .await
    }

    /// The same for what is kept of a try that came to nothing (how often another system gave none): in the audit it stands as
    /// failed, not as done. It is for what the program counts for itself: a record changed in it was changed, and has that in its
    /// history.
    pub async fn in_vain<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let caller = Caller::system(self.0.cause.clone());
        let mut action = Action::new(self.0.name);
        action.outcome = Outcome::Failed;
        self.0.cx.transaction(&caller, &action, work).await
    }

    /// Looks for a report or an export, as the system: on the copy that follows the database where it is near enough, else on the
    /// database itself ([`Reader::for_reports`]).
    pub async fn report(&self) -> Result<Reader> {
        let caller = Caller::system(self.0.cause.clone());
        Reader::for_reports(&self.0.cx, caller, Action::new(self.0.name)).await
    }

    /// Calls another system through what watches it (its breaker, how long a call may take): what it refuses is given up at once,
    /// and waits for a person; while it is slow the task is tried again later, and while it is down it is put off, which is no try.
    pub async fn call<O, A>(&self, side: &roka_calls::Side, ask: impl FnOnce() -> A) -> Result<O>
    where
        A: Future<Output = std::result::Result<O, roka_calls::No<anyhow::Error>>>,
    {
        outcome(side.name, side.call(None, ask).await)
    }

    /// What was kept with the last part that was done, by whoever did it.
    pub fn so_far<S: DeserializeOwned>(&self) -> Result<Option<S>> {
        Ok(serde_json::from_value(self.0.so_far.clone())?)
    }

    /// So many parts of so many are done, and `so_far` is all the next one needs to go on from here: whoever takes it up after a
    /// failure finds it in [`Job::so_far`]. The time it may take begins anew. An error is to be passed on with `?`.
    pub async fn step(&self, done: i64, parts: i64, so_far: &impl Serialize) -> Result<()> {
        let mut batch = Batch::default();
        batch.change(
            "tasks",
            None,
            "UPDATE roka_tasks.task SET done = $3, parts = $4, so_far = $5, at = $6, silent = 0 WHERE id = $1 AND tries = $2 AND NOT stopped",
            vec![
                Box::new(self.0.id),
                Box::new(self.0.tries),
                Box::new(done),
                Box::new(parts),
                Box::new(serde_json::to_value(so_far)?),
                Box::new(until(&self.0.cx, self.0.within)),
            ],
        );
        let db = self
            .0
            .cx
            .write
            .get()
            .await
            .map_err(roka_database::Error::from)?;
        let ours = matches!(batch.alone(&db).await?.first(), Some(Got::Changed(1)));
        if !ours || self.0.stops.as_ref().is_some_and(|stop| *stop.borrow()) {
            return Err(GivenBack.into());
        }
        *self.0.ends.lock().unwrap_or_else(PoisonError::into_inner) =
            Instant::now() + self.0.within;
        Ok(())
    }

    /// Until its time is up.
    pub(crate) async fn over(&self) {
        loop {
            let ends = *self.0.ends.lock().unwrap_or_else(PoisonError::into_inner);
            if Instant::now() >= ends {
                return;
            }
            tokio::time::sleep_until(ends).await;
        }
    }
}

/// Until when something that may take so long is not for another.
pub(crate) fn until(cx: &Context, within: Duration) -> Timestamp {
    let more = SignedDuration::try_from(within + Duration::from_mins(1));
    cx.now() + more.unwrap_or(SignedDuration::from_mins(2))
}

/// How a call to another system came out, as a task takes it.
pub fn outcome<O>(
    side: &str,
    done: std::result::Result<O, roka_calls::Failed<anyhow::Error>>,
) -> Result<O> {
    match done {
        Ok(done) => Ok(done),
        Err(roka_calls::Failed::Refused(error)) => {
            tracing::error!(side, %error, "the other side refused it");
            Err(roka_core::refuse(format!("{side}_refused")))
        }
        Err(roka_calls::Failed::Shut) => Err(Away::Down(side.to_owned()).into()),
        Err(roka_calls::Failed::TooLong) => Err(Away::Slow(side.to_owned()).into()),
        Err(roka_calls::Failed::Broken(error)) => {
            Err(error.context(Away::Unwell(side.to_owned())).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_other_side_refuses_is_given_up_and_the_rest_tried_again() {
        let refused = outcome::<()>(
            "bank",
            Err(roka_calls::Failed::Refused(anyhow::anyhow!(
                "no such account"
            ))),
        );
        let refused = refused.unwrap_err();
        assert_eq!(away(&refused), None, "it answered");
        assert_eq!(
            refused.refusal().map(|no| no.code.clone()),
            Some("bank_refused".to_owned())
        );
        let ours: Error = anyhow::anyhow!("no paper").into();
        assert_eq!(away(&ours), None);
        for passes in [
            roka_calls::Failed::Shut,
            roka_calls::Failed::TooLong,
            roka_calls::Failed::Broken(anyhow::anyhow!("503")),
        ] {
            let error = outcome::<()>("bank", Err(passes)).unwrap_err();
            assert!(error.refusal().is_none());
            assert_eq!(away(&error), Some("bank"));
        }
    }

    #[test]
    fn it_is_seen_that_the_other_side_was_not_asked() {
        let asked = |failed| !not_called(&outcome::<()>("bank", Err(failed)).unwrap_err());
        assert!(!asked(roka_calls::Failed::Shut));
        for asked_in_vain in [
            roka_calls::Failed::TooLong,
            roka_calls::Failed::Broken(anyhow::anyhow!("503")),
            roka_calls::Failed::Refused(anyhow::anyhow!("no such account")),
        ] {
            assert!(asked(asked_in_vain));
        }
    }
}
