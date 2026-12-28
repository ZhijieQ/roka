//! How a table that is pressed looks, edition after edition: a block is read as it was written, and becomes what the table is now.

use std::collections::BTreeMap;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use tokio_postgres::{GenericClient, Row};

use super::block::Block;
use crate::{Reader, Result};

/// A name, the type, and the number the database has it by: that stays when it gets another name.
type Column = (String, String, i16);

/// How a table looked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Shape {
    pub columns: Vec<Column>,
    /// Those the database works out by itself, with how.
    pub made: BTreeMap<String, String>,
}

/// An edition of it, and what its columns are made from as the one before had them (`old`).
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Edition {
    pub table: String,
    edition: i64,
    #[serde(flatten)]
    pub shape: Shape,
    #[serde(default)]
    pub becomes: BTreeMap<String, String>,
    /// Why it is not known what the rows of the one before became.
    #[serde(default)]
    lost: Option<String>,
}

pub(crate) fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Shape {
    fn has(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|(its, ..)| its == name)
    }

    /// The statement that gives each row as JSON in this shape: `value` is what a column is, over `from`; what the database works out by
    /// itself is worked out anew.
    pub fn rows(&self, from: &str, value: impl Fn(&str) -> String) -> String {
        let plain = self.columns.iter().filter_map(|(name, kind, _)| {
            let is = !self.made.contains_key(name);
            is.then(|| format!("({})::{kind} AS {}", value(name), quoted(name)))
        });
        let all = self
            .columns
            .iter()
            .map(|(name, ..)| match self.made.get(name) {
                Some(how) => format!("({how}) AS {}", quoted(name)),
                None => quoted(name),
            });
        let (plain, all): (Vec<_>, Vec<_>) = (plain.collect(), all.collect());
        format!(
            "SELECT row_to_json(r)::text FROM (SELECT {} FROM (SELECT {} FROM {from}) AS whole) AS r",
            all.join(", "),
            plain.join(", ")
        )
    }
}

impl Edition {
    /// The statement by which rows of the edition before, `$1` as JSON, are those of this one.
    fn step(&self, before: &Shape) -> String {
        let listed = |with_type: bool| {
            let each = before
                .columns
                .iter()
                .map(|(name, kind, _)| match with_type {
                    true => format!("{} {kind}", quoted(name)),
                    false => quoted(name),
                });
            each.collect::<Vec<_>>().join(", ")
        };
        let from = format!(
            "ROWS FROM (json_to_recordset($1::text::json) AS ({})) WITH ORDINALITY AS old ({}, \"roka nth\") ORDER BY old.\"roka nth\"",
            listed(true),
            listed(false)
        );
        self.shape.rows(&from, |name| {
            let becomes = self.becomes.get(name).cloned();
            becomes.unwrap_or_else(|| format!("old.{}", quoted(name)))
        })
    }
}

/// The one text of each row.
pub(crate) fn one_text(rows: &[Row]) -> Result<Vec<String>> {
    let all = rows.iter().map(|row| row.try_get(0));
    Ok(all.collect::<std::result::Result<_, _>>()?)
}

/// Each step a block has still to go that was written with its tables as `shapes` says, by the table and which of its places in the block
/// it is.
fn steps(block: &Block, shapes: &Json, editions: &[Edition]) -> Vec<(String, usize, Vec<String>)> {
    let mut all = Vec::new();
    for (table, nth) in block.places_of_tables() {
        let written = shapes.get(&table).and_then(Json::as_i64).unwrap_or(1);
        let its = editions.iter().filter(|one| one.table == table);
        let its: Vec<_> = its.filter(|one| one.edition >= written).collect();
        let each = its.iter().zip(its.iter().skip(1));
        let each: Vec<_> = each.map(|(before, one)| one.step(&before.shape)).collect();
        if !each.is_empty() {
            all.push((table, nth, each));
        }
    }
    all
}

