use std::collections::{BTreeSet, HashMap};

use roka_core::{Kept, Kinds, Needs};
use roka_database::Connection;

use crate::indexes::{Serials, Wanted, as_indexed, goes_by, in_order, indexed};

#[derive(Default)]
pub(crate) struct Unlike {
    /// It fails whenever such a record is written or read: the program does not start.
    pub wrong: Vec<String>,
    /// It fails with some rows, if there are such. Between two releases that is how it has to be: what may no longer be empty
    /// is made so in the table once no older program writes it empty.
    pub loose: Vec<Loose>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Loose {
    pub said: String,
    /// The table, and of its rows which they are, as SQL.
    pub of: (&'static str, String),
}

struct Table {
    name: &'static str,
    kept: Vec<Kept>,
    key: Vec<&'static str>,
    shown_only: bool,
}

fn tables(kinds: &Kinds) -> Vec<Table> {
    let whole = kinds.all().map(|kind| {
        let kept = (kind.kept)();
        Table {
            name: kind.table,
            key: if kept.iter().any(|one| one.column == "id") {
                vec!["id"]
            } else {
                Vec::new()
            },
            kept,
            shown_only: kind.shown_only,
        }
    });
    let parts = kinds.parts().map(|part| Table {
        name: part.table,
        kept: (part.kept)(),
        key: (part.key)(),
        shown_only: false,
    });
    let mut all: Vec<_> = whole.chain(parts).collect();
    all.sort_by_key(|table| (table.name, table.shown_only));
    all
}

pub(crate) fn serials(kinds: &Kinds) -> Serials {
    let all = tables(kinds).into_iter();
    all.flat_map(|table| {
        let its = table.kept.into_iter().filter(|one| one.serial);
        its.map(move |one| (table.name, one.column))
    })
    .collect()
}

const COLUMNS: &str = "SELECT nth, c.relkind IN ('r', 'p', 'f'), a.attname, a.attnotnull,
    a.atthasdef OR a.attidentity <> '' OR t.typdefault IS NOT NULL
  FROM unnest($1::text[]) WITH ORDINALITY AS wanted(name, nth) JOIN pg_class c ON c.oid = to_regclass(name)
  LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
  LEFT JOIN pg_type t ON t.oid = a.atttypid ORDER BY nth, a.attnum";

const KEYS: &str = concat!(
    "SELECT nth, ARRAY(SELECT ",
    goes_by!("at + 1"),
    " FROM generate_series(0, i.indnkeyatts - 1) AS at
      LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[at])
  FROM unnest($1::text[]) WITH ORDINALITY AS wanted(name, nth) JOIN pg_index i ON i.indrelid = to_regclass(name)
  WHERE i.indisunique AND i.indisvalid AND i.indpred IS NULL"
);

const CHECKS: &str = "SELECT nth, a.attname, format_type(a.atttypid, NULL), string_agg('(' || pg_get_expr(k.conbin, k.conrelid) || ')', ' AND ')
  FROM unnest($1::text[]) WITH ORDINALITY AS wanted(name, nth)
  JOIN pg_constraint k ON k.conrelid = to_regclass(name) AND k.contype = 'c' AND cardinality(k.conkey) = 1
  JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1] GROUP BY 1, 2, 3";

struct There {
    is_table: bool,
    columns: HashMap<String, (bool, bool)>,
    keys: Vec<Vec<String>>,
    checks: HashMap<String, (String, String)>,
}

pub(crate) async fn unlike(db: &Connection, kinds: &Kinds) -> anyhow::Result<Unlike> {
    let tables = tables(kinds);
    let there = there(db, &tables).await?;
    let mut unlike = Unlike::default();
    for (nth, table) in tables.iter().enumerate() {
        match there.get(&nth) {
            None => unlike.wrong.push(format!("{} is not there", table.name)),
            Some(there) => compare(db, table, there, &mut unlike).await?,
        }
    }
    unlike.wrong = once(unlike.wrong);
    unlike.loose = once(unlike.loose);
    Ok(unlike)
}

