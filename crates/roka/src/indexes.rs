use std::collections::BTreeSet;

use roka_core::{Action, Caller, Context, Needs, Reader, Result};
use roka_database::Connection;

#[derive(Clone)]
pub(crate) struct Wanted {
    pub table: &'static str,
    pub needs: Needs,
    pub whose: String,
}

macro_rules! goes_by {
    ($at:literal) => {
        concat!(
            "coalesce(a.attname::text, substring(pg_get_indexdef(i.indexrelid, ",
            $at,
            ", true) FROM '^roka\\.serial\\((.*)\\)$'), '')"
        )
    };
}
pub(crate) use goes_by;

const MISSING: &str = concat!(
    "SELECT nth FROM unnest($1::text[], $2::text[], $3::boolean[]) WITH ORDINALITY AS wanted(name, col, found, nth)
  WHERE NOT EXISTS (SELECT FROM pg_index i LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[0]
    WHERE i.indrelid = to_regclass(name) AND ",
    goes_by!("1"),
    " = col AND i.indisvalid AND (i.indpred IS NULL
      OR found AND pg_get_expr(i.indpred, i.indrelid) = format('(%I IS NOT NULL)', coalesce(substring(col FROM '^roka\\.serial\\((.*)\\)$'), col))))"
);

const AS_WRITTEN: &str = "SELECT nth, i.indexrelid::regclass::text
  FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS serial(name, col, nth) JOIN pg_index i ON i.indrelid = to_regclass(name)
  JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attname = col AND a.attnum = ANY (i.indkey[0:i.indnkeyatts - 1]) ORDER BY 1, 2";

const ORDERS: &str = concat!(
    "SELECT nth, ARRAY(SELECT ",
    goes_by!("at + 1"),
    " FROM generate_series(0, i.indnkeyatts - 1) AS at
      LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[at] ORDER BY at),
    ARRAY(SELECT i.indoption[at] & 1 = 1 FROM generate_series(0, i.indnkeyatts - 1) AS at ORDER BY at)
  FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS wanted(name, there, nth) JOIN pg_index i ON i.indrelid = to_regclass(name)
  JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_am m ON m.oid = c.relam AND m.amname = 'btree'
  WHERE i.indisvalid AND pg_get_expr(i.indpred, i.indrelid) IS NOT DISTINCT FROM '(' || quote_ident(there) || ' IS NOT NULL)'
    AND NOT EXISTS (SELECT FROM generate_series(0, i.indnkeyatts - 1) AS at WHERE i.indoption[at] NOT IN (0, 3))"
);

