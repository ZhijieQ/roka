use serde::{Deserialize, Deserializer};
use serde_json::{Value as Json, json};

use crate::{EMPTIES, Schema};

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

    pub(crate) fn as_said(&self) -> Option<&Option<T>> {
        self.0.as_ref()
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
        json!({"anyOf": [T::schema(), {"type": "null"}], EMPTIES: true})
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use super::Edit;

    #[derive(serde::Deserialize)]
    struct Changed {
        #[serde(default)]
        about: Edit<String>,
    }

    #[test]
    fn left_out_stays_null_empties_and_a_value_takes_its_place() {
        let after = |sent: &str| {
            let sent = || serde_json::from_str::<Changed>(sent).unwrap().about;
            let (mut may_be_none, mut text) = (Some("Of oak".to_owned()), "Of oak".to_owned());
            sent().onto(&mut may_be_none);
            sent().onto_text(&mut text);
            (may_be_none, text)
        };
        let both = |is: &str| (Some(is.to_owned()), is.to_owned());
        assert_eq!(after("{}"), both("Of oak"));
        assert_eq!(after(r#"{"about": null}"#), (None, String::new()));
        assert_eq!(after(r#"{"about": "Of ash"}"#), both("Of ash"));
    }
}
