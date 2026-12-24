//! Statements of one's own keep away from the tables of a [`Resource`](crate::Resource) and of its parts, which are read and
//! changed by what keeps to who may see them.

use anyhow::anyhow;

use crate::{Kind, Kinds, Reader, Result};

impl Reader {
    /// A statement of one's own names no table of a [`Resource`](crate::Resource), but the one it is about (`all_visible`).
    pub(super) fn over_none(&self, sql: &str, but: &[&str]) -> Result<()> {
        let kinds = &self.context().kinds;
        match tables(sql)
            .find(|table| !but.contains(&table.as_str()) && kinds.has_table(table))
        {
            None => Ok(()),
            Some(table) => Err(anyhow!(
                "a statement of one's own over {table}, the table of a Resource or of its parts: by find, lock, count, a listing, \
                 all_visible, parts_of or save, or unchecked(\"why\"): {sql}"
            )
            .into()),
        }
    }
}

impl Kinds {
    /// The tables of kinds and of their parts that a statement names.
    pub(crate) fn tables_in(&self, sql: &str) -> Vec<String> {
        tables(sql).filter(|table| self.has_table(table)).collect()
    }
    /// The kinds whose tables, or tables of whose parts, a statement names.
    pub(super) fn kinds_in(&self, sql: &str) -> Vec<&'static str> {
        let of = |table: String| {
            let part = self.parts().find(|part| part.table == table);
            let its =
                |kind: &&Kind| kind.table == table || part.is_some_and(|part| part.of == kind.name);
            self.all().find(its).map(|kind| kind.name)
        };
        tables(sql).filter_map(of).collect()
    }
}

/// What in a statement can be a table with its schema, as the database reads it: in capitals or not, in quotes or not, with
/// room around the point. What stands in a text or in a remark is taken for one too.
fn tables(sql: &str) -> impl Iterator<Item = String> {
    let mut rest = sql;
    let mut before: Option<String> = None;
    std::iter::from_fn(move || {
        loop {
            let first = rest.chars().next()?;
            if first == '"' || is_word(first) {
                let (name, after) = name(rest);
                rest = after.trim_start();
                let whole = before.take().map(|schema| format!("{schema}.{name}"));
                if let Some(after) = rest.strip_prefix('.') {
                    rest = after.trim_start();
                    before = Some(name);
                }
                if whole.is_some() {
                    return whole;
                }
            } else {
                before = None;
                rest = &rest[first.len_utf8()..];
            }
        }
    })
}

/// The name a statement goes on with, and what comes after it.
fn name(sql: &str) -> (String, &str) {
    if let Some((name, after)) = sql.strip_prefix('"').and_then(|s| s.split_once('"')) {
        return (name.to_owned(), after);
    }
    let sql = sql.trim_start_matches('"');
    let end = sql.find(|c| !is_word(c)).unwrap_or(sql.len());
    (sql[..end].to_lowercase(), &sql[end..])
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::tables;

    #[test]
    fn a_table_is_found_however_it_is_written() {
        for (sql, there) in [
            ("SELECT id FROM shop.orders", true),
            ("select id from SHOP.Orders o", true),
            (r#"SELECT id FROM "shop"."orders""#, true),
            ("DELETE FROM shop . orders WHERE id = $1", true),
            ("SELECT shop.orders.id FROM shop.orders", true),
            ("SELECT 1 FROM a.b, shop.orders", true),
            ("SELECT id FROM mine.shop.orders", true),
            ("SELECT id FROM shop.orders_old", false),
            ("SELECT id FROM myshop.orders", false),
            ("SELECT shop, orders FROM a.b", false),
            ("SELECT id FROM shop.", false),
            (r#"SELECT "shop"#, false),
        ] {
            assert_eq!(tables(sql).any(|t| t == "shop.orders"), there, "{sql}");
        }
    }
}
