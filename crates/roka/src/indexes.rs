//! The indexes the rules and the lists of a system cannot do without: looked for when it starts. While there are few records
//! nobody notices that one is missing; later every request reads the whole table.

use std::collections::BTreeSet;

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

/// The indexes of these tables, column by column, each with whether it goes from the largest on; not those where what is empty
/// stands at the other end than usual, which give no order a list has.
const ORDERS: &str = "SELECT nth, ARRAY(SELECT coalesce(a.attname::text, '') FROM generate_series(0, i.indnkeyatts - 1) AS at
      LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[at] ORDER BY at),
    ARRAY(SELECT i.indoption[at] & 1 = 1 FROM generate_series(0, i.indnkeyatts - 1) AS at ORDER BY at)
  FROM unnest($1::text[]) WITH ORDINALITY AS wanted(name, nth) JOIN pg_index i ON i.indrelid = to_regclass(name)
  JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_am m ON m.oid = c.relam AND m.amname = 'btree'
  WHERE i.indisvalid AND i.indpred IS NULL
    AND NOT EXISTS (SELECT FROM generate_series(0, i.indnkeyatts - 1) AS at WHERE i.indoption[at] NOT IN (0, 3))";

/// Which of them are missing.
pub(crate) async fn missing(db: &Connection, wanted: Vec<Wanted>) -> anyhow::Result<Vec<String>> {
    let (mut tables, mut columns, mut whose) = (Vec::new(), Vec::new(), Vec::new());
    let mut orders: Vec<(&'static str, Vec<(String, bool)>, String)> = Vec::new();
    let mut missing = BTreeSet::new();
    for one in wanted {
        match one.needs {
            Needs::Column(column) => {
                tables.push(one.table);
                columns.push(column);
                whose.push(one.whose);
            }
            // One column goes both ways.
            Needs::Order(each) if each.len() == 1 => {
                tables.push(one.table);
                columns.push(each[0].0.clone());
                whose.push(one.whose);
            }
            Needs::Order(each) => orders.push((one.table, each, one.whose)),
            Needs::OneOf(what, any) => {
                if !finds_any(db, &any).await? {
                    let any: Vec<_> = any
                        .iter()
                        .map(|(table, by)| format!("{table}.{by}"))
                        .collect();
                    missing.insert(format!(
                        "one of {} ({}, for {what})",
                        any.join(", "),
                        one.whose
                    ));
                }
            }
            Needs::Held {
                what,
                held,
                by,
                found,
            } => {
                let there = ordered(db, &[one.table]).await?;
                let mut its = there.iter().map(|(_, index)| index);
                if !its.any(|index| goes_on(index, &held, &by)) && !finds_any(db, &found).await? {
                    missing.insert(format!(
                        "{} ({}, {}) ({}, for {what})",
                        one.table,
                        held.join(", "),
                        in_order(&by),
                        one.whose
                    ));
                }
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
    let named: Vec<&str> = orders.iter().map(|(table, ..)| *table).collect();
    let there = ordered(db, &named).await?;
    for (nth, (table, each, whose)) in orders.iter().enumerate() {
        let mut its = there.iter().filter(|(of, _)| *of == nth);
        if !its.any(|(_, index)| serves(index, each)) {
            missing.insert(format!("{table} ({}) ({whose})", in_order(each)));
        }
    }
    let told =
        |one| format!("rows are looked up or put in order by what no index begins with: {one}");
    Ok(missing.into_iter().map(told).collect())
}

/// Whether any of these columns of these tables begins an index.
async fn finds_any(db: &Connection, any: &[(&str, &str)]) -> anyhow::Result<bool> {
    let (of, by): (Vec<_>, Vec<_>) = any.iter().copied().unzip();
    Ok(db.query(MISSING, &[&of, &by]).await?.len() < any.len())
}

/// The columns of an index, each with whether it goes from the largest on.
type Index = Vec<(String, bool)>;

/// The indexes of these tables that put something in order, each with which of the tables it is of.
async fn ordered(db: &Connection, tables: &[&str]) -> anyhow::Result<Vec<(usize, Index)>> {
    let mut there = Vec::new();
    for row in db.query(ORDERS, &[&tables]).await? {
        let (columns, down): (Vec<String>, Vec<bool>) = (row.try_get(1)?, row.try_get(2)?);
        let nth = usize::try_from(row.try_get::<_, i64>(0)? - 1)?;
        there.push((nth, columns.into_iter().zip(down).collect()));
    }
    Ok(there)
}

/// Whether an index begins with one or more of the columns that are held to a value, and goes on in this order.
fn goes_on(index: &[(String, bool)], held: &[&str], each: &[(String, bool)]) -> bool {
    let begins = index
        .iter()
        .take_while(|(column, _)| held.contains(&column.as_str()));
    let begins = begins.count();
    begins > 0 && serves(&index[begins..], each)
}

/// Whether an index gives this order, read from its beginning or from its end.
fn serves(index: &[(String, bool)], each: &[(String, bool)]) -> bool {
    let goes = |other_way: bool| {
        let same = |(there, wanted): (&(String, bool), &(String, bool))| {
            there.0 == wanted.0 && (there.1 != other_way) == wanted.1
        };
        index.len() >= each.len() && index.iter().zip(each).all(same)
    };
    goes(false) || goes(true)
}

/// The columns as an index is made of them, with the id the way the last goes.
pub(crate) fn in_order(each: &[(String, bool)]) -> String {
    let way = |down: bool| if down { " DESC" } else { "" };
    let mut all: Vec<_> = each
        .iter()
        .map(|(column, down)| format!("{column}{}", way(*down)))
        .collect();
    if let Some((_, down)) = each.last().filter(|(last, _)| last != "id") {
        all.push(format!("id{}", way(*down)));
    }
    all.join(", ")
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
