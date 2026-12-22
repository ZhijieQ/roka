use serde::{Deserialize, Deserializer};
use serde_json::{Value as Json, json};

use crate::Schema;

/// One field of a change: left out, what there is stays; `null` empties it; anything else takes its place. An `Option`
/// cannot tell the first two apart. It is written with `#[serde(default)]`, and `#[derive(Schema)]` holds one to it.
///
/// ```
/// # use roka_core::Edit;
/// # #[derive(serde::Deserialize)]
/// # struct Changed { #[serde(default)] about: Edit<String> }
/// let mut about = "Of oak".to_owned();
/// serde_json::from_str::<Changed>("{}")?.about.onto_text(&mut about);
/// assert_eq!(about, "Of oak");
/// serde_json::from_str::<Changed>(r#"{"about": null}"#)?.about.onto_text(&mut about);
/// assert_eq!(about, "");
/// # Ok::<_, serde_json::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit<T>(Option<Option<T>>);

impl<T> Edit<T> {
    /// What is said of it: nothing, that it is empty from now on, or what it is.
    pub fn said(self) -> Option<Option<T>> {
        self.0
    }

    /// Puts it where it belongs, in a field that may be empty.
    pub fn onto(self, now: &mut Option<T>) {
        if let Some(is) = self.0 {
            *now = is;
        }
    }
}

impl Edit<String> {
    /// The same for a text that is kept as an empty one, not as none.
    pub fn onto_text(self, now: &mut String) {
        if let Some(is) = self.0 {
            *now = is.unwrap_or_default();
        }
    }
}

impl<T> Default for Edit<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Edit<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Option::deserialize(from).map(|is| Self(Some(is)))
    }
}

impl<T: Schema> Schema for Edit<T> {
    const OPTIONAL: bool = true;
    fn schema() -> Json {
        json!({"anyOf": [T::schema(), {"type": "null"}]})
    }
}
