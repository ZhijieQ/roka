//! What the program itself says to people (letters, notices) in their language. Each text has a key (`roka.letter.recover.subject`)
//! and a text for each language, with `{name}` where something goes in. Roka brings its own in English and Chinese; a system adds
//! its own, and puts its words in place of Roka's under the same key. What somebody gets is in the language of his account, else in
//! the one he asked in, else in the deployment's (APP_LANGUAGE); a key that has no text there is said in English, and where there is
//! none at all, as the key itself, so that it is seen at once. Every text may say `{system}`: what the system is called, the words of
//! [`SYSTEM`], which are its own name where it has none.

use std::{borrow::Cow, collections::HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::To;

/// Something to say, in words that are chosen when it is known to whom: words of a key, or as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Text {
    /// As it is, in whatever language it was written.
    Plain(String),
    /// The words of a key, with what goes into them.
    Words {
        key: String,
        with: Map<String, Json>,
    },
}

impl Text {
    /// The words of `key`, with what goes in where they say `{name}`: `json!({"order": id})`.
    pub fn words(key: impl Into<String>, with: Json) -> Self {
        let with = if let Json::Object(all) = with {
            all
        } else {
            Map::new()
        };
        Self::Words {
            key: key.into(),
            with,
        }
    }

    /// To somebody: in his language, and with the moments, days and amounts in it ([`Text::moment`]) as he reads them.
    pub fn say<'a>(&self, words: &Words, to: impl Into<To<'a>>) -> String {
        match self {
            Self::Plain(text) => text.clone(),
            Self::Words { key, with } => {
                let to = to.into();
                words.say(to.language, key, &words.written(&to, with))
            }
        }
    }

    /// To somebody, as HTML: the text of the key is HTML already, what goes into it is escaped, words as they are are escaped
    /// whole. Who sends a name like `<b>` gets it shown, not obeyed.
    pub fn say_html<'a>(&self, words: &Words, to: impl Into<To<'a>>) -> String {
        match self {
            Self::Plain(text) => escape(text),
            Self::Words { key, with } => {
                let to = to.into();
                let system = Json::String(words.system(to.language));
                let with = std::iter::once((&"system".to_owned(), &system))
                    .chain(&words.written(&to, with))
                    .map(|(n, v)| {
                        let v = v.as_str().map_or_else(|| v.to_string(), escape);
                        (n.clone(), Json::String(v))
                    })
                    .collect();
                words.say(to.language, key, &with)
            }
        }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::Plain(text)
    }
}
impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::Plain(text.to_owned())
    }
}

/// All texts of the program, by language and key.
#[derive(Clone, Debug)]
pub struct Words {
    by: HashMap<Cow<'static, str>, HashMap<Cow<'static, str>, Cow<'static, str>>>,
    /// The deployment's: APP_LANGUAGE.
    usual: String,
}

/// The key of what the system is called, as people know it: a shop is not known to its customers by the name of its program.
pub const SYSTEM: &str = "roka.system";

/// The language of the texts that every key has.
const LAST: &str = "en";

impl Default for Words {
    fn default() -> Self {
        Self::new(LAST)
    }
}

impl Words {
    /// Roka's own, for a deployment whose people mostly speak `usual`.
    pub fn new(usual: &str) -> Self {
        let mut words = Self {
            by: HashMap::new(),
            usual: usual.to_owned(),
        };
        words.add("en", crate::words_of_roka::ENGLISH);
        words.add("zh", crate::words_of_roka::CHINESE);
        words
    }

    /// Texts in a language (`zh`, `pt-BR`), in the place of any there were under the same keys.
    pub fn add(&mut self, language: &'static str, texts: &'static [(&'static str, &'static str)]) {
        let there = self.by.entry(Cow::Borrowed(language)).or_default();
        for (key, text) in texts {
            there.insert(Cow::Borrowed(key), Cow::Borrowed(text));
        }
    }

    /// Its name where no text of [`SYSTEM`] says another.
    pub fn named(&mut self, system: &'static str) {
        let last = self.by.entry(Cow::Borrowed(LAST)).or_default();
        let name = last.entry(Cow::Borrowed(SYSTEM));
        name.or_insert(Cow::Borrowed(system));
    }

    /// What the system is called in a language.
    pub fn system(&self, language: &str) -> String {
        self.say(language, SYSTEM, &Map::new())
    }

    /// The languages there are texts in.
    pub fn languages(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.by.keys().map(|l| l.as_ref()).collect();
        all.sort_unstable();
        all
    }

    pub fn usual(&self) -> &str {
        &self.usual
    }

    /// Of the languages somebody would have, in his order, the first there are texts in, else the deployment's. `pt-BR` is
    /// `pt` where there is no `pt-BR`.
    pub fn pick<'a>(&'a self, wanted: impl IntoIterator<Item = &'a str>) -> &'a str {
        for one in wanted {
            if let Some((known, _)) = self.by.get_key_value(one) {
                return known;
            }
            let first = one.split('-').next().unwrap_or(one);
            if let Some((known, _)) = self.by.get_key_value(first) {
                return known;
            }
        }
        &self.usual
    }

    /// Whether there are texts in this language.
    pub fn knows(&self, language: &str) -> bool {
        self.by.contains_key(language)
    }

