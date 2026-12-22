//! What is kept only for a while: once old enough, it goes, and with it what points to it by its kind and id. That it went is in
//! the audit.

use jiff::Timestamp;
use uuid::Uuid;

use crate::{Action, Caller, Column, Context, Params, Reader, Resource, Result, Rule, Setting};

/// How many go in one transaction: what else is done to them waits no longer than these take.
const TOGETHER: i64 = 200;

/// Deletes all of a kind that the rule lets go and that are older than the setting says, however many. What another record
/// still points to stays until that one has gone, and holds up none of the others.
pub async fn let_old_go<T: Resource>(
    cx: Context,
    column: Column<T, Timestamp>,
    days: &'static Setting<Option<i64>>,
    may_go: fn() -> Rule<T>,
) -> Result<()> {
    let caller = Caller::system(format!("keep {}", T::NAME));
    let begin = || {
        let action = Action::new(format!("{}.expire", T::NAME));
        Reader::begin(&cx, caller.clone(), action)
    };
    let Some(days) = begin().await?.setting(days, None).await? else {
        return Ok(());
    };
    let old = Old {
        cx: &cx,
        caller: &caller,
        column: column.name,
        before: cx.now() - jiff::SignedDuration::from_hours(days.max(0).saturating_mul(24)),
        may_go,
    };
    let mut after = None;
    loop {
        // Each page in a transaction of its own: one over all of them would hold up the cleaning of every table.
        let page = old.page(&begin().await?, after).await?;
        let Some(last) = page.last() else {
            return Ok(());
        };
        after = Some((last.at, last.id));
        let ids: Vec<Uuid> = page.iter().map(|one| one.id).collect();
        if old.go(&ids).await.is_ok() {
            continue;
        }
        // Not all of them can go: each by itself, so that those that can do.
        for id in ids {
            match old.go(&[id]).await {
                Ok(()) => {}
                // Something still points to it: it waits for that to go.
                Err(error)
                    if error
                        .refusal()
                        .is_some_and(|no| no.code == "reference_unknown") => {}
                Err(error) => {
                    tracing::error!(%error, kind = T::NAME, %id, "what was kept long enough did not go")
                }
            }
        }
    }
}

/// Those of one kind that are old enough, now.
struct Old<'a, T> {
    cx: &'a Context,
    caller: &'a Caller,
    column: &'static str,
    before: Timestamp,
    may_go: fn() -> Rule<T>,
}

impl<T: Resource> Old<'_, T> {
    /// The first of them after one.
    async fn page(&self, db: &Reader, after: Option<(Timestamp, Uuid)>) -> Result<Vec<One>> {
        let mut params = Params::default();
        let (column, before) = (self.column, params.add(self.before));
        let rule = db.rule(&(self.may_go)(), "", &mut params);
        let after = after.map(|(at, id)| {
            let (at, id) = (params.add(at), params.add(id));
            format!(" AND ({column}, id) > ({at}, {id})")
        });
        let sql = format!(
            "SELECT id, {column} AS at FROM {} WHERE {column} < {before} AND {rule}{} ORDER BY {column}, id LIMIT {TOGETHER}",
            T::TABLE,
            after.unwrap_or_default()
        );
        let with: Vec<_> = params.refs().collect();
        db.all_of(&sql, &with).await
    }

    async fn go(&self, ids: &[Uuid]) -> Result<()> {
        let action = Action::new(format!("{}.expire", T::NAME));
        let work = |tx: crate::Tx| async move {
            let may_go = (self.may_go)();
            tx.expire(ids, self.column, self.before, &may_go).await
        };
        self.cx.transaction(self.caller, &action, work).await
    }
}

#[derive(crate::Record)]
struct One {
    id: Uuid,
    at: Timestamp,
}
