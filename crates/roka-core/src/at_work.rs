use std::{future::Future, sync::Arc};

use crate::{Action, Caller, Context, Outcome, Reader, Result, Tx};

/// Something the system does by itself, in the hands of what does it: a task, or what is done by the clock. All it does stands in the
/// audit under its name, with what it follows from.
#[derive(Clone)]
pub struct AtWork {
    cx: Context,
    name: &'static str,
    cause: Arc<str>,
}

impl std::fmt::Debug for AtWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtWork")
            .field("name", &self.name)
            .field("cause", &self.cause)
            .finish_non_exhaustive()
    }
}

impl AtWork {
    pub fn new(cx: &Context, name: &'static str, cause: impl Into<Arc<str>>) -> Self {
        Self {
            cx: cx.clone(),
            name,
            cause: cause.into(),
        }
    }
    /// By which it was registered.
    pub fn name(&self) -> &'static str {
        self.name
    }
    pub fn context(&self) -> &Context {
        &self.cx
    }
    /// Something the system was given at the start, by its type.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.cx.shared()
    }

    #[doc(hidden)]
    pub fn caller(&self) -> Caller {
        Caller::system(&*self.cause)
    }

    /// Changes something in one transaction, as the system. It may be done more than once, where another transaction was in its
    /// way; only the last counts. Nothing that takes long belongs in it.
    pub async fn transaction<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let action = Action::new(self.name);
        self.cx.transaction(&self.caller(), &action, work).await
    }

    /// The same for what is kept of a try that came to nothing (how often another system gave none): in the audit it stands as
    /// failed, not as done. It is for what the program counts for itself: a record changed in it was changed, and has that in its
    /// history.
    pub async fn in_vain<O, F, Fut>(&self, work: F) -> Result<O>
    where
        F: Fn(Tx) -> Fut,
        Fut: Future<Output = Result<O>>,
    {
        let mut action = Action::new(self.name);
        action.outcome = Outcome::Failed;
        self.cx.transaction(&self.caller(), &action, work).await
    }

    /// Looks, as the system. Nothing that takes long belongs between two questions: it holds a connection.
    pub async fn read(&self) -> Result<Reader> {
        Reader::begin(&self.cx, self.caller(), Action::new(self.name)).await
    }

    /// Looks for a report or an export, as the system: on the copy that follows the database where it is near enough, else on the
    /// database itself ([`Reader::for_reports`]).
    pub async fn report(&self) -> Result<Reader> {
        Reader::for_reports(&self.cx, self.caller(), Action::new(self.name)).await
    }
}
