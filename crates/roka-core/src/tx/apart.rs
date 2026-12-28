//! A part of a transaction that is undone alone where it is refused.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use roka_database::Batch;
use serde_json::{Map, Value as Json};
use uuid::Uuid;

use super::{Before, Locked, Open, locked, steps::Steps, touched::AllTouched, watching::Watching};
use crate::{ByRight, Refusal, Result, Topic, Tx, error::Earlier};

/// How a transaction stood before the part.
struct Stood {
    last: (usize, usize),
    before: HashMap<(&'static str, Uuid), Before>,
    created: HashSet<(&'static str, Uuid)>,
    named: HashMap<(&'static str, Uuid), Vec<Uuid>>,
    unchecked: HashMap<(&'static str, Uuid), &'static str>,
    by_right: HashMap<(&'static str, Uuid), ByRight>,
    not_his: HashMap<(&'static str, Uuid), Vec<&'static str>>,
    steps: Steps,
    takes: HashMap<(&'static str, Uuid), Locked>,
    binned: HashSet<(&'static str, Uuid)>,
    in_bin: usize,
    touched: AllTouched,
    changed: bool,
    notes: Map<String, Json>,
    matched: HashSet<Uuid>,
    numbered: usize,
    together: BTreeMap<&'static str, usize>,
    watching: Watching,
    open: Open,
    held: HashSet<(&'static str, Uuid)>,
    told: BTreeSet<Topic>,
    after: usize,
}

impl Tx {
    /// Does something that comes to nothing by itself where it is refused: what was done before it stays, and the refusal is given
    /// back. Whatever else goes wrong in it is wrong with all of the transaction.
    pub(crate) async fn apart<O>(
        &self,
        work: impl Future<Output = Result<O>>,
    ) -> Result<Result<O, Refusal>> {
        let mut begins = Batch::default();
        begins.say("SAVEPOINT apart");
        self.send_batch(begins).await?;
        let stood = self.stands();
        let error = match work.await {
            Ok(done) => {
                // Given back, or each part of hundreds would lie within all before it until the commit.
                let mut done_with = Batch::default();
                done_with.say("RELEASE SAVEPOINT apart");
                self.send_batch(done_with).await?;
                return Ok(Ok(done));
            }
            Err(error) => error,
        };
        let no = error.into_refusal()?;
        let mut back = Batch::default();
        back.say("ROLLBACK TO SAVEPOINT apart");
        back.say("RELEASE SAVEPOINT apart");
        self.send_batch(back).await?;
        self.stands_again(stood);
        Ok(Err(no))
    }

    fn stands(&self) -> Stood {
        let changes = self.changes();
        let together = changes.together.iter();
        Stood {
            last: changes.last.mark(),
            before: changes.before.clone(),
            created: changes.created.clone(),
            named: changes.named.clone(),
            unchecked: changes.unchecked.clone(),
            by_right: changes.by_right.clone(),
            not_his: changes.not_his.clone(),
            steps: changes.steps.clone(),
            takes: changes.takes.clone(),
            binned: changes.binned.clone(),
            in_bin: changes.in_bin.len(),
            touched: changes.touched.clone(),
            changed: changes.changed,
            notes: changes.notes.clone(),
            matched: changes.matched.clone(),
            numbered: changes.numbered.len(),
            together: together.map(|(name, all)| (*name, all.len())).collect(),
            watching: changes.watching.clone(),
            open: changes.open.clone(),
            held: locked(&self.reader.0.held).clone(),
            told: locked(&self.reader.0.changed).clone(),
            after: self
                .reader
                .0
                .after
                .as_ref()
                .map_or(0, |after| locked(after).len()),
        }
    }

    /// A mistake of the code found meanwhile ([`Tx::mistake`]) stays one.
    fn stands_again(&self, stood: Stood) {
        let mut changes = self.changes();
        changes.last.back_to(stood.last);
        changes.before = stood.before;
        changes.created = stood.created;
        changes.named = stood.named;
        changes.unchecked = stood.unchecked;
        changes.by_right = stood.by_right;
        changes.not_his = stood.not_his;
        changes.steps = stood.steps;
        changes.takes = stood.takes;
        changes.binned = stood.binned;
        changes.in_bin.truncate(stood.in_bin);
        changes.touched = stood.touched;
        changes.changed = stood.changed;
        changes.notes = stood.notes;
        changes.matched = stood.matched;
        changes.numbered.truncate(stood.numbered);
        changes.together.retain(|name, all| {
            let first = stood.together.get(name).copied().unwrap_or(0);
            all.only(first);
            first > 0
        });
        changes.watching = stood.watching;
        changes.open = stood.open;
        drop(changes);
        let inner = &self.reader.0;
        *locked(&inner.held) = stood.held;
        *locked(&inner.changed) = stood.told;
        if let Some(after) = &inner.after {
            locked(after).truncate(stood.after);
        }
        // What went wrong since went with it.
        inner
            .broken
            .store(false, std::sync::atomic::Ordering::Release);
        *locked(&inner.first) = None::<Earlier>;
    }
}
