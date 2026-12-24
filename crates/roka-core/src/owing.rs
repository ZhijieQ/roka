//! What has to be done to a record before anybody else changes it: something that was to happen to it at a moment gone by. Whoever
//! comes to lock it finds it as it is with that done. What such a thing is, whoever brings it knows (deadlines, of the tasks).

use futures_util::future::BoxFuture;
use jiff::Timestamp;
use roka_database::Param;
use uuid::Uuid;

use crate::{Caller, Context, Error, Reader, Refusal, Result};

/// Who knows what is owed of records, and does it.
pub trait Owed: Send + Sync {
    /// Whether anything ever is of records of this kind: of the others nothing is asked.
    fn is_kept_of(&self, kind: &str) -> bool;
    /// Whether something is of one of these by now, as this transaction sees them.
    fn is_owed<'a>(
        &'a self,
        db: &'a Reader,
        kind: &'static str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<bool>>;
    /// What asks which of these, or of all of this kind, have something due by a moment, in SQL that gives a few of their ids, those that
    /// wait longest; or the ids of what they hang on. None where nothing ever is of this kind.
    fn due_of(
        &self,
        kind: &str,
        now: Timestamp,
        ids: Option<Vec<Uuid>>,
    ) -> Option<(String, Vec<Param>)>;
    /// Does it, all of it in its order, each in a transaction of its own that is itself what was owed
    /// ([`crate::Action::owed`]).
    fn settle<'a>(
        &'a self,
        cx: &'a Context,
        kind: &'static str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<()>>;
}

/// The one a system has, among what it shares.
pub struct Owing(pub Box<dyn Owed>);

/// So often it is looked whether more is owed: of the records locked after the first, or of what came due since.
pub(crate) const ROUNDS: usize = 8;

/// The way out of the work when a record it locked has something to be done first: it is done again after that.
#[derive(Clone, Debug, thiserror::Error)]
#[error("something of a {kind} is to be done first")]
pub(crate) struct First {
    pub kind: &'static str,
    pub ids: Vec<Uuid>,
    /// They were only looked for, and not locked: what of them cannot be done now is found as it is.
    pub found: bool,
}

impl Context {
    /// Does what is due of what a transaction looked for: whether all of it was done.
    pub(crate) async fn settle_found(&self, first: &First) -> Result<bool> {
        let owing = self.shared::<Owing>()?;
        let mut all = true;
        for id in &first.ids {
            // Each by itself: one that comes to nothing keeps none of the others back.
            if let Err(error) = owing.0.settle(self, first.kind, &[*id]).await {
                tracing::warn!(%error, kind = first.kind, "what is due of one that was looked for came to nothing");
                all = false;
            }
        }
        Ok(all)
    }

    /// Does what is owed of what a transaction came to lock. What cannot be done now is tried again by itself: until then a person is
    /// told to come again, and the system does so by itself.
    pub(crate) async fn settle(&self, caller: &Caller, first: &First) -> Result<()> {
        let owing = self.shared::<Owing>()?;
        let settled = owing.0.settle(self, first.kind, &first.ids).await;
        settled.map_err(|error| {
            tracing::warn!(%error, kind = first.kind, "what is to be done first came to nothing");
            come_again(caller, first)
        })
    }
}

/// What who cannot wait for it is told.
pub(crate) fn come_again(caller: &Caller, first: &First) -> Error {
    if caller.is_system() {
        // No refusal: a task that is refused is not tried again.
        return anyhow::Error::new(first.clone()).into();
    }
    let after = std::time::Duration::from_secs(10);
    Refusal::conflict("due_first").again_in(after).into()
}
