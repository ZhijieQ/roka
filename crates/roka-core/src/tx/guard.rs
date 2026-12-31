use anyhow::anyhow;

use crate::{Kind, Kinds, Reader, Result};

impl Reader {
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
    pub(crate) fn tables_in(&self, sql: &str) -> Vec<String> {
        tables(sql).filter(|table| self.has_table(table)).collect()
    }
    pub(super) fn kinds_in(&self, sql: &str) -> Vec<&'static str> {
        let of = |table: String| {
            let part = self.parts().find(|part| part.table == table);
            let its =
                |kind: &&Kind| kind.table == table || part.is_some_and(|part| part.of == kind.name);
            let its = self.all().filter(its);
            its.min_by_key(|kind| (kind.shown_only, kind.name))
                .map(|kind| kind.name)
        };
        tables(sql).filter_map(of).collect()
    }
}

pub(crate) fn tables(sql: &str) -> impl Iterator<Item = String> {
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

pub(crate) fn names(sql: &str) -> impl Iterator<Item = String> {
    let mut rest = sql;
    std::iter::from_fn(move || {
        rest = &rest[rest.find(|c| c == '"' || is_word(c))?..];
        let (name, after) = name(rest);
        rest = after;
        Some(name)
    })
}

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
    use super::{names, tables};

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

    #[test]
    fn a_name_is_as_the_database_reads_it() {
        let all: Vec<_> = names(r#"SELECT o.Shop_ID,"In" FROM Shop.orders"#).collect();
        assert_eq!(
            all,
            ["select", "o", "shop_id", "In", "from", "shop", "orders"]
        );
    }
}