/// The first table whose rows, written as `shapes` says, are not known to be anything it is made of now.
pub(crate) fn lost(row: &Row, shapes: &Json) -> Result<Option<String>> {
    let editions: Option<Json> = row.try_get("steps")?;
    let editions: Vec<Edition> = serde_json::from_value(editions.unwrap_or_else(|| json!([])))?;
    let written = |table: &str| shapes.get(table).and_then(Json::as_i64);
    let mut lost = editions
        .into_iter()
        .filter(|one| one.lost.is_some() && written(&one.table).is_some_and(|w| w < one.edition));
    Ok(lost.next().map(|one| one.table))
}

impl Reader {
    /// The rows of a block become what their tables are now.
    pub(crate) async fn as_the_tables_are(
        &self,
        row: &Row,
        shapes: &Json,
        block: &mut Block,
    ) -> Result<()> {
        let Some(editions) = row.try_get::<_, Option<Json>>("steps")? else {
            return Ok(());
        };
        let editions: Vec<Edition> = serde_json::from_value(editions)?;
        for (table, nth, each) in steps(block, shapes, &editions) {
            for sql in each {
                let rows = format!("[{}]", block.rows_at(&table, nth));
                let rows = self.rows_as_they_are(&sql, &[&rows]).await?;
                block.becomes(&table, nth, one_text(&rows)?)?;
            }
        }
        Ok(())
    }
    /// How a table that is pressed looks now.
    pub(super) async fn shape_of(&self, table: &str) -> Result<Shape> {
        let sql =
            "SELECT jsonb_build_object('columns', columns, 'made', made) FROM roka.cold_shape($1)";
        let rows = self.rows_as_they_are(sql, &[&table]).await?;
        let row = rows
            .first()
            .context("a table that is pressed is not there")?;
        Ok(serde_json::from_value(row.try_get(0)?)?)
    }
}

/// What a file did to a table.
#[derive(Default)]
struct Seen {
    told: Option<BTreeMap<String, String>>,
    fills: Map<String, Json>,
    needs: Vec<String>,
    written: bool,
}

/// What the columns of a table are made from as they were before a migration; none where nothing is another. Or why that cannot be known.
fn becomes(
    before: &Shape,
    now: &Shape,
    seen: &Seen,
) -> std::result::Result<Option<BTreeMap<String, String>>, String> {
    let told = seen.told.as_ref();
    if before == now && told.is_none() && !seen.written {
        return Ok(None);
    }
    if let Some(name) = told.and_then(|all| all.keys().find(|name| now.has(name).is_none())) {
        return Err(format!("there is no column {name} to become anything"));
    }
    if seen.written && told.is_none() {
        return Err("its rows are changed".to_owned());
    }
    let mut all = BTreeMap::new();
    for (name, kind, number) in &now.columns {
        if now.made.contains_key(name) {
            continue;
        }
        if let Some(how) = told.and_then(|all| all.get(name)) {
            all.insert(name.clone(), how.clone());
            continue;
        }
        let was = before.has(name).or_else(|| {
            let mut its = before.columns.iter();
            its.find(|(old, _, n)| n == number && now.has(old).is_none())
        });
        match was {
            Some((old, its, _)) if its == kind => {
                if old != name {
                    all.insert(name.clone(), format!("old.{}", quoted(old)));
                }
            }
            Some((_, its, _)) => return Err(format!("{name} was {its}, and is {kind}")),
            None => {
                let fill = seen.fills.get(name).and_then(Json::as_str);
                if fill.is_none() && seen.needs.contains(name) {
                    return Err(format!(
                        "what {name} is in the rows there were is not to be seen"
                    ));
                }
                all.insert(name.clone(), fill.unwrap_or("NULL").to_owned());
            }
        }
    }
    Ok(Some(all))
}

/// Whether a migration changes rows of a table, by its words.
fn writes_to(sql: &str, table: &str) -> bool {
    let plain = sql
        .lines()
        .map(|line| line.split("--").next().unwrap_or_default());
    let plain = plain.collect::<Vec<_>>().join(" ");
    let plain = plain.replace('"', "").to_lowercase();
    let words: Vec<&str> = plain
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '(' | ')' | ','))
        .filter(|word| !word.is_empty())
        .collect();
    let table = table.replace('"', "").to_lowercase();
    words.iter().enumerate().any(|(at, word)| {
        let back = |n: usize| at.checked_sub(n).and_then(|at| words.get(at)).copied();
        let only = usize::from(back(1) == Some("only"));
        *word == table
            && matches!(
                (back(2 + only), back(1 + only)),
                (_, Some("update"))
                    | (Some("delete"), Some("from"))
                    | (Some("merge"), Some("into"))
            )
    })
}

