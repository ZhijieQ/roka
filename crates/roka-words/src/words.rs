use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
};

use anyhow::anyhow;
use roka_core::{Caller, Context, Result, secret_of};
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

    /// With the secrets in it ([`roka_core::Secret`]) readable: right before it goes out, and never kept.
    pub fn revealed(&self, cx: &Context) -> Result<Self> {
        let Self::Words { key, with } = self else {
            return Ok(self.clone());
        };
        let mut open = Map::new();
        for (name, value) in with {
            let value = match secret_of(value) {
                Some(secret) => Json::String(cx.reveal(&secret)?),
                None => value.clone(),
            };
            open.insert(name.clone(), value);
        }
        Ok(Self::Words {
            key: key.clone(),
            with: open,
        })
    }

    #[must_use]
    pub fn veiled(&self) -> Self {
        let Self::Words { key, with } = self else {
            return self.clone();
        };
        let veil = |value: &Json| match secret_of(value) {
            Some(_) => Json::from("…"),
            None => value.clone(),
        };
        let with = with.iter().map(|(name, value)| (name.clone(), veil(value)));
        Self::Words {
            key: key.clone(),
            with: with.collect(),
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

    /// What it lacks before it can be said to everybody, while the system is made: a text of its key in each language the system has
    /// words in.
    pub fn is_whole(&self, words: &Words) -> Result<()> {
        let Self::Words { key, with } = self else {
            return Ok(());
        };
        for text in with.values().filter_map(crate::written::inner) {
            text.is_whole(words)?;
        }
        let lacks = words.lacking(key);
        if lacks.is_empty() {
            return Ok(());
        }
        Err(anyhow!(
            "there is no text of {key} in {}: App::words",
            lacks.join(", ")
        )
        .into())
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
    /// The languages the system itself has words in.
    spoken: BTreeSet<String>,
    /// The keys the system gave a text, with the language.
    given: BTreeSet<(String, String)>,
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
            spoken: BTreeSet::new(),
            given: BTreeSet::new(),
        };
        words.add("en", crate::words_of_roka::ENGLISH);
        words.add("zh", crate::words_of_roka::CHINESE);
        words
    }

    pub(crate) fn add(
        &mut self,
        language: &'static str,
        texts: &'static [(&'static str, &'static str)],
    ) {
        let there = self.by.entry(Cow::Borrowed(language)).or_default();
        for (key, text) in texts {
            there.insert(Cow::Borrowed(key), Cow::Borrowed(text));
        }
    }

    /// Texts of the system as JSON, by key and then by language, in the place of Roka's under the same keys:
    /// `{"orders.paid": {"en": "It is paid", "zh": "付好了"}}`. A key has one text in a language: a second is refused.
    pub fn read(&mut self, texts: &str) -> std::result::Result<(), String> {
        let texts: BTreeMap<String, BTreeMap<String, String>> = serde_json::from_str(texts)
            .map_err(|wrong| {
                format!("the words of the system are no texts by key and language: {wrong}")
            })?;
        for (key, by) in texts {
            for (language, text) in by {
                if !self.given.insert((language.clone(), key.clone())) {
                    return Err(format!("two parts of the system say {key} in {language}"));
                }
                let there = self.by.entry(Cow::Owned(language.clone())).or_default();
                there.insert(Cow::Owned(key.clone()), Cow::Owned(text));
                self.spoken.insert(language);
            }
        }
        Ok(())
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

    /// The language to speak to somebody in: the one he chose, else the first his request asks for that there are words in, else the
    /// deployment's.
    pub fn for_caller<'a>(&'a self, caller: &'a Caller) -> &'a str {
        let wanted = caller.language.iter().chain(&caller.origin.languages);
        self.pick(wanted.map(String::as_str))
    }

    /// Whether there are texts in this language.
    pub fn knows(&self, language: &str) -> bool {
        self.by.contains_key(language)
    }

    /// The text of a key in a language, with what goes in put in.
    pub fn say(&self, language: &str, key: &str, with: &Map<String, Json>) -> String {
        let found = [
            language,
            language.split('-').next().unwrap_or(language),
            &self.usual,
            LAST,
        ]
        .iter()
        .find_map(|l| Some((*l, self.by.get(*l)?.get(key)?)));
        // The words are counted as the language they are in does it, not as the one asked for.
        let Some((language, text)) = found else {
            return key.to_owned();
        };
        if key != SYSTEM && !with.contains_key("system") && text.contains("{system}") {
            let mut with = with.clone();
            with.insert("system".to_owned(), Json::String(self.system(language)));
            return fill(text, &with, language);
        }
        fill(text, with, language)
    }

    /// What is wrong with the texts as they are written, so that it is known before one of them is said to anybody.
    pub fn faults(&self) -> Vec<String> {
        let mut all = Vec::new();
        for (language, texts) in &self.by {
            for (key, text) in texts {
                let fault = match parts(text) {
                    Ok(parts) if key == LETTER && !parts.contains(&Piece::Name("body")) => {
                        "it has no {body}, where what a letter says goes"
                    }
                    Ok(_) => continue,
                    Err(fault) => fault,
                };
                all.push(format!("{key} in {language}: {fault}"));
            }
        }
        all.sort_unstable();
        all
    }

    /// The languages a key has no text in, of those the system has words in (the deployment's, where it has none of its own): people
    /// would be told it in another, or by the key itself. Of a key of Roka's own none is: it is in English where nobody put it in theirs.
    pub fn lacking(&self, key: &str) -> Vec<&str> {
        if key.starts_with("roka.") {
            return Vec::new();
        }
        let mut all: Vec<&str> = self.spoken.iter().map(String::as_str).collect();
        if all.is_empty() {
            all.push(&self.usual);
        }
        all.retain(|language| !self.has(language, key));
        all
    }
    /// Whether a key has a text in any language.
    pub fn knows_key(&self, key: &str) -> bool {
        self.by.values().any(|texts| texts.contains_key(key))
    }

    /// Whether a key has a text in a language, not counting those it falls back to.
    pub fn has(&self, language: &str, key: &str) -> bool {
        self.by.get(language).is_some_and(|t| t.contains_key(key))
    }
}

/// The key of what every letter with HTML looks like, with `{body}` where its own goes.
pub const LETTER: &str = "roka.letter.html";

/// Text as HTML shows it.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A text taken apart.
#[derive(Debug, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Name(&'a str),
    /// Words by how many: for each case (`=0`, `one`, `other`) its text, in which `#` is the number.
    Plural(&'a str, Vec<(&'a str, &'a str)>),
}

const CASES: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

/// `{name}` is what is given under that name, `{{` and `}}` are braces.
fn parts(text: &str) -> std::result::Result<Vec<Piece<'_>>, &'static str> {
    let mut all = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        all.push(Piece::Text(&rest[..at]));
        rest = &rest[at..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            all.push(Piece::Text(&rest[..1]));
            rest = &rest[2..];
            continue;
        }
        let (within, after) = braced(rest)?;
        all.push(match within.split_once(',') {
            None => Piece::Name(within),
            Some((name, how)) => {
                let how = how.trim_start().strip_prefix("plural,");
                let how =
                    how.ok_or("what stands behind a name and a comma is plural, and its cases")?;
                Piece::Plural(name.trim(), cases(how)?)
            }
        });
        rest = after;
    }
    all.push(Piece::Text(rest));
    Ok(all)
}

