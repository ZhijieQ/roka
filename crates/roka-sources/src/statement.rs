use std::cmp::Ordering;

use crate::{Cell, Values, kind::Kind};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Where {
    Always,
    Never,
    OneOf(&'static str, Vec<Cell>),
    AtLeast(&'static str, Cell),
    AtMost(&'static str, Cell),
    More(&'static str, Cell),
    Less(&'static str, Cell),
    Empty(&'static str),
    Word(Vec<&'static str>, String),
    Not(Box<Where>),
    All(Vec<Where>),
    Any(Vec<Where>),
}

impl Where {
    pub(crate) fn is(column: &'static str, value: Cell) -> Self {
        match value.is_null() {
            true => Self::Empty(column),
            false => Self::OneOf(column, vec![value]),
        }
    }
    pub(crate) fn not(self) -> Self {
        Self::Not(Box::new(self))
    }
    pub(crate) fn brings(&self) -> usize {
        match self {
            Self::OneOf(_, all) => all.len(),
            Self::Not(one) => one.brings(),
            Self::All(all) | Self::Any(all) => all.iter().map(Self::brings).sum(),
            Self::Always
            | Self::Never
            | Self::AtLeast(..)
            | Self::AtMost(..)
            | Self::More(..)
            | Self::Less(..)
            | Self::Empty(_)
            | Self::Word(..) => 0,
        }
    }

    pub(crate) fn holds(&self, of: &impl Fn(&str) -> Cell) -> Option<bool> {
        let compared = |column: &str, value: &Cell, fits: fn(Ordering) -> bool| {
            of(column).against(value).map(fits)
        };
        match self {
            Self::Always => Some(true),
            Self::Never => Some(false),
            Self::OneOf(column, all) => {
                let there = of(column);
                if there.is_null() {
                    return None;
                }
                let same =
                    |value: &Cell| there == *value || there.against(value) == Some(Ordering::Equal);
                Some(all.iter().any(same))
            }
            Self::AtLeast(column, value) => compared(column, value, Ordering::is_ge),
            Self::AtMost(column, value) => compared(column, value, Ordering::is_le),
            Self::More(column, value) => compared(column, value, Ordering::is_gt),
            Self::Less(column, value) => compared(column, value, Ordering::is_lt),
            Self::Empty(column) => Some(of(column).is_null()),
            Self::Word(columns, word) => {
                let word = word.to_lowercase();
                let has = |text: &str| text.to_lowercase().contains(&word);
                Some(
                    columns
                        .iter()
                        .any(|column| of(column).text().is_some_and(has)),
                )
            }
            Self::Not(one) => Some(one.holds(of) != Some(true)),
            Self::All(all) => {
                let each: Vec<_> = all.iter().map(|one| one.holds(of)).collect();
                match each {
                    each if each.contains(&Some(false)) => Some(false),
                    each if each.contains(&None) => None,
                    _ => Some(true),
                }
            }
            Self::Any(all) => {
                let each: Vec<_> = all.iter().map(|one| one.holds(of)).collect();
                match each {
                    each if each.contains(&Some(true)) => Some(true),
                    each if each.contains(&None) => None,
                    _ => Some(false),
                }
            }
        }
    }
}

pub(crate) struct Text {
    kind: Kind,
    pub sql: String,
    pub with: Values,
}

impl Text {
    pub(crate) fn new(kind: Kind) -> Self {
        Self::behind(kind, Vec::new())
    }
    pub(crate) fn behind(kind: Kind, with: Values) -> Self {
        Self {
            kind,
            sql: String::new(),
            with,
        }
    }
    fn say(&mut self, words: &str) {
        self.sql.push_str(words);
    }
    fn name(&mut self, name: &str) {
        let quoted = self.kind.quoted(name);
        self.say(&quoted);
    }
    fn value(&mut self, value: Cell) {
        self.with.push(value);
        let mark = self.kind.mark(self.with.len());
        self.say(&mark);
    }
    fn compared(&mut self, column: &str, how: &str, value: &Cell) {
        self.name(column);
        self.say(how);
        self.with.push(value.clone());
        let mark = self.kind.compared(self.with.len(), value);
        self.say(&mark);
    }
    fn each<T>(&mut self, all: &[T], between: &str, mut says: impl FnMut(&mut Self, &T)) {
        for (nth, one) in all.iter().enumerate() {
            if nth > 0 {
                self.say(between);
            }
            says(self, one);
        }
    }

    pub(crate) fn condition(&mut self, wanted: &Where) {
        match wanted {
            Where::Always => self.say("TRUE"),
            Where::Never => self.say("FALSE"),
            Where::OneOf(_, all) if all.is_empty() => self.say("FALSE"),
            Where::OneOf(column, all) => match all.as_slice() {
                [one] => self.compared(column, " = ", one),
                all if self.kind.takes_many() => {
                    self.name(column);
                    self.say(" = ANY (");
                    self.value(Cell::Many(all.to_vec()));
                    self.say(")");
                }
                all => {
                    self.name(column);
                    self.say(" IN (");
                    self.each(all, ", ", |text, one| {
                        text.with.push(one.clone());
                        let mark = text.kind.compared(text.with.len(), one);
                        text.say(&mark);
                    });
                    self.say(")");
                }
            },
            Where::AtLeast(column, value) => self.compared(column, " >= ", value),
            Where::AtMost(column, value) => self.compared(column, " <= ", value),
            Where::More(column, value) => self.compared(column, " > ", value),
            Where::Less(column, value) => self.compared(column, " < ", value),
            Where::Empty(column) => {
                self.name(column);
                self.say(" IS NULL");
            }
            Where::Word(columns, word) => {
                let literal = word
                    .replace('!', "!!")
                    .replace('%', "!%")
                    .replace('_', "!_");
                let like = Cell::Text(format!("%{literal}%"));
                self.say("(");
                self.each(columns, " OR ", |text, column| {
                    text.compared(column, " LIKE ", &like);
                    text.say(" ESCAPE '!'");
                });
                self.say(")");
            }
            Where::Not(one) => {
                self.say("(");
                self.condition(one);
                self.say(") IS NOT TRUE");
            }
            Where::All(all) if all.is_empty() => self.say("TRUE"),
            Where::Any(all) if all.is_empty() => self.say("FALSE"),
            Where::All(all) => self.together(all, " AND "),
            Where::Any(all) => self.together(all, " OR "),
        }
    }
    fn together(&mut self, all: &[Where], between: &str) {
        self.say("(");
        self.each(all, between, Self::condition);
        self.say(")");
    }
}

pub(crate) type Columns = &'static [(&'static str, &'static str)];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Select {
    pub table: &'static str,
    pub columns: Columns,
    pub tells: Vec<Where>,
    pub wanted: Where,
    pub order: Vec<(&'static str, bool)>,
    pub limit: Option<i64>,
    pub offset: i64,
    pub locks: bool,
}

impl Select {
    pub(crate) fn new(table: &'static str, columns: Columns, wanted: Where) -> Self {
        Self {
            table,
            columns,
            tells: Vec::new(),
            wanted,
            order: Vec::new(),
            limit: None,
            offset: 0,
            locks: false,
        }
    }

    fn write(&self, text: &mut Text) {
        text.say("SELECT ");
        text.each(self.columns, ", ", |text, (field, column)| {
            text.name(column);
            text.say(" AS ");
            text.name(field);
        });
        for (nth, tells) in self.tells.iter().enumerate() {
            text.say(", (");
            text.condition(tells);
            text.say(&format!(") IS TRUE AS tells{nth}"));
        }
        text.say(" FROM ");
        text.name(self.table);
        text.say(" WHERE ");
        text.condition(&self.wanted);
        if !self.order.is_empty() {
            text.say(" ORDER BY ");
            text.each(&self.order, ", ", |text, (column, down)| {
                text.name(column);
                text.say(if *down { " DESC" } else { " ASC" });
            });
        }
        if let Some(limit) = self.limit {
            text.say(&format!(" LIMIT {limit}"));
        }
        if self.offset > 0 {
            text.say(&format!(" OFFSET {}", self.offset));
        }
        if self.locks {
            text.say(" FOR UPDATE");
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Read {
    Rows(Select),
    Count {
        table: &'static str,
        wanted: Where,
        most: i64,
    },
}

impl Read {
    pub(crate) fn text(&self, kind: Kind) -> Text {
        let mut text = Text::new(kind);
        match self {
            Self::Rows(select) => select.write(&mut text),
            Self::Count {
                table,
                wanted,
                most,
            } => {
                text.say("SELECT count(*) AS there FROM (SELECT 1 AS one FROM ");
                text.name(table);
                text.say(" WHERE ");
                text.condition(wanted);
                text.say(&format!(" LIMIT {most}) AS counted"));
            }
        }
        text
    }
}

pub(crate) type Set = (&'static str, Cell);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Write {
    Insert {
        table: &'static str,
        id: &'static str,
        set: Vec<Set>,
    },
    Update {
        table: &'static str,
        set: Vec<Set>,
        counts: Option<&'static str>,
        wanted: Where,
    },
    Delete {
        table: &'static str,
        wanted: Where,
    },
}

impl Write {
    pub(crate) fn text(&self, kind: Kind) -> Text {
        let mut text = Text::new(kind);
        match self {
            Self::Insert { table, id, set } => {
                text.say("INSERT INTO ");
                text.name(table);
                text.say(" (");
                text.each(set, ", ", |text, (column, _)| text.name(column));
                text.say(") VALUES (");
                text.each(set, ", ", |text, (_, value)| text.value(value.clone()));
                text.say(")");
                if kind == Kind::Postgres {
                    text.say(" RETURNING ");
                    text.name(id);
                    text.say(" AS id");
                }
            }
            Self::Update {
                table,
                set,
                counts,
                wanted,
            } => {
                text.say("UPDATE ");
                text.name(table);
                text.say(" SET ");
                text.each(set, ", ", |text, (column, value)| {
                    text.name(column);
                    text.say(" = ");
                    text.value(value.clone());
                });
                if let Some(version) = counts {
                    text.say(if set.is_empty() { "" } else { ", " });
                    text.name(version);
                    text.say(" = ");
                    text.name(version);
                    text.say(" + 1");
                }
                text.say(" WHERE ");
                text.condition(wanted);
            }
            Self::Delete { table, wanted } => {
                text.say("DELETE FROM ");
                text.name(table);
                text.say(" WHERE ");
                text.condition(wanted);
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLUMNS: Columns = &[("id", "id"), ("code", "sku_code")];

    fn wanted() -> Where {
        Where::All(vec![
            Where::OneOf("site", vec![Cell::Int(1), Cell::Int(2)]),
            Where::is("owner", Cell::Null),
            Where::Word(vec!["sku_code", "note"], "50%".to_owned()),
        ])
    }

    #[test]
    fn values_are_never_in_the_words() {
        let mut select = Select::new("wms.goods", COLUMNS, wanted());
        select.order = vec![("sku_code", true), ("id", true)];
        select.limit = Some(20);
        let text = Read::Rows(select).text(Kind::Postgres);
        assert_eq!(
            text.sql,
            r#"SELECT "id" AS "id", "sku_code" AS "code" FROM "wms"."goods" WHERE ("site" = ANY ($1) AND "owner" IS NULL AND ("sku_code" LIKE $2 ESCAPE '!' OR "note" LIKE $3 ESCAPE '!')) ORDER BY "sku_code" DESC, "id" DESC LIMIT 20"#
        );
        assert_eq!(text.with.len(), 3);
        assert_eq!(text.with.last(), Some(&Cell::Text("%50!%%".to_owned())));
    }

    #[cfg(feature = "mysql")]
    #[test]
    fn each_kind_has_its_own_way_of_writing() {
        let mut select = Select::new("goods", COLUMNS, wanted());
        select.locks = true;
        let text = Read::Rows(select).text(Kind::Mysql);
        assert_eq!(
            text.sql,
            "SELECT `id` AS `id`, `sku_code` AS `code` FROM `goods` WHERE (`site` IN (?, ?) AND `owner` IS NULL AND (`sku_code` LIKE ? ESCAPE '!' OR `note` LIKE ? ESCAPE '!')) FOR UPDATE"
        );
        assert_eq!(text.with.len(), 4);
        let price = Cell::Decimal("1.50".parse().unwrap_or_default());
        let mut text = Text::new(Kind::Mysql);
        text.condition(&Where::AtLeast("price", price));
        assert_eq!(text.sql, "`price` >= CAST(? AS DECIMAL(65,30))");
    }

    #[test]
    fn what_is_empty_is_neither_one_of_some_nor_known_to_be_none() {
        let empty = |_: &str| Cell::Null;
        let one = Where::OneOf("site", vec![Cell::Int(1)]);
        assert_eq!(one.holds(&empty), None);
        assert_eq!(one.clone().not().holds(&empty), Some(true));
        assert_eq!(
            Where::Any(vec![one.clone(), Where::Always]).holds(&empty),
            Some(true)
        );
        assert_eq!(Where::All(vec![one, Where::Always]).holds(&empty), None);
    }
}
