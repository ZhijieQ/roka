use std::{
    any::Any,
    borrow::Cow,
    future::Future,
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::anyhow;
use futures_util::FutureExt;
use jiff::Timestamp;
use roka_database::{Batch, Got};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value as Json;

use crate::{
    Access, Caller, Context, Error, Event, Once, Outcome, Refusal, Result, Tx, once::Kept, owing,
};

/// What is done, for the audit and the log, and who it is for.
#[derive(Clone, Debug)]
pub struct Action {
    /// `orders.refund`.
    pub name: Cow<'static, str>,
    pub access: Access,
    /// It is in the audit when it went well.
    pub audited: bool,
    /// What it is in the audit when it went well: done, or failed where what it does is to give something up.
    pub outcome: Outcome,
    /// The version the caller saw of what he changes: of the records whose ids are in the address.
    pub if_match: Option<IfMatch>,
    /// It is only tried: all of it is done and checked, down to the constraints of the tables, and then undone. Nothing is kept,
    /// told or written down of it, a refusal neither.
    pub tried: bool,
    /// Of one request that is worked on in more than one transaction, or in none: whether it was asked in any of them over what
    /// its permission is held.
    pub weighed: Option<Weighed>,
    /// It is itself what was to be done to the records it locks before anybody else ([`crate::Owing`]): it does not wait for that.
    pub owed: bool,
    /// The type whose form ([`crate::Asks`]) what was sent is checked by: one that is never asked is a mistake of the code.
    pub asks: Option<&'static str>,
    /// Of an answer that is sent live, again and again.
    pub live: Option<Arc<SentLive>>,
    /// Until when whoever asked waits for it, where he said: the database is told, and ends what is not done by then.
    pub until: Option<Instant>,
}

/// What the answers of one live question know of each other.
#[derive(Debug, Default)]
pub struct SentLive {
    /// From where on they tell, as said by the first ([`crate::Reader::from_the_first`]).
    pub from: OnceLock<String>,
    /// The last is not all there is by now ([`crate::Reader::is_not_all`]): it is asked again soon, though nothing is said.
    pub not_all: AtomicBool,
    /// How far they have looked without finding anything for him ([`crate::Reader::passed`]): the next looks from there on.
    pub passed: Mutex<Option<String>>,
    /// The last holds until then by the clock ([`crate::Reader::holds_until`]).
    pub until: Mutex<Option<Timestamp>>,
}

/// Whether it was asked over what the permission of a route is held: said by whatever asks it, looked at before anything is
/// committed or answered.
#[derive(Clone, Debug, Default)]
pub struct Weighed(Arc<AtomicBool>);

impl Weighed {
    pub(crate) fn say(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Refuses where it never was, unless he holds it over everything: else a role in one place would do in all.
    pub fn check(&self, caller: &Caller, action: &Action) -> Result<()> {
        let Access::Needs(permission) = action.access else {
            return Ok(());
        };
        if self.0.load(Ordering::Acquire) || caller.reach(permission).everything {
            return Ok(());
        }
        tracing::error!(
            action = %action.name,
            permission = permission.name,
            "never asked over what the permission is held: refused; use require, or a rule with may"
        );
        Err(Refusal::not_allowed("out_of_scope", permission.name).into())
    }
}

/// What `If-Match` said: the version of the record at the address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IfMatch {
    pub ids: Vec<uuid::Uuid>,
    pub version: i64,
}

impl Action {
    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            access: Access::SignedIn,
            audited: true,
            outcome: Outcome::Done,
            if_match: None,
            tried: false,
            weighed: None,
            owed: false,
            asks: None,
            live: None,
            until: None,
        }
    }

    /// The transaction it is done in, which ends when nobody waits for it any more.
    pub(crate) fn within(&self, db: roka_database::Tx) -> Result<roka_database::Tx> {
        let Some(until) = self.until else {
            return Ok(db);
        };
        match until.checked_duration_since(Instant::now()) {
            Some(left) => Ok(db.no_longer_than(left + LEFT_TO_SAY_SO)),
            None => Err(Refusal::new(503, "took_too_long").into()),
        }
    }
}

/// Whoever is asked for something says himself that the time is over: what the database says of it comes a little after.
const LEFT_TO_SAY_SO: Duration = Duration::from_millis(100);

/// How something went that may have been done before.
#[derive(Debug)]
pub struct Done<O> {
    pub answer: O,
    /// Nothing was done now: it is the answer to the same request from before.
    pub replayed: bool,
}

/// The way out of the work when the same request was answered before.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("answered before")]
pub(crate) struct Answered;