/// What is within the brace a text begins with, and what comes after the one that closes it.
fn braced(text: &str) -> std::result::Result<(&str, &str), &'static str> {
    let mut deep = 0_usize;
    for (at, c) in text.char_indices() {
        match c {
            '{' => deep += 1,
            '}' if deep == 1 => return Ok((&text[1..at], &text[at + 1..])),
            '}' if deep > 1 => deep -= 1,
            '}' => {
                return Err("a brace closes that was not opened; a brace itself is written twice");
            }
            _ => {}
        }
    }
    Err("a brace is not closed; a brace itself is written twice")
}

/// `one {# day} other {# days}`, taken apart.
fn cases(how: &str) -> std::result::Result<Vec<(&str, &str)>, &'static str> {
    let mut all = Vec::new();
    let mut rest = how.trim();
    while let Some(at) = rest.find('{') {
        let case = rest[..at].trim();
        let exact = case
            .strip_prefix('=')
            .is_some_and(|n| n.parse::<u64>().is_ok());
        if !exact && !CASES.contains(&case) {
            return Err(
                "a case of a plural is =0 or another number, zero, one, two, few, many or other",
            );
        }
        let (within, after) = braced(&rest[at..])?;
        parts(within)?;
        all.push((case, within));
        rest = after.trim();
    }
    if !rest.is_empty() || !all.iter().any(|(case, _)| *case == "other") {
        return Err("a plural ends with the case other");
    }
    Ok(all)
}