    /// The text of a key in a language, with what goes in put in.
    pub fn say(&self, language: &str, key: &str, with: &Map<String, Json>) -> String {
        let text = [
            language,
            language.split('-').next().unwrap_or(language),
            &self.usual,
            LAST,
        ]
        .iter()
        .find_map(|l| self.by.get(*l)?.get(key));
        let Some(text) = text else {
            return key.to_owned();
        };
        if key != SYSTEM && !with.contains_key("system") && text.contains("{system}") {
            let mut with = with.clone();
            with.insert("system".to_owned(), Json::String(self.system(language)));
            return fill(text, &with);
        }
        fill(text, with)
    }

    /// Whether a key has a text in a language, not counting those it falls back to.
    pub fn has(&self, language: &str, key: &str) -> bool {
        self.by.get(language).is_some_and(|t| t.contains_key(key))
    }
}

/// Text as HTML shows it.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `{name}` becomes what is given under that name; `{{` and `}}` are braces.
fn fill(text: &str, with: &Map<String, Json>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if rest[at..].starts_with("{{") || rest[at..].starts_with("}}") {
            out.push_str(&rest[at..=at]);
            rest = &after[1..];
            continue;
        }
        match (rest.as_bytes()[at], after.find('}')) {
            (b'{', Some(end)) => {
                let name = &after[..end];
                match with.get(name) {
                    Some(Json::String(s)) => out.push_str(s),
                    Some(Json::Null) | None => {}
                    Some(other) => out.push_str(&other.to_string()),
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[at..=at]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// What a language tag of a person's choice may be: `zh`, `en-GB`, `zh-Hant-TW`.
pub fn is_language(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 35
        && tag.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// The languages a request asks for, best first: `Accept-Language: zh-CN,zh;q=0.9,en;q=0.8`.
pub fn asked(header: &str) -> Vec<String> {
    let mut all: Vec<(f32, usize, String)> = header
        .split(',')
        .take(10)
        .enumerate()
        .filter_map(|(nth, one)| {
            let mut parts = one.split(';');
            let tag = parts.next()?.trim();
            let weight = parts
                .find_map(|p| p.trim().strip_prefix("q="))
                .map_or(Some(1.0), |q| q.parse::<f32>().ok())?;
            (is_language(tag) && weight > 0.0).then(|| (weight, nth, tag.to_owned()))
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    all.into_iter().map(|(_, _, tag)| tag).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_key_in_his_language_else_the_deployments_else_english_else_itself() {
        let mut words = Words::new("de");
        words.add("de", &[("x.hello", "Hallo {name}")]);
        words.add("en", &[("x.hello", "Hello {name}"), ("x.only", "only {n}")]);
        words.add("pt-BR", &[("x.hello", "Olá {name}")]);
        let with = |v: Json| v.as_object().cloned().unwrap();
        let ann = with(json!({"name": "Ann"}));
        assert_eq!(words.say("pt-BR", "x.hello", &ann), "Olá Ann");
        assert_eq!(words.say("fr", "x.hello", &ann), "Hallo Ann");
        assert_eq!(words.say("pt", "x.only", &with(json!({"n": 3}))), "only 3");
        assert_eq!(words.say("de", "x.none", &ann), "x.none");
        assert_eq!(words.pick(["fr", "pt-PT", "en"]), "en");
        assert_eq!(words.pick(["zh-CN"]), "zh");
        assert_eq!(words.pick(["fr"]), "de");
    }

    #[test]
    fn what_the_system_is_called_goes_into_every_text() {
        let mut words = Words::new("en");
        words.add("en", &[("x.hi", "Hello from {system}")]);
        words.add("zh", &[("x.hi", "{system}：你好"), (SYSTEM, "灯具 <店>")]);
        words.named("lamps");
        let hi = Text::words("x.hi", json!({}));
        assert_eq!(hi.say(&words, "en"), "Hello from lamps");
        assert_eq!(hi.say(&words, "zh"), "灯具 <店>：你好");
        assert_eq!(hi.say_html(&words, "zh"), "灯具 &lt;店&gt;：你好");
    }

    #[test]
    fn what_goes_in_and_braces() {
        let with = json!({"a": "1", "b": null}).as_object().cloned().unwrap();
        assert_eq!(fill("{a}-{b}-{c} {{x}} {", &with), "1-- {x} {");
        assert_eq!(fill("}{a", &with), "}{a");
    }

    #[test]
    fn what_goes_into_html_is_escaped() {
        let mut words = Words::new("en");
        words.add("en", &[("x.hi", "<p>Hello {name}</p>")]);
        let hi = Text::words("x.hi", json!({"name": "<script>&"}));
        assert_eq!(
            hi.say_html(&words, "en"),
            "<p>Hello &lt;script&gt;&amp;</p>"
        );
        assert_eq!(Text::from("a < b").say_html(&words, "en"), "a &lt; b");
    }

    #[test]
    fn languages_a_request_asks_for() {
        assert_eq!(
            asked("en;q=0.8, zh-CN,zh;q=0.9, *;q=0.5, x;q=0"),
            ["zh-CN", "zh", "en"]
        );
        assert!(asked("<script>").is_empty());
        assert!(is_language("zh-Hant-TW") && !is_language("zh_CN") && !is_language(""));
    }

    #[test]
    fn roka_says_everything_in_both_its_languages() {
        let words = Words::default();
        for (key, _) in crate::words_of_roka::ENGLISH {
            assert!(words.has("zh", key), "{key} has no Chinese");
        }
        for (key, _) in crate::words_of_roka::CHINESE {
            assert!(words.has("en", key), "{key} has no English");
        }
    }
}
