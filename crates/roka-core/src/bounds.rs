//! That a system as a whole may only be looked at for a time, or has modules that are closed: whoever puts it together says when, and
//! each request, what is done by the clock and what pages show go by it.

use std::{collections::BTreeSet, sync::Arc};

use futures_util::future::BoxFuture;

use uuid::Uuid;

use crate::{Caller, Context, Memory, Reader, Refusal, Result};

/// What holds just now. Nothing said: all of it may be used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Within {
    /// Everything can be looked at, and nothing altered but by what says it goes on ([`crate::Round::always`], and the same of a route).
    pub only_looked_at: bool,
    /// The modules nobody comes into, not even to look, by their names.
    pub closed: BTreeSet<String>,
}

impl Within {
    /// Whether something of this module may be done. `goes_on`: it alters nothing, or it says that it is always done.
    pub fn lets(&self, module: &str, goes_on: bool) -> Result<()> {
        if self.closed.contains(module) {
            return Err(Refusal::not_allowed("not_opened", "").into());
        }
        if self.only_looked_at && !goes_on {
            return Err(Refusal::not_allowed("nothing_new", "").into());
        }
        Ok(())
    }
}

/// Who knows it. It is asked with every request, so it answers from memory: with what it found under the mark that `by` says, or it
/// looks anew.
pub trait Bounds: Send + Sync {
    fn now<'a>(&'a self, cx: &'a Context, by: GoesBy<'a>) -> BoxFuture<'a, Result<Arc<Within>>>;
}

/// Whoever wants to know what holds, for the mark he goes by.
#[derive(Clone, Copy)]
pub struct GoesBy<'a>(Who<'a>);

#[derive(Clone, Copy)]
enum Who<'a> {
    Caller(&'a Context, &'a Caller),
    Reader(&'a Reader),
    System(&'a Context),
}

impl GoesBy<'_> {
    /// The mark of the bounds, which becomes another with what is told as [`BOUNDS_CHANGED`].
    pub async fn mark(&self) -> Result<Uuid> {
        let marks = match self.0 {
            Who::Reader(db) => return db.mark_of(Memory::Bounds).await,
            Who::System(cx) => cx.marks().await?,
            Who::Caller(cx, caller) => match &caller.seen {
                None => cx.marks().await?,
                Some(seen) => match seen.marks() {
                    Some(marks) => marks,
                    None => {
                        let marks = cx.marks().await?;
                        seen.are(marks);
                        marks
                    }
                },
            },
        };
        Ok(marks.of(Memory::Bounds))
    }
}

/// The one a system has, among what it shares: `app.share(BoundedBy(Box::new(…)))`. A system that shares none has no bounds.
pub struct BoundedBy(pub Box<dyn Bounds>);

/// What is told as it has become another, by whoever knows it: `tx.changed(Topic::new(BOUNDS_CHANGED))`. It counts from the next
/// request on, in every instance.
pub const BOUNDS_CHANGED: &str = "bounds";

impl Context {
    /// What holds now for the system as a whole.
    pub async fn within(&self) -> Result<Arc<Within>> {
        self.within_by(Who::System(self)).await
    }
    /// The same for a request of his.
    pub async fn within_for(&self, caller: &Caller) -> Result<Arc<Within>> {
        self.within_by(Who::Caller(self, caller)).await
    }
    async fn within_by(&self, who: Who<'_>) -> Result<Arc<Within>> {
        match self.shared::<BoundedBy>() {
            Ok(bounds) => bounds.0.now(self, GoesBy(who)).await,
            Err(_) => Ok(Arc::default()),
        }
    }
}

impl Reader {
    /// What holds for the system as a whole, as this sees it.
    pub async fn within(&self) -> Result<Arc<Within>> {
        self.context().within_by(Who::Reader(self)).await
    }
}