/// Which case a language has for a number of whole things. Those of whom nothing is said here count as English does: one, and all else.
fn case_of(language: &str, n: u64) -> &'static str {
    let (tens, ones) = (n % 100, n % 10);
    let few = (2..=4).contains(&ones) && !(12..=14).contains(&tens);
    match language.split('-').next().unwrap_or(language) {
        "zh" | "ja" | "ko" | "vi" | "th" | "id" | "ms" => "other",
        "fr" | "pt" | "hi" | "fa" if n < 2 => "one",
        "ru" | "uk" | "be" | "sr" | "hr" | "bs" if few => "few",
        "ru" | "uk" | "be" if ones == 1 && tens != 11 => "one",
        "ru" | "uk" | "be" => "many",
        "sr" | "hr" | "bs" if ones == 1 && tens != 11 => "one",
        "sr" | "hr" | "bs" => "other",
        "pl" if few => "few",
        "pl" if n != 1 => "many",
        "cs" | "sk" if (2..=4).contains(&n) => "few",
        _ if n == 1 => "one",
        _ => "other",
    }
}

/// A text with what goes in put in. One that is not written right is shown as it is.
fn fill(text: &str, with: &Map<String, Json>, language: &str) -> String {
    let Ok(parts) = parts(text) else {
        return text.to_owned();
    };
    let given = |name: &str| match with.get(name) {
        Some(Json::String(s)) => s.clone(),
        Some(Json::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    let mut out = String::with_capacity(text.len());
    for part in parts {
        match part {
            Piece::Text(text) => out.push_str(text),
            Piece::Name(name) => out.push_str(&given(name)),
            Piece::Plural(name, cases) => {
                let number = given(name);
                let case = number.parse().map_or("other", |n| case_of(language, n));
                let exact = format!("={number}");
                let of = |wanted: &str| cases.iter().find(|(case, _)| *case == wanted);
                let words = of(&exact).or_else(|| of(case)).or_else(|| of("other"));
                if let Some((_, words)) = words {
                    out.push_str(&fill(&words.replace('#', &number), with, language));
                }
            }
        }
    }
    out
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
        assert_eq!(fill("{a}-{b}-{c} {{x}}", &with, "en"), "1-- {x}");
        assert_eq!(fill("}{a", &with, "en"), "}{a");
    }

    #[test]
    fn how_many_there_are_decides_the_words() {
        let mut words = Words::new("en");
        const DAYS: &str = "{n, plural, =0 {today} one {in # day} other {in # days}} at {at}";
        words.add(
            "en",
            &[
                ("x.days", DAYS),
                ("x.only", "{n, plural, one {# file} other {# files}}"),
            ],
        );
        words.add("zh", &[("x.days", "{n, plural, other {# 天后}} {at}")]);
        const RUSSIAN: &str = "{n, plural, one {# день} few {# дня} many {# дней} other {# дня}}";
        words.add("ru", &[("x.days", RUSSIAN)]);
        let said = |language: &str, n: u64| {
            Text::words("x.days", json!({"n": n, "at": "9:00"})).say(&words, language)
        };
        let all: Vec<_> = [0, 1, 2].map(|n| said("en", n)).into();
        assert_eq!(
            all,
            ["today at 9:00", "in 1 day at 9:00", "in 2 days at 9:00"]
        );
        assert_eq!(said("zh", 1), "1 天后 9:00");
        let all: Vec<_> = [1, 3, 5, 11, 21, 22].map(|n| said("ru", n)).into();
        assert_eq!(
            all,
            ["1 день", "3 дня", "5 дней", "11 дней", "21 день", "22 дня"]
        );
        // English words are counted as in English, whoever reads them.
        let only = Text::words("x.only", json!({"n": 1}));
        assert_eq!(only.say(&words, "zh"), "1 file");
        assert!(words.faults().is_empty());
        words.add(
            "en",
            &[
                ("x.a", "{n, plural, one {a}}"),
                ("x.b", "{n"),
                ("x.c", "{n, plural, some {a} other {b}}"),
            ],
        );
        let faults = words.faults();
        assert_eq!(faults.len(), 3, "{faults:?}");
        assert!(
            faults[0].starts_with("x.a in en: a plural ends"),
            "{faults:?}"
        );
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
