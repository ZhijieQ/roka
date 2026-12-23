//! What is kept only for a while: once old enough, it goes, and with it what points to it by its kind and id. That it went is in
//! the audit.

use jiff::Timestamp;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::{
    Action, Caller, Column, Context, Moment, Params, Reader, Resource, Result, Rule, Setting,
};

/// How many go in one transaction: what else is done to them waits no longer than these take.
const TOGETHER: i64 = 200;

/// Deletes all of a kind that the rule lets go and that are older than the setting says, however many. What another record
/// still points to stays until that one has gone, and holds up none of the others.
/// One without that time stays.
pub async fn let_old_go<T: Resource, V: Moment>(
    cx: Context,
    column: Column<T, V>,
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
    // Older than time itself is nothing.
    let kept = jiff::SignedDuration::from_hours(days.max(0).saturating_mul(24));
    let Ok(before) = cx.now().checked_sub(kept) else {
        return Ok(());
    };
    let old = Old {
        cx: &cx,
        caller: &caller,
        column: column.name,
        before,
        may_go,
    };
    let (mut after, mut wrong) = (None, None);
    loop {
        // Each page in a transaction of its own: one over all of them would hold up the cleaning of every table.
        let page = old.page(&begin().await?, after).await?;
        let Some(last) = page.last() else {
            return wrong.map_or(Ok(()), Err);
        };
        after = Some((last.at, last.id));
        // Where not all of them can go they are tried in halves: those that can do in few transactions, and one that cannot is
        // found by itself.
        let mut some: Vec<Vec<Uuid>> = vec![page.iter().map(|one| one.id).collect()];
        while let Some(mut ids) = some.pop() {
            match old.go(&ids).await {
                Ok(()) => {}
                Err(error) if error.is_database_away() => return Err(error),
                Err(_) if ids.len() > 1 => {
                    let more = ids.split_off(ids.len() / 2);
                    some.extend([more, ids]);
                }
                // It waits for what still points to it to go.
                Err(error) if points_to_it(&error) => {}
                // It is told when the others are gone.
                Err(error) => wrong = wrong.or(Some(error)),
            }
        }
    }
}

fn points_to_it(error: &crate::Error) -> bool {
    error
        .refusal()
        .is_some_and(|no| no.code == "reference_unknown")
}

/// How many rows of a table go in one statement ([`clear_out`]).
const AT_ONCE: i64 = 5000;

/// Lets go of the rows of a table of one's own (no record's) that `which` says, however many: some thousand in a transaction of their
/// own, until none is left, for one statement over all of them would hold up the cleaning of every table, and where it takes longer
/// than a statement may, none of them ever go. Nothing of it is in the audit. `which` is SQL, its parameters `with`.
pub async fn clear_out(
    cx: &Context,
    table: &str,
    which: &str,
    with: &[&(dyn ToSql + Sync)],
) -> Result<()> {
    let nth = with.len() + 1;
    let sql = format!(
        "DELETE FROM {table} WHERE ctid = ANY (ARRAY(SELECT ctid FROM {table} WHERE {which} LIMIT ${nth}))"
    );
    let mut with = with.to_vec();
    with.push(&AT_ONCE);
    loop {
        let gone = {
            let db = cx.write.get().await?;
            db.execute(&sql, &with).await?
        };
        if gone < AT_ONCE.unsigned_abs() {
            return Ok(());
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
