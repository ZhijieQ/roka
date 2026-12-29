use std::{
    future::Future,
    ops::Deref,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use roka_calls::Twice;
use roka_core::{AtWork, Context, Error, Record, Refusal, Result, Tx};
use roka_database::{Batch, Got};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;
use tokio::{sync::watch, time::Instant};
use uuid::Uuid;

use crate::look::LONGER;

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

/// What a task ends with that could not begin here after all: it is due as before, for whoever has a place for it, and no try is used up.
pub fn given_back() -> Error {
    GivenBack.into()
}

/// Which other system it was that could not be reached, or did not answer as it should, where that is why something came to nothing.
pub fn away(error: &Error) -> Option<&str> {
    why_away(error).map(|(Away::Down(side) | Away::Slow(side) | Away::Unwell(side))| side.as_str())
}

/// A piece of work in the hands of who does it: what it was put in for, and all of [`AtWork`].
#[derive(Clone)]
pub struct Job(pub(crate) Arc<Inner>);

impl Deref for Job {
    type Target = AtWork;
    fn deref(&self) -> &AtWork {
        &self.0.work
    }
}

pub(crate) struct Inner {
    pub work: AtWork,
    pub id: i64,
    pub run: Uuid,
    pub tries: i64,
    /// Whose the task is: another each time it is taken up.
    pub hold: Uuid,
    /// Of its kind there may only be so many, or so many in a while.
    pub limited: bool,
    pub so_far: Json,
    pub within: Duration,
    pub ends: Mutex<Instant>,
    /// Which others were asked in an earlier try for what may not be done twice, since the last part that was done.
    pub asked: Mutex<Vec<String>>,
    pub stops: Option<watch::Receiver<bool>>,
    pub batch: Option<Uuid>,
    pub follows: Option<Uuid>,
    /// It was crossed off with what it changed ([`Job::finish`]): how it went is written down.
    pub finished: AtomicBool,
}

impl Job {
    /// By which it is found in the log and by the command `tasks`. No key to give another system: one with a key ([`crate::Task::key`])
    /// keeps it when it is done anew for something else.
    pub fn id(&self) -> i64 {
        self.0.id
    }
    /// The same at every try of the same thing, also where a person has it tried again; another each time it is begun anew, for what
    /// was put in while it was done or after it was given up. What another system is to know a piece of work by, where the work
    /// itself has nothing better (the number of the payment).
    pub fn run_id(&self) -> Uuid {
        self.0.run
    }
    /// 1 the first time.
    pub fn tries(&self) -> i64 {
        self.0.tries
    }
    /// The last there is to do, in one transaction with crossing the task off: both are there or neither, so that what is changed in
    /// it is changed once, whatever happens to this program or to the database. What only changes the database is done in this
    /// alone. Nothing comes after it but giving what it gave.
    pub async fn finish<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let (id, hold, limited) = (self.0.id, self.0.hold, self.0.limited);
        let (done, anew) = self
            .transaction(|tx| {
                if !limited {
                    tx.may_be_done_again();
                }
                let work = work(tx.clone());
                async move {
                    let done = work.await?;
                    // Put in again while it was done, it may not have seen what that was for. Another's meanwhile, it is not done here.
                    let anew = if tx.execute(DONE, &[&id, &hold]).await? > 0 {
                        None
                    } else if let Some(Due { at }) = tx.maybe(ANEW, &[&id, &hold]).await? {
                        Some(at)
                    } else {
                        return Err(GivenBack.into());
                    };
                    Ok((done, anew))
                }
            })
            .await?;
        self.0.finished.store(true, Ordering::Release);
        if let Some(at) = anew {
            self.context().wake_from(at);
        }
        Ok(done)
    }
    pub(crate) fn is_finished(&self) -> bool {
        self.0.finished.load(Ordering::Acquire)
    }

    /// Calls another system through what watches it (its breaker, how long a call may take): what it refuses is given up at once,
    /// and waits for a person; while it is slow the task is tried again later, and while it is down it is put off, which is no try.
    ///
    /// What it would do twice ([`Twice::Double`]) is asked once: that it goes out is written down before, so that it is not asked
    /// again when no answer came, nor when this program ended or what came after it went wrong. It stops then
    /// (`<side>_unknown`), unless whoever asked goes on with it: looks what became of it, writes down that it is not known. A
    /// part that was done ([`Job::step`]) is behind it; a person who has the task tried again has it asked again.
    pub async fn call<O, A>(
        &self,
        side: &roka_calls::Side,
        twice: Twice<'_>,
        ask: impl FnOnce() -> A,
    ) -> Result<O>
    where
        A: Future<Output = std::result::Result<O, roka_calls::No<anyhow::Error>>>,
    {
        let once = twice == Twice::Double;
        if once {
            let before = self.0.asked.lock().unwrap_or_else(PoisonError::into_inner);
            if before.iter().any(|name| name == side.name) {
                return Err(not_known(
                    side.name,
                    "it was asked before, and not heard of",
                ));
            }
        }
        if once {
            let put = "array_append(array_remove(asked, $3), $3)";
            self.write_down(put, side.name).await?;
        }
        let done = side.call(None, ask).await;
        if once && done.as_ref().is_err_and(|failed| !failed.may_be_done()) {
            self.write_down("array_remove(asked, $3)", side.name)
                .await?;
        }
        outcome(side.name, twice, done)
    }

    async fn write_down(&self, asked: &str, side: &str) -> Result<()> {
        self.update(
            format!("UPDATE roka_tasks.task SET asked = {asked} WHERE id = $1 AND hold = $2 AND NOT stopped"),
            vec![
                Box::new(self.0.id),
                Box::new(self.0.hold),
                Box::new(side.to_owned()),
            ],
        )
        .await
    }

    /// Changes the row of this task, where it is still this one's.
    async fn update(
        &self,
        sql: impl Into<std::borrow::Cow<'static, str>>,
        with: Vec<roka_database::Param>,
    ) -> Result<()> {
        let mut batch = Batch::default();
        batch.change("tasks", None, sql, with);
        let db = self.context().write.get().await?;
        let ours = matches!(batch.alone(&db).await?.first(), Some(Got::Changed(1)));
        if ours { Ok(()) } else { Err(GivenBack.into()) }
    }

    /// What was kept with the last part that was done, by whoever did it.
    pub fn so_far<S: DeserializeOwned>(&self) -> Result<Option<S>> {
        Ok(serde_json::from_value(self.0.so_far.clone())?)
    }

    /// So many parts of so many are done, and `so_far` is all the next one needs to go on from here: whoever takes it up after a
    /// failure finds it in [`Job::so_far`]. The time it may take begins anew. An error is to be passed on with `?`: here ends one whose
    /// batch was cancelled, too.
    pub async fn step(&self, done: i64, parts: i64, so_far: &impl Serialize) -> Result<()> {
        self.update(
            "WITH low AS (UPDATE roka_tasks.look SET ended = least(ended, $6), next_at = least(next_at, $6) WHERE greatest(ended, next_at) > $6) UPDATE roka_tasks.task SET done = $3, parts = $4, so_far = $5, until = $6, silent = 0, asked = '{}' WHERE id = $1 AND hold = $2 AND NOT stopped AND (batch IS NULL OR EXISTS (SELECT FROM roka_tasks.batch b WHERE b.id = batch AND b.cancelled_at IS NULL))",
            vec![
                Box::new(self.0.id),
                Box::new(self.0.hold),
                Box::new(done),
                Box::new(parts),
                Box::new(serde_json::to_value(so_far)?),
                Box::new(until(self.context(), self.0.within)),
            ],
        )
        .await?;
        if let Some(batch) = self.0.batch {
            self.context().events.tell([crate::batch::topic(batch)]);
        }
        if self.0.stops.as_ref().is_some_and(|stop| *stop.borrow()) {
            return Err(GivenBack.into());
        }
        self.0
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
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

/// Since when one is due that is as new.
#[derive(Debug, Record)]
struct Due {
    at: Timestamp,
}

/// $1 is the task, $2 whose it is.
const DONE: &str =
    "DELETE FROM roka_tasks.task WHERE id = $1 AND hold = $2 AND NOT stopped AND again IS NULL";
/// Put in again while it was done: it is as new, and due at what this gives.
pub(crate) const ANEW: &str = "UPDATE roka_tasks.task SET run = gen_random_uuid(), at = again, again = NULL, until = NULL, hold = NULL, tries = 0, silent = 0, failed = NULL, refusal = NULL, away = NULL, since = NULL, done = NULL, parts = NULL, so_far = NULL, asked = '{}', trace = NULL WHERE id = $1 AND hold = $2 AND NOT stopped AND again IS NOT NULL RETURNING at";

/// Until when something that may take so long is not for another.
pub(crate) fn until(cx: &Context, within: Duration) -> Timestamp {
    cx.now() + SignedDuration::try_from(within).unwrap_or(LONGER) + LONGER
}

fn not_known(side: &str, said: impl std::fmt::Display) -> Error {
    let no = Refusal::new(422, format!("{side}_unknown")).as_said(said);
    tracing::error!(side, said = no.said, "what became of it is not known");
    no.into()
}

/// How a call to another system came out, as a task takes it.
pub fn outcome<O>(
    side: &str,
    twice: Twice<'_>,
    done: std::result::Result<O, roka_calls::Failed<anyhow::Error>>,
) -> Result<O> {
    match done {
        Ok(done) => Ok(done),
        Err(roka_calls::Failed::Refused(error)) => {
            let error = format!("{error:#}");
            tracing::error!(side, error, "the other side refused it");
            Err(Refusal::new(422, format!("{side}_refused"))
                .as_said(error)
                .into())
        }
        Err(failed) if twice == Twice::Double && failed.may_be_done() => {
            Err(not_known(side, failed))
        }
        Err(roka_calls::Failed::Shut) => Err(Away::Down(side.to_owned()).into()),
        Err(roka_calls::Failed::TooLong) => Err(Away::Slow(side.to_owned()).into()),
        Err(roka_calls::Failed::NotDone(error) | roka_calls::Failed::Unknown(error)) => {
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
            Twice::Harmless,
            Err(roka_calls::Failed::Refused(anyhow::anyhow!(
                "no such account"
            ))),
        );
        let refused = refused.unwrap_err();
        assert!(!not_called(&refused));
        assert!(refused.to_string().contains("no such account"));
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
            roka_calls::Failed::NotDone(anyhow::anyhow!("nobody listens there")),
            roka_calls::Failed::Unknown(anyhow::anyhow!("503")),
        ] {
            let known = !passes.may_be_done();
            let shut = matches!(passes, roka_calls::Failed::Shut);
            let error = outcome::<()>("bank", Twice::InIt, Err(passes)).unwrap_err();
            assert!(error.refusal().is_none());
            assert_eq!(away(&error), Some("bank"));
            assert_eq!(not_called(&error), shut, "nobody was asked");
            // What may have been done and would be done twice is not tried again.
            let passes = if known {
                roka_calls::Failed::Shut
            } else {
                roka_calls::Failed::TooLong
            };
            let error = outcome::<()>("bank", Twice::Double, Err(passes)).unwrap_err();
            assert_eq!(error.refusal().is_none(), known);
        }
    }
}