impl Context {
    /// Does something in one transaction. It may be done more than once, where another transaction was in its way; only the last
    /// counts.
    pub async fn transaction<O, F, Fut>(
        &self,
        caller: &Caller,
        action: &Action,
        work: F,
    ) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        match self.repeated(caller, action, None, work).await {
            Ok(done) => Ok(done.answer),
            Err(error) => {
                if !action.tried {
                    self.record_error(caller, &action.name, true, &error).await;
                }
                Err(error.noted())
            }
        }
    }

    /// The same for a request that can come again: it gets the same answer, also when that was a refusal.
    pub async fn once<O, F, Fut>(
        &self,
        caller: &Caller,
        action: &Action,
        once: &Once,
        work: F,
    ) -> Result<Done<O>>
    where
        O: Serialize + DeserializeOwned,
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let keep = Keep {
            once,
            to: |answer| Ok(serde_json::to_value(answer)?),
            from: |kept| Ok(serde_json::from_value(kept)?),
        };
        match self.repeated(caller, action, Some(&keep), work).await {
            Ok(done) => Ok(done),
            Err(error) => {
                self.record_error(caller, &action.name, true, &error).await;
                Err(error.noted())
            }
        }
    }

    async fn repeated<O, F, Fut>(
        &self,
        caller: &Caller,
        action: &Action,
        keep: Option<&Keep<'_, O>>,
        work: F,
    ) -> Result<Done<O>>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        // Three times at most in all: the first, and twice again.
        let mut again = 2;
        let (mut rounds, mut looks) = (0, 0);
        let mut as_they_are = Vec::new();
        loop {
            let tried = self.attempt(caller, action, keep, &as_they_are, &work);
            let error = match tried.await {
                Err(error) => error,
                done => return done,
            };
            // Something is to be done first of a record it came for; all it had locked is free again meanwhile.
            if let Some(first) = error.first().filter(|first| first.found) {
                looks += 1;
                if !self.settle_found(first).await? || looks == owing::ROUNDS {
                    as_they_are.push(first.kind);
                }
            } else if let Some(first) = error.first() {
                if rounds == owing::ROUNDS {
                    return Err(owing::come_again(caller, first));
                }
                rounds += 1;
                self.settle(caller, first).await?;
            } else if error.collided() && again > 0 {
                again -= 1;
            } else {
                return Err(error);
            }
        }
    }

    async fn attempt<O, F, Fut>(
        &self,
        caller: &Caller,
        action: &Action,
        keep: Option<&Keep<'_, O>>,
        as_they_are: &[&'static str],
        work: &F,
    ) -> Result<Done<O>>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let once = keep.map(|k| k.once.clone());
        let tx = Tx::begin(self, caller.clone(), action.clone(), once).await?;
        tx.finds_as_they_are(as_they_are);
        let mut result = safely(async {
            let answer = work(tx.clone()).await?;
            tx.left_nothing_open()?;
            tx.go_on().await?;
            Ok(answer)
        })
        .await;
        if keep.is_some() && !tx.is_broken() {
            // Work that asked the database nothing, or went wrong before it did: the same request may have been answered.
            if let Err(error) = tx.begun().await {
                result = Err(error);
            }
        }
        if let (Some(kept), Some(keep)) = (tx.answered(), keep) {
            return keep.given(kept);
        }
        if let Some(first) = tx.first() {
            return Err(anyhow::Error::new(first).into());
        }
        if result.is_ok() {
            if tx.is_broken() {
                result = Err(anyhow!("a statement went wrong and nothing was made of it").into());
            } else if let Some(mistake) = tx.mistake() {
                result = Err(anyhow!(mistake).into());
            } else if let Err(mistake) = tx.left_nothing_open() {
                result = Err(mistake);
            } else if let Some(mistake) = tx.never_asked_its_form() {
                result = Err(anyhow!(mistake).into());
            } else if let Err(error) = tx.check_weighed() {
                result = Err(error);
            } else if action.if_match.is_some() && !tx.if_matched() {
                // Said and never compared: he would think it was safe from what others changed meanwhile.
                result = Err(Refusal::new(400, "if_match_unchecked").into());
            }
        }
        let answer = match result {
            Ok(answer) => answer,
            Err(error) => return self.came_to_nothing(tx, keep, error).await,
        };
        let proves = match action.audited && !action.tried {
            true => tx.proves().await,
            false => Ok(Arc::default()),
        };
        let proves = match proves {
            Ok(proves) => proves,
            Err(error) => return self.came_to_nothing(tx, keep, error).await,
        };
        let (mut last, touched, topics, notes, any) = tx.take_changes();
        if action.tried {
            return match tx.undo(last).await {
                Ok(()) => Ok(Done {
                    answer,
                    replayed: false,
                }),
                Err(error) => self.came_to_nothing(tx, None, error).await,
            };
        }
        // The system looks again and again, and anybody may ask without signing in: where nothing was changed and nothing is said
        // of it, there is nothing to keep, and nobody fills the audit with it.
        let nobody = caller.account.is_none() && caller.key.is_none();
        if action.audited && (any || !nobody || action.outcome != Outcome::Done) {
            let notes = (!notes.is_empty()).then(|| Json::Object(notes));
            let mut event = Event::new(&action.name, action.outcome);
            event.detail = notes;
            let first = tx.by_first_right();
            if touched.is_empty() || action.outcome != Outcome::Done {
                let caller = caller.as_one(first.of);
                event.grants.clone_from(&first.grants);
                event.clone().write(&mut last, &caller, tx.now(), &proves);
            }
            // What was changed was, whatever it is that failed.
            event.outcome = Outcome::Done;
            // Each by whose right it was done: what is of nobody's own goes with the first.
            let mut by_whose: Vec<(_, Vec<_>)> = Vec::new();
            for one in touched {
                let whose = one.by_right.clone().unwrap_or_else(|| first.clone());
                match by_whose.iter_mut().find(|(before, _)| *before == whose) {
                    Some((_, these)) => these.push(one),
                    None => by_whose.push((whose, vec![one])),
                }
            }
            for (whose, these) in by_whose {
                let caller = caller.as_one(whose.of);
                event.grants = whose.grants;
                event
                    .clone()
                    .write_each(these, &mut last, &caller, tx.now(), &proves);
            }
        }
        if !topics.is_empty() {
            let events = self.events.clone();
            last.after(move || events.tell(topics));
        }
        if let Some(keep) = keep {
            let kept = Kept::Answer((keep.to)(&answer)?);
            keep.once.keep(&mut last, &kept, tx.now())?;
        }
        match tx.finish(last).await {
            Ok(()) => Ok(Done {
                answer,
                replayed: false,
            }),
            Err(error) => self.came_to_nothing(tx, keep, error).await,
        }
    }

    /// Undoes it; of a request that may come again, the refusal is kept. What has to be looked up once more is on another
    /// connection, so its own is given back first: with all of them taken, everybody would wait for one more.
    async fn came_to_nothing<O>(
        &self,
        tx: Tx,
        keep: Option<&Keep<'_, O>>,
        error: Error,
    ) -> Result<Done<O>> {
        let no = match (error.as_refusal(), &error) {
            (Some(no), _) => no,
            (None, Error::Refused(no)) => (**no).clone(),
            (None, Error::Failed(_)) => {
                drop(tx);
                // What was sent with the first statement may have been answered before, and the statement failed because of it.
                if let (Some(keep), false) = (keep, error.collided())
                    && let Some(kept) = self.kept(keep.once).await?
                {
                    return keep.given(kept);
                }
                return Err(error);
            }
        };
        let Some(keep) = keep.filter(|_| !no.passes) else {
            return Err(no.into());
        };
        if tx.is_broken() {
            drop(tx);
            return match self.kept(keep.once).await? {
                Some(kept) => keep.given(kept),
                None => Err(no.into()),
            };
        }
        let mut last = Batch::default();
        last.say("ROLLBACK TO SAVEPOINT work");
        keep.once
            .keep(&mut last, &Kept::Refusal(no.clone()), tx.now())?;
        if let Err(error) = tx.finish(last).await {
            tracing::warn!(%error, "a refusal is not kept for the same request");
        }
        Err(no.into())
    }

    async fn kept(&self, once: &Once) -> Result<Option<Kept>> {
        let mut look = Batch::default();
        once.look(&mut look);
        let db = self.write.get().await?;
        let got = look.alone(&db).await?.pop();
        once.before(got.unwrap_or(Got::Changed(0)))
    }
}

struct Keep<'a, O> {
    once: &'a Once,
    to: fn(&O) -> Result<Json>,
    from: fn(Json) -> Result<O>,
}

impl<O> Keep<'_, O> {
    fn given(&self, kept: Kept) -> Result<Done<O>> {
        match kept {
            Kept::Answer(answer) => Ok(Done {
                answer: (self.from)(answer)?,
                replayed: true,
            }),
            Kept::Refusal(no) => Err(Refusal {
                replayed: true,
                ..no
            }
            .into()),
        }
    }
}

/// A panic is an error like any other.
pub(crate) async fn safely<O>(work: impl Future<Output = Result<O>>) -> Result<O> {
    AssertUnwindSafe(work)
        .catch_unwind()
        .await
        .unwrap_or_else(|panic: Box<dyn Any + Send>| {
            let said = panic.downcast_ref::<String>().cloned();
            let said = said.or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()));
            Err(anyhow!("panic: {}", said.unwrap_or_default()).into())
        })
}
