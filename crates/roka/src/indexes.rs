//! The indexes the rules and the lists of a system cannot do without: looked for when it starts. While there are few records
//! nobody notices that one is missing; later every request reads the whole table.

use std::collections::BTreeSet;

use anyhow::ensure;
use roka_core::Needs;
use roka_database::Connection;

/// An index something needs, and what does.
#[derive(Clone)]
pub(crate) struct Wanted {
    pub table: &'static str,
    pub needs: Needs,
    pub whose: String,
}

/// Which of these tables have no index that begins with the column beside them. Only one of every row that the database may use
/// counts: not one with a WHERE, nor one left invalid by a build that failed.
const MISSING: &str = "SELECT nth FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS wanted(name, col, nth)
  WHERE NOT EXISTS (SELECT FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[0]
    WHERE i.indrelid = to_regclass(name) AND a.attname = col AND i.indisvalid AND i.indpred IS NULL)";

/// Refuses to start while one of them is missing, and says which.
pub(crate) async fn there(db: &Connection, wanted: Vec<Wanted>) -> anyhow::Result<()> {
    let (mut tables, mut columns, mut whose) = (Vec::new(), Vec::new(), Vec::new());
    let mut missing = BTreeSet::new();
    for one in wanted {
        match one.needs {
            Needs::Column(column) => {
                tables.push(one.table);
                columns.push(column);
                whose.push(one.whose);
            }
            Needs::Pairs(expression) => {
                if !searched_by_index(db, one.table, &expression).await? {
                    missing.insert(format!(
                        "{} USING gin ({expression}) ({})",
                        one.table, one.whose
                    ));
                }
            }
        }
    }
    for row in db.query(MISSING, &[&tables, &columns]).await? {
        let nth = usize::try_from(row.try_get::<_, i64>(0)? - 1)?;
        missing.insert(format!("{}.{} ({})", tables[nth], columns[nth], whose[nth]));
    }
    let missing: Vec<_> = missing.into_iter().collect();
    ensure!(
        missing.is_empty(),
        "rows are looked up or put in order by what no index begins with: {}; add one in a migration",
        missing.join(", ")
    );
    Ok(())
}

/// Whether the pairs of letters are in an index. The database writes an expression in its own way: it is asked how it would look
/// for them if it could read neither the whole table nor the whole of another index, which it would rather do while there are few
/// rows: what is left is to look them up, and that only an index of the pairs can.
async fn searched_by_index(db: &Connection, table: &str, expression: &str) -> anyhow::Result<bool> {
    db.batch_execute(
        "BEGIN; SET LOCAL enable_seqscan = off; SET LOCAL enable_indexscan = off; SET LOCAL enable_indexonlyscan = off",
    )
    .await?;
    let plan = db
        .query(
            &format!("EXPLAIN (COSTS OFF) SELECT FROM {table} WHERE {expression} @> ARRAY['ab']"),
            &[],
        )
        .await;
    db.batch_execute("ROLLBACK").await?;
    let mut lines = plan?.into_iter().map(|line| line.get::<_, String>(0));
    Ok(lines.any(|line| line.contains("Index Cond")))
}
