use serde_json::{Value as Json, json};

use super::{LARGEST, MOST_COUNTED, USUAL, wrong};
use crate::Result;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leafing {
    pub page: Option<i64>,
    pub size: i64,
    pub cursor: Option<String>,
    pub count: bool,
}

impl Default for Leafing {
    fn default() -> Self {
        Self {
            page: Some(1),
            size: USUAL,
            cursor: None,
            count: false,
        }
    }
}

impl Leafing {
    pub const NAMES: [&'static str; 5] = ["page", "page_size", "limit", "cursor", "count"];

    pub fn hears(&mut self, name: &str, said: &str) -> Result<bool> {
        let number = |most: i64| {
            let n = said.parse::<i64>().ok();
            let n = n.filter(|n| (1..=most).contains(n));
            n.ok_or_else(|| wrong(name))
        };
        match name {
            "page" => self.page = Some(number(MOST_COUNTED)?),
            "page_size" => self.size = number(LARGEST)?,
            "limit" => (self.page, self.size) = (None, number(LARGEST)?),
            "cursor" => (self.page, self.cursor) = (None, Some(said.to_owned())),
            "count" => self.count = matches!(said, "1" | "true"),
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn within_reach(mut self) -> Result<Self> {
        let too_far = |page: i64| (page - 1) * self.size >= MOST_COUNTED;
        if self.page.is_some_and(too_far) {
            return Err(wrong("page"));
        }
        self.count |= self.page == Some(1);
        Ok(self)
    }

    pub fn parameters() -> Vec<Json> {
        vec![
            parameter(
                "page",
                json!({"type": "integer", "minimum": 1}),
                "From 1 on. For tables people leaf through.",
            ),
            parameter(
                "count",
                json!({"type": "boolean"}),
                "With page: say how many there are (total). The first page always does; counting costs more than a page.",
            ),
            parameter(
                "page_size",
                json!({"type": "integer", "minimum": 1, "maximum": LARGEST}),
                format!("{USUAL} where nothing is said."),
            ),
            parameter(
                "limit",
                json!({"type": "integer", "minimum": 1, "maximum": LARGEST}),
                "Instead of pages: so many, and a cursor for what comes after.",
            ),
            parameter(
                "cursor",
                json!({"type": "string"}),
                "The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.",
            ),
        ]
    }
}

pub fn parameter(name: &str, schema: Json, about: impl Into<String>) -> Json {
    json!({"name": name, "in": "query", "schema": schema, "description": about.into()})
}

pub fn filter_parameter(name: &str, what: &str, ranged: bool, optional: bool, more: &str) -> Json {
    let ends = if ranged {
        ", or `from..to` with both ends"
    } else {
        ""
    };
    let empty = if optional {
        " Nothing for those without it, `!` for those with one."
    } else {
        ""
    };
    parameter(
        name,
        json!({"type": "string"}),
        format!(
            "{what}, several with commas between{ends}; with `!` before each, none of them.{empty}{more}"
        ),
    )
}
