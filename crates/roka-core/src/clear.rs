//! Clears out what is no data: codes, counts and answers whose time is over.

use tokio_postgres::types::ToSql;

use crate::{Context, Result, hot_side};

/// How many rows of a table go in one statement.
const AT_ONCE: i64 = 5000;

/// Lets go of the rows of a table of one's own (no record's) that `which` says, however many: some thousand in a transaction of their
/// own, until none is left, for one statement over all of them would hold up the cleaning of every table, and where it takes longer
/// than a statement may, none of them ever go. Nothing of it is in the audit. `which` is SQL, its parameters `with`. It is for what is
/// no data: records, and what is said of them, are kept.
pub async fn clear_out(
    cx: &Context,
    table: &str,
    which: &str,
    with: &[&(dyn ToSql + Sync)],
) -> Result<()> {
    let nth = with.len() + 1;
    let hot = hot_side(table);
    let sql = format!(
        "DELETE FROM {hot} WHERE ctid = ANY (ARRAY(SELECT ctid FROM {hot} WHERE {which} LIMIT ${nth}))"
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
