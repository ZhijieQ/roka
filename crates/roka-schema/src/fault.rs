use serde::{Deserialize, Serialize};

/// What is wrong with one field of what was sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// Such as `lines.0.quantity`.
    pub field: String,
    /// `required`, `invalid`, `too_long`, `too_short`, `too_large`, `too_small` or `unknown`.
    pub code: String,
    /// What was given there, where it is told to somebody who does not see it before him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
}

impl Fault {
    pub fn new(field: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            code: code.into(),
            given: None,
        }
    }
}