fn once<T: Ord>(all: Vec<T>) -> Vec<T> {
    all.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn there(db: &Connection, tables: &[Table]) -> anyhow::Result<HashMap<usize, There>> {
    let names: Vec<&str> = tables.iter().map(|table| table.name).collect();
    let mut all: HashMap<usize, There> = HashMap::new();
    for row in db.query(COLUMNS, &[&names]).await? {
        let one = all.entry(nth(&row)?).or_insert_with(|| There {
            is_table: false,
            columns: HashMap::new(),
            keys: Vec::new(),
            checks: HashMap::new(),
        });
        one.is_table = row.try_get(1)?;
        if let Some(name) = row.try_get(2)? {
            one.columns.insert(name, (row.try_get(3)?, row.try_get(4)?));
        }
    }
    for row in db.query(KEYS, &[&names]).await? {
        if let Some(one) = all.get_mut(&nth(&row)?) {
            one.keys.push(row.try_get(1)?);
        }
    }
    for row in db.query(CHECKS, &[&names]).await? {
        if let Some(one) = all.get_mut(&nth(&row)?) {
            one.checks
                .insert(row.try_get(1)?, (row.try_get(2)?, row.try_get(3)?));
        }
    }
    Ok(all)
}

fn nth(row: &tokio_postgres::Row) -> anyhow::Result<usize> {
    Ok(usize::try_from(row.try_get::<_, i64>(0)? - 1)?)
}

async fn compare(
    db: &Connection,
    table: &Table,
    there: &There,
    unlike: &mut Unlike,
) -> anyhow::Result<()> {
    let name = table.name;
    let (here, missing): (Vec<&Kept>, Vec<&Kept>) = table
        .kept
        .iter()
        .partition(|one| there.columns.contains_key(&one.column));
    for one in missing {
        let made = one.usual().unwrap_or("a type of the system's own");
        let wrong = format!("{name}.{} is not there ({made})", one.column);
        unlike.wrong.push(wrong);
    }
    let columns: Vec<_> = here.iter().map(|c| format!("\"{}\"", c.column)).collect();
    let types = db
        .prepare(&format!("SELECT {} FROM {name}", columns.join(", ")))
        .await?;
    for (one, column) in here.iter().zip(types.columns()) {
        let (at, ty) = (format!("{name}.{}", one.column), column.type_());
        if !(one.reads)(ty) || !(table.shown_only || (one.writes)(ty)) {
            let made = one.usual().unwrap_or("another");
            unlike
                .wrong
                .push(format!("{at} is {}, the field needs {made}", ty.name()));
        }
        let (filled, _) = there.columns[&one.column];
        if there.is_table && !one.optional && !filled {
            unlike.loose.push(Loose {
                said: format!("{at} may be empty, the field may not"),
                of: (name, format!("\"{}\" IS NULL", one.column)),
            });
        }
        if there.is_table && one.optional && !one.hidden && filled && !table.shown_only {
            unlike
                .wrong
                .push(format!("{at} may not be empty, the field may"));
        }
        if !one.words.is_empty()
            && let Some((ty, check)) = there.checks.get(&one.column)
        {
            words(db, one, (ty, check), (name, table.shown_only), unlike).await?;
        }
    }
    if !there.is_table || table.shown_only {
        return Ok(());
    }
    let ours = |column: &String| table.kept.iter().any(|one| one.column == *column);
    let mut left: Vec<_> = there
        .columns
        .iter()
        .filter(|(column, (filled, default))| *filled && !default && !ours(column))
        .map(|(column, _)| format!("{name}.{column} has to be filled, and no field does"))
        .collect();
    unlike.wrong.append(&mut left);
    let within = |key: &Vec<String>| key.iter().all(|c| table.key.contains(&c.as_str()));
    if !table.key.is_empty() && !there.keys.iter().any(within) {
        let key = table.key.join(", ");
        unlike.wrong.push(format!(
            "{name} lets two rows have the same ({key}): it has to be the PRIMARY KEY or UNIQUE"
        ));
    }
    Ok(())
}

async fn words(
    db: &Connection,
    one: &Kept,
    (ty, check): (&str, &str),
    (table, shown_only): (&'static str, bool),
    unlike: &mut Unlike,
) -> anyhow::Result<()> {
    let at = format!("{table}.{}", one.column);
    let others: Vec<_> = texts_in(check)
        .into_iter()
        .filter(|text| !one.words.contains(&text.as_str()))
        .collect();
    let sql = format!(
        "SELECT word, ({check}) IS NOT FALSE FROM unnest($1::text[]) AS a(word), LATERAL (SELECT word::{ty}) AS b(\"{}\")",
        one.column
    );
    let mut asked: Vec<&str> = one.words.to_vec();
    asked.extend(others.iter().map(String::as_str));
    for row in db.query(&sql, &[&asked]).await? {
        let (word, lets): (&str, bool) = (row.try_get(0)?, row.try_get(1)?);
        match (one.words.contains(&word), lets) {
            (true, false) if !shown_only => unlike
                .wrong
                .push(format!("the CHECK of {at} does not know '{word}'")),
            (false, true) => unlike.loose.push(Loose {
                said: format!("the CHECK of {at} lets in '{word}', which the code does not know"),
                of: (
                    table,
                    format!("\"{}\" = '{}'", one.column, word.replace('\'', "''")),
                ),
            }),
            _ => {}
        }
    }
    Ok(())
}

fn texts_in(sql: &str) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let mut rest = sql;
    while let Some((_, after)) = rest.split_once('\'') {
        let mut text = String::new();
        rest = after;
        while let Some((some, after)) = rest.split_once('\'') {
            text.push_str(some);
            rest = after;
            match rest.strip_prefix('\'') {
                Some(after) => {
                    text.push('\'');
                    rest = after;
                }
                None => break,
            }
        }
        all.insert(text);
    }
    all
}

pub(crate) fn draft(kinds: &Kinds, name: &str, wanted: &[Wanted]) -> Option<String> {
    let kind = kinds.get(name)?;
    let mut out = String::new();
    let all = tables(kinds);
    let of_it = |table: &&Table| {
        (table.name == kind.table && table.shown_only == kind.shown_only)
            || kinds.parts().any(|p| p.of == name && p.table == table.name)
    };
    let serials = serials(kinds);
    let mut its: Vec<_> = all.iter().filter(of_it).collect();
    its.sort_by_key(|table| table.name != kind.table);
    for table in its {
        let version = (table.name == kind.table).then_some(kind.version).flatten();
        write(&mut out, table, version, wanted, &serials);
    }
    Some(out)
}

fn fields(table: &Table, order: &[(String, bool)]) -> String {
    let field = |(column, _): &(String, bool)| {
        let field = table.kept.iter().find(|one| one.column == *column);
        field.map_or(column.clone(), |one| one.field.to_owned())
    };
    let mut fields: Vec<_> = order.iter().map(field).collect();
    fields.dedup();
    fields.join("_")
}

fn write(
    out: &mut String,
    table: &Table,
    version: Option<&str>,
    wanted: &[Wanted],
    serials: &Serials,
) {
    let by = |column: &str| as_indexed(serials, table.name, column);
    let key: Vec<_> = table.key.iter().map(|column| by(column)).collect();
    let is_plain = key == table.key;
    let mut lines: Vec<(String, &str)> = Vec::new();
    for one in &table.kept {
        let ty = one.usual().unwrap_or("?");
        let mut line = format!("{} {ty}", one.column);
        if table.key == [one.column.as_str()] {
            line.push_str(" PRIMARY KEY");
        } else if !one.optional {
            line.push_str(" NOT NULL");
        }
        if version == Some(one.column.as_str()) {
            line.push_str(" DEFAULT 1");
        }
        if !one.words.is_empty() {
            let words = one.words.join("', '");
            line.push_str(&format!(" CHECK ({} IN ('{words}'))", one.column));
        }
        let points = ty == "uuid" && one.column != "id";
        let remark = match (points, one.hidden) {
            _ if one.serial => " -- where no two have the same: a UNIQUE INDEX by roka.serial(it)",
            (true, false) => " -- REFERENCES what?",
            (true, true) => " -- REFERENCES what? NOT NULL?",
            (false, true) => " -- NOT NULL?",
            (false, false) => "",
        };
        lines.push((line, remark));
    }
    if is_plain && table.key.len() > 1 {
        lines.push((format!("PRIMARY KEY ({})", table.key.join(", ")), ""));
    }
    for (amount, with) in table.kept.iter().zip(table.kept.iter().skip(1)) {
        if amount.optional && amount.field == with.field {
            let (a, b) = (&amount.column, &with.column);
            lines.push((format!("CHECK (({a} IS NULL) = ({b} IS NULL))"), ""));
        }
    }
    out.push_str(&format!("CREATE TABLE {} (\n", table.name));
    let last = lines.len().saturating_sub(1);
    for (nth, (line, remark)) in lines.iter().enumerate() {
        let comma = if nth == last { "" } else { "," };
        out.push_str(&format!("  {line}{comma}{remark}\n"));
    }
    out.push_str(");\n");
    let short = table.name.rsplit('.').next().unwrap_or(table.name);
    if !is_plain {
        out.push_str(&format!(
            "CREATE UNIQUE INDEX {short}_key ON {} ({});\n",
            table.name,
            key.join(", ")
        ));
    }
    let mut indexes = BTreeSet::new();
    let index = |called: &str, by: &str| {
        format!("CREATE INDEX {short}_{called} ON {} ({by});\n", table.name)
    };
    for one in wanted.iter().filter(|one| one.table == table.name) {
        match &one.needs {
            Needs::Column(column) if table.key.first() == Some(&column.as_str()) => {}
            Needs::Column(column) => {
                let field = table.kept.iter().find(|one| one.column == *column);
                let field = field.map_or(column.as_str(), |one| one.field);
                let mut by = vec![by(column)];
                if field != column {
                    by.push(field.to_owned());
                }
                if table.key == ["id"] {
                    by.push("id".to_owned());
                }
                indexes.insert(index(field, &by.join(", ")));
            }
            Needs::Order(each) => {
                let by = in_order(&indexed(serials, table.name, each));
                indexes.insert(index(&fields(table, each), &by));
            }
            Needs::Held { held, by, .. } => {
                let called = format!("{}_{}", held.join("_"), fields(table, by));
                let held: Vec<_> = held
                    .iter()
                    .map(|one| as_indexed(serials, table.name, one))
                    .collect();
                let by = in_order(&indexed(serials, table.name, by));
                indexes.insert(index(&called, &format!("{}, {by}", held.join(", "))));
            }
            Needs::There { there, by, .. } => {
                let called = format!("{}_{}", there[0], fields(table, by));
                let by = in_order(&indexed(serials, table.name, by));
                let where_it_is = format!(") WHERE {} IS NOT NULL;\n", there[0]);
                indexes.insert(index(&called, &by).replace(");\n", &where_it_is));
            }
            Needs::Mostly(_) => {}
            Needs::OneOf(what, any) => {
                let any: Vec<_> = any
                    .iter()
                    .map(|(of, by)| format!("{of} ({})", as_indexed(serials, of, by)))
                    .collect();
                indexes.insert(format!(
                    "-- For {what}, an index that begins with one of these: {}\n",
                    any.join(", ")
                ));
            }
            Needs::Pairs(expression) => {
                indexes.insert(format!(
                    "CREATE INDEX {short}_search ON {} USING gin ({expression});\n",
                    table.name
                ));
            }
        }
    }
    out.extend(indexes);
}