/// Watches over what migrations do to tables that are pressed: what is in blocks is not changed by them, so it has to be known how it
/// becomes what the table is.
#[derive(Clone, Copy, Debug)]
pub struct Reshapes;

type Did<T = ()> = std::result::Result<T, roka_database::Error>;

impl roka_database::Watches for Reshapes {
    fn before<'a>(&'a self, db: &'a tokio_postgres::Client) -> BoxFuture<'a, Did> {
        Box::pin(async move {
            // Put back from a copy, the numbers of columns are others: their names are the same.
            let sql = "UPDATE roka_cold.shape o SET columns = (SELECT coalesce(jsonb_agg(jsonb_build_array(w.c->0, w.c->1, coalesce(n.c->2, '0')) ORDER BY w.nth), '[]')
                FROM jsonb_array_elements(o.columns) WITH ORDINALITY AS w (c, nth) LEFT JOIN jsonb_array_elements((SELECT s.columns FROM roka.cold_shape(o.\"table\") s)) AS n (c) ON n.c->0 = w.c->0)";
            if is_there(db).await? {
                db.execute(sql, &[]).await.map_err(doing)?;
            }
            Ok(())
        })
    }
    fn ran<'a>(
        &'a self,
        db: &'a tokio_postgres::Transaction<'a>,
        sql: &'a str,
    ) -> BoxFuture<'a, Did> {
        Box::pin(async move {
            match is_there(db).await? {
                true => reshaped(db, sql).await,
                false => Ok(()),
            }
        })
    }
}

fn doing(source: tokio_postgres::Error) -> roka_database::Error {
    roka_database::Error::Database {
        doing: "look at what is pressed".to_owned(),
        source,
    }
}
fn wrong(why: impl std::fmt::Display) -> roka_database::Error {
    roka_database::Error::Wrong(why.to_string())
}

async fn is_there(db: &impl GenericClient) -> Did<bool> {
    let sql = "SELECT to_regclass('roka.bin') IS NOT NULL";
    let row = db.query_one(sql, &[]).await.map_err(doing)?;
    row.try_get(0).map_err(doing)
}

const LATEST: &str = "SELECT s.\"table\", s.edition, jsonb_build_object('columns', s.columns, 'made', s.made) AS before,
      EXISTS (SELECT FROM roka_cold.block b WHERE b.shapes ? s.\"table\") AS used, EXISTS (SELECT FROM roka.bin b WHERE b.shapes ? s.\"table\") AS deleted, s.lost IS NOT NULL AS lost, n.columns IS NULL AS gone, jsonb_build_object('columns', n.columns, 'made', n.made) AS now,
      n.fills, n.needs, t.becomes AS told
    FROM (SELECT DISTINCT ON (o.\"table\") o.* FROM roka_cold.shape o ORDER BY o.\"table\", o.edition DESC) s
    LEFT JOIN roka_cold.told t ON t.\"table\" = s.\"table\", LATERAL roka.cold_shape(s.\"table\") n ORDER BY 1";

/// Writes down how the tables look now, before the file is committed; it is not where nobody knows what the rows in blocks become.
async fn reshaped(db: &impl GenericClient, sql: &str) -> Did {
    for row in db.query(LATEST, &[]).await.map_err(doing)? {
        let table: String = row.try_get("table").map_err(doing)?;
        reshaped_one(db, sql, &table, &row).await?;
    }
    let sql = "DELETE FROM roka_cold.told";
    db.execute(sql, &[]).await.map_err(doing).map(drop)
}

async fn reshaped_one(db: &impl GenericClient, sql: &str, table: &str, row: &Row) -> Did {
    let used: bool = row.try_get("used").map_err(doing)?;
    let deleted: bool = row.try_get("deleted").map_err(doing)?;
    if row.try_get("gone").map_err(doing)? {
        if used {
            return Err(wrong(format_args!(
                "{table} is gone or has another name, and rows of it are pressed: have all of them come out first (POST /api/old/unpack-all)"
            )));
        }
        if deleted {
            if row.try_get("lost").map_err(doing)? {
                return Ok(());
            }
            let sql = "INSERT INTO roka_cold.shape (\"table\", edition, columns, made, lost) SELECT $1, $2 + 1, '[]', '{}', 'it is gone'";
            let edition: i32 = row.try_get("edition").map_err(doing)?;
            let done = db.execute(sql, &[&table, &edition]).await;
            return done.map_err(doing).map(drop);
        }
        let sql = "DELETE FROM roka_cold.shape WHERE \"table\" = $1";
        return db.execute(sql, &[&table]).await.map_err(doing).map(drop);
    }
    let read = |name: &str| row.try_get::<_, Json>(name).map_err(doing);
    let before: Shape = serde_json::from_value(read("before")?).map_err(wrong)?;
    let now: Shape = serde_json::from_value(read("now")?).map_err(wrong)?;
    let (columns, made) = (json!(now.columns), json!(now.made));
    if !used && !deleted {
        // Nothing is pressed yet: how it was does not matter to anybody.
        if before != now {
            let sql = "UPDATE roka_cold.shape SET columns = $2, made = $3 WHERE \"table\" = $1";
            db.execute(sql, &[&table, &columns, &made])
                .await
                .map_err(doing)?;
        }
        return fit_beside(db, table, &before, &now).await;
    }
    let told: Option<Json> = row.try_get("told").map_err(doing)?;
    let seen = Seen {
        told: told
            .map(serde_json::from_value)
            .transpose()
            .map_err(wrong)?,
        fills: serde_json::from_value(read("fills")?).map_err(wrong)?,
        needs: row.try_get("needs").map_err(doing)?,
        written: writes_to(sql, table),
    };
    let (becomes, lost) = match becomes(&before, &now, &seen) {
        Ok(None) => return Ok(()),
        Ok(Some(becomes)) => (becomes, None),
        Err(why) if used => {
            return Err(wrong(format_args!(
                "rows of {table} are pressed, and what they become is not said: {why}. Say it in the same file: SELECT roka.pressed_becomes('{table}', '{{\"column\": \"old.column\"}}'), with nothing in it where they stay as they are"
            )));
        }
        Err(why) => (BTreeMap::new(), Some(why)),
    };
    // While a block is written nobody says that it is written otherwise from here on.
    let turn = "SELECT pg_advisory_xact_lock(hashtextextended('roka.old', 0))";
    db.query(turn, &[]).await.map_err(doing)?;
    let edition: i32 = row.try_get("edition").map_err(doing)?;
    let sql = "INSERT INTO roka_cold.shape (\"table\", edition, columns, made, becomes, lost) VALUES ($1, $2, $3, $4, $5, $6)";
    db.execute(
        sql,
        &[
            &table,
            &(edition + 1),
            &columns,
            &made,
            &json!(becomes),
            &lost,
        ],
    )
    .await
    .map_err(doing)?;
    fit_beside(db, table, &before, &now).await?;
    tried(db, table).await
}

/// What stays of a pressed record beside its block, its id and what no two may have, has the columns of the table.
async fn fit_beside(db: &impl GenericClient, table: &str, before: &Shape, now: &Shape) -> Did {
    let sql = "SELECT c.side, ARRAY(SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid = to_regclass(c.side) AND a.attnum > 0 AND NOT a.attisdropped AND a.attname NOT IN ('roka_moment', 'roka_block')) AS has,
          ARRAY(SELECT s.name FROM roka.cold_stays($1) s) AS wants, ARRAY(SELECT s.type FROM roka.cold_stays($1) s) AS types
        FROM (SELECT roka.cold_of($1) AS side) c WHERE to_regclass(c.side) IS NOT NULL";
    let Some(row) = db.query_opt(sql, &[&table]).await.map_err(doing)? else {
        return Ok(());
    };
    let side: String = row.try_get("side").map_err(doing)?;
    let mut has: Vec<String> = row.try_get("has").map_err(doing)?;
    let wants: Vec<String> = row.try_get("wants").map_err(doing)?;
    let types: Vec<String> = row.try_get("types").map_err(doing)?;
    let mut does = Vec::new();
    for (name, kind, number) in &now.columns {
        let was = before.has(name).or_else(|| {
            let mut its = before.columns.iter();
            its.find(|(old, _, n)| n == number && now.has(old).is_none())
        });
        let Some((old, its, _)) = was else { continue };
        let Some(at) = has.iter_mut().find(|one| *one == old) else {
            continue;
        };
        if its != kind {
            let why = format!("{table}.{name}, which no two may have, is of another type");
            return none_or(db, &side, &why).await;
        }
        if old != name {
            does.push(format!(
                "ALTER TABLE {side} RENAME COLUMN {} TO {}",
                quoted(old),
                quoted(name)
            ));
            at.clone_from(name);
        }
    }
    for (name, kind) in wants.iter().zip(&types) {
        if has.contains(name) {
            continue;
        }
        if before.has(name).is_some() {
            let why = format!("{table}.{name} is what no two may have, and was not");
            return none_or(db, &side, &why).await;
        }
        does.push(format!(
            "ALTER TABLE {side} ADD COLUMN {} {kind}",
            quoted(name)
        ));
    }
    for name in has.iter().filter(|name| !wants.contains(name)) {
        does.push(format!("ALTER TABLE {side} DROP COLUMN {}", quoted(name)));
    }
    if does.is_empty() {
        return Ok(());
    }
    db.batch_execute(&does.join("; ")).await.map_err(doing)
}

/// It is made anew when something is pressed, where nothing is; else the file does not run.
async fn none_or(db: &impl GenericClient, side: &str, why: &str) -> Did {
    let sql = format!("SELECT EXISTS (SELECT FROM {side})");
    let row = db.query_one(&sql, &[]).await.map_err(doing)?;
    if row.try_get(0).map_err(doing)? {
        return Err(wrong(format_args!(
            "{why}, and rows of it are pressed: have all of them come out first (POST /api/old/unpack-all)"
        )));
    }
    let sql = format!("DROP TABLE {side}");
    db.batch_execute(&sql).await.map_err(doing)
}

/// The first and the last block of each edition of a table become what it is now, or the file does not run; of those that lie in packs no
/// migration can read one: that the words fit the columns is seen by no rows at all.
async fn tried(db: &impl GenericClient, table: &str) -> Did {
    let sql = "SELECT jsonb_agg(to_jsonb(s) ORDER BY s.edition) FROM roka_cold.shape s WHERE s.\"table\" = $1";
    let row = db.query_one(sql, &[&table]).await.map_err(doing)?;
    let all: Json = row.try_get(0).map_err(doing)?;
    let all: Vec<Edition> = serde_json::from_value(all).map_err(wrong)?;
    let steps_of = all.iter().zip(all.iter().skip(1));
    for (before, one) in steps_of.filter(|(_, one)| one.lost.is_none()) {
        db.query(&one.step(&before.shape), &[&"[]"])
            .await
            .map_err(|error| {
                let said = error.as_db_error().map(ToString::to_string);
                let said = said.unwrap_or_else(|| error.to_string());
                wrong(format_args!(
                    "what pressed rows of {table} become cannot be made: {said}"
                ))
            })?;
    }
    let sql = "SELECT b.id, b.body, b.sum, b.size, b.shapes, (SELECT jsonb_agg(to_jsonb(s) ORDER BY s.edition) FROM roka_cold.shape s WHERE s.\"table\" = $1 AND s.edition >= (b.shapes->>$1)::integer) AS steps
        FROM roka_cold.block b WHERE b.id IN (SELECT unnest(ARRAY[min(o.id), max(o.id)]) FROM roka_cold.block o WHERE o.shapes ? $1 AND o.body IS NOT NULL GROUP BY o.shapes->$1) ORDER BY b.id";
    for row in db.query(sql, &[&table]).await.map_err(doing)? {
        let id: i64 = row.try_get("id").map_err(doing)?;
        let failed = |error: anyhow::Error| {
            wrong(format_args!(
                "what rows of {table} in the block {id} become cannot be made: {error:#}"
            ))
        };
        let body: Vec<u8> = row.try_get("body").map_err(doing)?;
        let sum: Vec<u8> = row.try_get("sum").map_err(doing)?;
        let size: i32 = row.try_get("size").map_err(doing)?;
        let size = usize::try_from(size).map_err(wrong)?;
        let shapes: Json = row.try_get("shapes").map_err(doing)?;
        let mut block = Block::undo(&body, &sum, size).map_err(failed)?;
        let editions: Json = row.try_get("steps").map_err(doing)?;
        let editions: Vec<Edition> = serde_json::from_value(editions).map_err(wrong)?;
        for (table, nth, each) in steps(&block, &shapes, &editions) {
            for sql in each {
                let rows = format!("[{}]", block.rows_at(&table, nth));
                let rows = db.query(&sql, &[&rows]).await.map_err(|error| {
                    let said = error.as_db_error().map(ToString::to_string);
                    failed(anyhow::anyhow!(said.unwrap_or_else(|| error.to_string())))
                })?;
                let rows = rows.iter().map(|row| row.try_get(0).map_err(doing));
                let rows = rows.collect::<Did<_>>()?;
                block.becomes(&table, nth, rows).map_err(failed)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(columns: &[(&str, &str, i16)]) -> Shape {
        let each = columns.iter();
        Shape {
            columns: each
                .map(|(a, b, n)| ((*a).to_owned(), (*b).to_owned(), *n))
                .collect(),
            made: BTreeMap::new(),
        }
    }

    #[test]
    fn what_a_file_did_to_columns_is_seen_or_asked_for() {
        let before = shape(&[
            ("id", "uuid", 1),
            ("name", "text", 2),
            ("price", "numeric", 3),
        ]);
        let nothing = Seen::default();
        assert_eq!(becomes(&before, &before, &nothing), Ok(None));
        // Another name, one more, one less.
        let now = shape(&[
            ("id", "uuid", 1),
            ("called", "text", 2),
            ("note", "text", 4),
        ]);
        let how = becomes(&before, &now, &nothing).unwrap().unwrap();
        assert_eq!(how["called"], "old.\"name\"");
        assert_eq!(how["note"], "NULL");
        // One that has to be something: what the rows have in it is known only where it is one and the same.
        let mut seen = Seen {
            needs: vec!["note".to_owned()],
            ..Seen::default()
        };
        assert!(becomes(&before, &now, &seen).is_err());
        seen.fills.insert("note".to_owned(), "'none'".into());
        let how = becomes(&before, &now, &seen).unwrap().unwrap();
        assert_eq!(how["note"], "'none'");
        // Another type.
        let now = shape(&[
            ("id", "uuid", 1),
            ("name", "text", 2),
            ("price", "bigint", 3),
        ]);
        assert!(becomes(&before, &now, &nothing).is_err());
        let told = BTreeMap::from([("price".to_owned(), "(old.price * 100)::bigint".to_owned())]);
        let seen = Seen {
            told: Some(told.clone()),
            ..Seen::default()
        };
        assert_eq!(becomes(&before, &now, &seen), Ok(Some(told)));
        // Rows that are changed.
        let mut seen = Seen {
            written: true,
            ..Seen::default()
        };
        assert!(becomes(&before, &before, &seen).is_err());
        seen.told = Some(BTreeMap::new());
        assert_eq!(becomes(&before, &before, &seen), Ok(Some(BTreeMap::new())));
    }

    #[test]
    fn a_file_that_changes_rows_is_known_by_its_words() {
        let hot = crate::warm::hot_side("\"shop\".\"orders\"").to_lowercase();
        for (sql, is) in [
            ("UPDATE shop.orders SET total = 0", true),
            (&*format!("update {hot} o\nSET total = 0"), true),
            ("DELETE FROM shop.orders;", true),
            ("ALTER TABLE shop.orders ADD COLUMN a text", false),
            ("-- UPDATE shop.orders\nSELECT 1", false),
            (
                "UPDATE shop.stores SET n = (SELECT count(*) FROM shop.orders)",
                false,
            ),
        ] {
            assert_eq!(writes_to(sql, "shop.orders"), is, "{sql}");
        }
    }
}
