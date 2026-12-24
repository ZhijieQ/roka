use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// What is wrong with one field of what was sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// Such as `lines.0.quantity`.
    pub field: String,
    /// `required`, `invalid`, `unknown`, or how a bound was not kept: `too_long` and `too_large` tell the `most`, `too_short` and
    /// `too_small` the `least`.
    pub code: String,
    /// What was given there, where it is told to somebody who does not see it before him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    /// What is told with the code, by name: what a page puts into its words for it.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub values: Map<String, Value>,
}

impl Fault {
    pub fn new(field: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            code: code.into(),
            given: None,
            values: Map::new(),
        }
    }
    /// With this told beside its code: the bound that was not kept.
    #[must_use]
    pub fn telling(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.values.insert(name.to_owned(), value.into());
        self
    }
}
