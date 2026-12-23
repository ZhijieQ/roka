//! What waits to go out and is nobody's to read on the way: a link that lets somebody in, a code. A task is kept until it is done, and
//! in every copy of the database made meanwhile, so it holds this sealed.

use std::fmt;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::{Context, Result};

/// Where it stands in what goes into a text.
pub const SEALED: &str = "$sealed";
/// How it is shown to anybody but the one it goes to.
pub const HIDDEN: &str = "••••";

/// Words sealed until they go out: made by [`Context::secret`], read by [`Context::reveal`]. It can be kept in a task, and be what
/// goes into a text (`roka_words::Text`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    #[serde(rename = "$sealed")]
    sealed: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(HIDDEN)
    }
}

impl Context {
    pub fn secret(&self, words: &str) -> Result<Secret> {
        let sealed = self.keys.lend(SEALED, words.as_bytes())?;
        Ok(Secret { sealed })
    }

    /// The words, for whoever sends them on their way now.
    pub fn reveal(&self, secret: &Secret) -> Result<String> {
        let words = self.keys.back(SEALED, &secret.sealed);
        let words = words.and_then(|words| String::from_utf8(words).ok());
        Ok(words.ok_or_else(|| anyhow!("what was sealed cannot be opened: its key is gone"))?)
    }
}

/// The one a value is.
pub fn secret_of(value: &Json) -> Option<Secret> {
    let only = value.as_object().filter(|o| o.len() == 1)?;
    let sealed = only.get(SEALED)?.as_str()?.to_owned();
    Some(Secret { sealed })
}

/// The same with every secret in it as `••••`: for whoever looks at what waits.
pub fn hide(value: &mut Json) {
    if secret_of(value).is_some() {
        *value = Json::String(HIDDEN.to_owned());
        return;
    }
    match value {
        Json::Array(all) => all.iter_mut().for_each(hide),
        Json::Object(all) => all.values_mut().for_each(hide),
        Json::Null | Json::Bool(_) | Json::Number(_) | Json::String(_) => {}
    }
}
