use serde_json::{Value, json};

use crate::question::At;

/// Why a question is not asked at all: said before the database is touched.
#[derive(Debug, PartialEq)]
pub struct Wrong {
    code: &'static str,
    why: String,
    at: Option<At>,
    /// What there is too much of: what, how much, and how much there may be.
    much: Option<(&'static str, usize, usize)>,
}

impl Wrong {
    pub fn new(why: impl Into<String>) -> Self {
        Self {
            code: "question_invalid",
            why: why.into(),
            at: None,
            much: None,
        }
    }
    pub fn at(at: At, why: impl Into<String>) -> Self {
        Self {
            at: Some(at),
            ..Self::new(why)
        }
    }
    pub fn with(code: &'static str, why: impl Into<String>) -> Self {
        Self {
            code,
            ..Self::new(why)
        }
    }
    /// `what`: one of those of [`crate::Limits`].
    pub fn too_large(what: &'static str, is: usize, most: usize) -> Self {
        let of = match what {
            "depth" => "levels one within the other",
            "fields" => "fields",
            "asks" => "addresses asked for it",
            _ => "records",
        };
        Self {
            much: Some((what, is, most)),
            ..Self::with(
                "question_too_large",
                format!(
                    "the question comes to {is} {of}, and one may have {most}: ask for less at once"
                ),
            )
        }
    }

    /// As one of the `errors` of an answer; `text` is the question, to say the line.
    pub fn json(&self, text: &str) -> Value {
        let mut all = json!({"message": self.why, "extensions": {"code": self.code}});
        if let Some((what, is, most)) = self.much {
            all["extensions"]["values"] = json!({"what": what, "is": is, "most": most});
        }
        if let Some(before) = self.at.and_then(|at| text.get(..at)) {
            let line = before.matches('\n').count() + 1;
            let column = before
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count()
                + 1;
            all["locations"] = json!([{"line": line, "column": column}]);
        }
        all
    }
}