pub(crate) type Serials = BTreeSet<(&'static str, String)>;

pub(crate) fn as_indexed(serials: &Serials, table: &'static str, column: &str) -> String {
    if serials.contains(&(table, column.to_owned())) {
        format!("roka.serial({column})")
    } else {
        column.to_owned()
    }
}

pub(crate) async fn missing(
    db: &Connection,
    mut wanted: Vec<Wanted>,
    serials: &Serials,
) -> anyhow::Result<Vec<String>> {
    let (mut tables, mut columns, mut found, mut whose) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut orders: Vec<(&'static str, Vec<(String, bool)>, String)> = Vec::new();
    let mut missing = BTreeSet::new();
    while let Some(one) = wanted.pop() {
        match one.needs {
            Needs::Column(column) => {
                tables.push(one.table);
                columns.push(column);
                found.push(true);
                whose.push(one.whose);
            }
            Needs::Order(each) if each.len() == 1 => {
                tables.push(one.table);
                columns.push(each[0].0.clone());
                found.push(false);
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
                let there = ordered(db, &[(one.table, None)]).await?;
                let mut its = there.iter().map(|(_, index)| index);
                if !its.any(|index| goes_on(index, &held, &by)) && !finds_any(db, &found).await? {
                    missing.insert(format!(
                        "{} ({}, {}) ({}, for {what})",
                        one.table,
                        held.join(", "),
                        in_order(&indexed(serials, one.table, &by)),
                        one.whose
                    ));
                }
            }
            Needs::There { there, by, or, .. } => {
                let of: Vec<_> = there.iter().map(|its| (one.table, Some(*its))).collect();
                let rows = ordered(db, &of).await?;
                if !rows.iter().any(|(_, index)| serves(index, &by)) {
                    wanted.extend(or.into_iter().map(|needs| Wanted {
                        table: one.table,
                        needs,
                        whose: one.whose.clone(),
                    }));
                }
            }
            Needs::Mostly(_) => {}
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
    for row in db.query(MISSING, &[&tables, &columns, &found]).await? {
        let nth = usize::try_from(row.try_get::<_, i64>(0)? - 1)?;
        let (table, column) = (tables[nth], &columns[nth]);
        let by = match as_indexed(serials, table, column) {
            by if by == *column => format!(".{by}"),
            by => format!(" ({by})"),
        };
        missing.insert(format!("{table}{by} ({})", whose[nth]));
    }
    let named: Vec<_> = orders.iter().map(|(table, ..)| (*table, None)).collect();
    let there = ordered(db, &named).await?;
    for (nth, (table, each, whose)) in orders.iter().enumerate() {
        let mut its = there.iter().filter(|(of, _)| *of == nth);
        if !its.any(|(_, index)| serves(index, each)) {
            missing.insert(format!(
                "{table} ({}) ({whose})",
                in_order(&indexed(serials, table, each))
            ));
        }
    }
    let told =
        |one| format!("rows are looked up or put in order by what no index begins with: {one}");
    let mut missing: Vec<_> = missing.into_iter().map(told).collect();
    let (of, by): (Vec<_>, Vec<_>) = serials.iter().map(|(t, c)| (*t, c.as_str())).unzip();
    for row in db.query(AS_WRITTEN, &[&of, &by]).await? {
        let nth = usize::try_from(row.try_get::<_, i64>(0)? - 1)?;
        missing.push(format!(
            "the index {} goes by how {}.{by} was written, so that f-1 and F-1 are two to it: make it one of roka.serial({by})",
            row.try_get::<_, String>(1)?,
            of[nth],
            by = by[nth],
        ));
    }
    Ok(missing)
}

pub(crate) async fn few(cx: &Context, wanted: &[Wanted]) -> Result<Vec<String>> {
    let mut most = Vec::new();
    for one in wanted {
        if let Needs::Mostly(its) = &one.needs {
            most.push((its, one));
        }
    }
    if most.is_empty() {
        return Ok(Vec::new());
    }
    let action = Action::new("indexes");
    let db = Reader::begin(cx, Caller::system("indexes"), action).await?;
    let mut few = Vec::new();
    for (most, one) in most {
        let said = most.is_few(&db, one.table).await?;
        few.extend(said.map(|said| format!("{} ({})", said, one.whose)));
    }
    Ok(few)
}

pub(crate) fn indexed(
    serials: &Serials,
    table: &'static str,
    each: &[(String, bool)],
) -> Vec<(String, bool)> {
    let each = each.iter();
    each.map(|(column, down)| (as_indexed(serials, table, column), *down))
        .collect()
}

async fn finds_any(db: &Connection, any: &[(&str, &str)]) -> anyhow::Result<bool> {
    let (of, by): (Vec<_>, Vec<_>) = any.iter().copied().unzip();
    let found = vec![false; any.len()];
    Ok(db.query(MISSING, &[&of, &by, &found]).await?.len() < any.len())
}

type Index = Vec<(String, bool)>;

async fn ordered(
    db: &Connection,
    of: &[(&str, Option<&str>)],
) -> anyhow::Result<Vec<(usize, Index)>> {
    let (tables, columns): (Vec<_>, Vec<_>) = of.iter().copied().unzip();
    let mut there = Vec::new();
    for row in db.query(ORDERS, &[&tables, &columns]).await? {
        let (columns, down): (Vec<String>, Vec<bool>) = (row.try_get(1)?, row.try_get(2)?);
        let nth = usize::try_from(row.try_get::<_, i64>(0)? - 1)?;
        there.push((nth, columns.into_iter().zip(down).collect()));
    }
    Ok(there)
}

fn goes_on(index: &[(String, bool)], held: &[&str], each: &[(String, bool)]) -> bool {
    let begins = index
        .iter()
        .take_while(|(column, _)| held.contains(&column.as_str()));
    let begins = begins.count();
    begins > 0 && serves(&index[begins..], each)
}

fn serves(index: &[(String, bool)], each: &[(String, bool)]) -> bool {
    let goes = |other_way: bool| {
        let same = |(there, wanted): (&(String, bool), &(String, bool))| {
            there.0 == wanted.0 && (there.1 != other_way) == wanted.1
        };
        index.len() >= each.len() && index.iter().zip(each).all(same)
    };
    goes(false) || goes(true)
}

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
