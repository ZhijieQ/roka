use std::cmp::Ordering;

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::{
    schemas::{self, same},
    wrong::{Kind, Read, wrong},
};

const DEEPEST: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Attribute {
    pub schema: Option<String>,
    pub name: String,
    pub sub: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Eq,
    Ne,
    Co,
    Sw,
    Ew,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Test {
    There,
    Is(Op, Value),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Filter {
    All(Vec<Filter>),
    Any(Vec<Filter>),
    Not(Box<Filter>),
    One {
        at: Attribute,
        within: Option<Box<Filter>>,
        test: Test,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Path {
    pub at: Attribute,
    pub within: Option<Filter>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Open,
    Shut,
    Begin,
    End,
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let mark = match first {
            '(' => Some(Token::Open),
            ')' => Some(Token::Shut),
            '[' => Some(Token::Begin),
            ']' => Some(Token::End),
            _ => None,
        };
        let long = if let Some(mark) = mark {
            found.push(mark);
            1
        } else if first == '"' {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|(_, c)| {
                let ends = *c == '"' && !escaped;
                escaped = *c == '\\' && !escaped;
                ends
            });
            let long = end?.0 + 1;
            found.push(Token::Text(serde_json::from_str(rest.get(..long)?).ok()?));
            long
        } else {
            let end = rest.find(|c: char| c.is_whitespace() || "()[]\"".contains(c));
            let long = end.unwrap_or(rest.len());
            found.push(Token::Word(rest.get(..long)?.to_owned()));
            long
        };
        rest = rest.get(long..)?.trim_start();
    }
    Some(found)
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '$')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_$".contains(c))
}

fn attribute(word: &str) -> Option<Attribute> {
    let is_urn = word
        .get(..4)
        .is_some_and(|start| start.eq_ignore_ascii_case("urn:"));
    let (schema, own) = match word.rsplit_once(':') {
        Some((schema, own)) if is_urn => (Some(schema.to_owned()), own),
        Some(_) => return None,
        None => (None, word),
    };
    let (name, sub) = match own.split_once('.') {
        Some((name, sub)) => (name, Some(sub)),
        None => (own, None),
    };
    (is_name(name) && sub.is_none_or(is_name)).then(|| Attribute {
        schema,
        name: name.to_owned(),
        sub: sub.map(str::to_owned),
    })
}

struct Reading {
    tokens: Vec<Token>,
    at: usize,
}

impl Reading {
    fn next(&mut self) -> Option<Token> {
        let it = self.tokens.get(self.at).cloned();
        self.at += 1;
        it
    }
    fn takes(&mut self, token: &Token) -> bool {
        let is = self.tokens.get(self.at) == Some(token);
        self.at += usize::from(is);
        is
    }
    fn says(&mut self, word: &str) -> bool {
        let is = matches!(self.tokens.get(self.at), Some(Token::Word(it)) if it.eq_ignore_ascii_case(word));
        self.at += usize::from(is);
        is
    }

    fn any(&mut self, deep: usize) -> Option<Filter> {
        self.joined("or", deep, |it, deep| it.all(deep), Filter::Any)
    }
    fn all(&mut self, deep: usize) -> Option<Filter> {
        self.joined("and", deep, |it, deep| it.one(deep), Filter::All)
    }
    fn joined(
        &mut self,
        by: &str,
        deep: usize,
        each: impl Fn(&mut Self, usize) -> Option<Filter>,
        made: impl Fn(Vec<Filter>) -> Filter,
    ) -> Option<Filter> {
        let first = each(self, deep)?;
        let mut all = vec![first];
        while self.says(by) {
            all.push(each(self, deep)?);
        }
        if all.len() == 1 {
            all.pop()
        } else {
            Some(made(all))
        }
    }
    fn one(&mut self, deep: usize) -> Option<Filter> {
        if deep == DEEPEST {
            return None;
        }
        if self.says("not") {
            if !self.takes(&Token::Open) {
                return None;
            }
            let within = self.any(deep + 1)?;
            return self
                .takes(&Token::Shut)
                .then(|| Filter::Not(Box::new(within)));
        }
        if self.takes(&Token::Open) {
            let within = self.any(deep + 1)?;
            return self.takes(&Token::Shut).then_some(within);
        }
        let Some(Token::Word(word)) = self.next() else {
            return None;
        };
        let mut at = attribute(&word)?;
        let within = self.within(deep)?;
        if within.is_some() {
            at.sub = self.sub()?;
            let ends = match self.tokens.get(self.at) {
                None | Some(Token::Shut) => true,
                Some(Token::Word(word)) => {
                    word.eq_ignore_ascii_case("and") || word.eq_ignore_ascii_case("or")
                }
                Some(_) => false,
            };
            if ends {
                return Some(Filter::One {
                    at,
                    within: within.map(Box::new),
                    test: Test::There,
                });
            }
        }
        Some(Filter::One {
            at,
            within: within.map(Box::new),
            test: self.test()?,
        })
    }
    fn within(&mut self, deep: usize) -> Option<Option<Filter>> {
        if !self.takes(&Token::Begin) {
            return Some(None);
        }
        let within = self.any(deep + 1)?;
        self.takes(&Token::End).then_some(Some(within))
    }
    fn sub(&mut self) -> Option<Option<String>> {
        let sub = match self.tokens.get(self.at) {
            Some(Token::Word(word)) => word.strip_prefix('.').map(str::to_owned),
            _ => None,
        };
        self.at += usize::from(sub.is_some());
        match sub {
            Some(sub) if !is_name(&sub) => None,
            other => Some(other),
        }
    }
    fn test(&mut self) -> Option<Test> {
        let Some(Token::Word(word)) = self.next() else {
            return None;
        };
        let op = match word.to_ascii_lowercase().as_str() {
            "pr" => return Some(Test::There),
            "eq" => Op::Eq,
            "ne" => Op::Ne,
            "co" => Op::Co,
            "sw" => Op::Sw,
            "ew" => Op::Ew,
            "gt" => Op::Gt,
            "ge" => Op::Ge,
            "lt" => Op::Lt,
            "le" => Op::Le,
            _ => return None,
        };
        let value = match self.next()? {
            Token::Text(text) => Value::String(text),
            Token::Word(word) => serde_json::from_str(&word)
                .or_else(|_| serde_json::from_str(&word.to_ascii_lowercase()))
                .ok()?,
            _ => return None,
        };
        let fits = match op {
            Op::Eq | Op::Ne => true,
            Op::Co | Op::Sw | Op::Ew => value.is_string(),
            Op::Gt | Op::Ge | Op::Lt | Op::Le => value.is_string() || value.is_number(),
        };
        fits.then_some(Test::Is(op, value))
    }
}

pub(crate) fn filter(text: &str) -> Read<Filter> {
    let read = || {
        let mut it = Reading {
            tokens: tokens(text)?,
            at: 0,
        };
        let filter = it.any(0)?;
        (it.at == it.tokens.len()).then_some(filter)
    };
    read().ok_or_else(|| wrong(Kind::Filter, format!("the filter cannot be read: {text}")))
}

pub(crate) fn path(text: &str) -> Read<Path> {
    let read = || {
        let mut it = Reading {
            tokens: tokens(text)?,
            at: 0,
        };
        let Some(Token::Word(word)) = it.next() else {
            return None;
        };
        let mut at = attribute(&word)?;
        let within = it.within(0)?;
        if within.is_some() {
            at.sub = it.sub()?;
        }
        (it.at == it.tokens.len()).then_some(Path { at, within })
    };
    read().ok_or_else(|| wrong(Kind::Path, format!("the path cannot be read: {text}")))
}

pub(crate) fn get<'a>(of: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    of.get(name)
        .or_else(|| of.iter().find(|(key, _)| same(key, name)).map(|(_, v)| v))
}

fn elements(value: &Value) -> &[Value] {
    match value {
        Value::Array(all) => all,
        one => std::slice::from_ref(one),
    }
}

impl Attribute {
    fn base<'a>(&self, of: &'a Map<String, Value>) -> Option<&'a Map<String, Value>> {
        match &self.schema {
            Some(schema) if !schemas::is_core(schema) => get(of, schema)?.as_object(),
            _ => Some(of),
        }
    }
    fn values<'a>(
        &self,
        of: &'a Map<String, Value>,
        within: Option<&Filter>,
        plain: bool,
    ) -> Vec<&'a Value> {
        let whole = self.schema.as_ref().and_then(|schema| {
            let whole = format!("{schema}:{}", self.name);
            get(of, &whole)
        });
        let found = self
            .base(of)
            .and_then(|base| get(base, &self.name))
            .or(whole);
        let all = found.map(elements).unwrap_or_default().iter();
        all.filter(|one| {
            within.is_none_or(|within| one.as_object().is_some_and(|one| within.holds(one)))
        })
        .filter_map(|one| match (&self.sub, one) {
            (Some(sub), Value::Object(one)) => get(one, sub),
            (Some(_), _) => None,
            (None, Value::Object(its)) if plain => get(its, "value"),
            (None, one) => Some(one),
        })
        .collect()
    }
    fn is_exact(&self) -> bool {
        let last = self.sub.as_deref().unwrap_or(&self.name);
        ["id", "externalId", "$ref"]
            .iter()
            .any(|one| same(one, last))
    }
}

impl Filter {
    pub fn holds(&self, of: &Map<String, Value>) -> bool {
        match self {
            Self::All(all) => all.iter().all(|one| one.holds(of)),
            Self::Any(all) => all.iter().any(|one| one.holds(of)),
            Self::Not(one) => !one.holds(of),
            Self::One { at, within, test } => {
                let within = within.as_deref();
                match test {
                    Test::There => at.values(of, within, false).into_iter().any(is_there),
                    Test::Is(Op::Eq, Value::Null) => {
                        !at.values(of, within, false).into_iter().any(is_there)
                    }
                    Test::Is(Op::Ne, Value::Null) => {
                        at.values(of, within, false).into_iter().any(is_there)
                    }
                    Test::Is(op, given) => {
                        let mut values = at.values(of, within, true).into_iter();
                        let exact = at.is_exact();
                        match op {
                            Op::Ne => !values.any(|value| compares(value, Op::Eq, given, exact)),
                            op => values.any(|value| compares(value, *op, given, exact)),
                        }
                    }
                }
            }
        }
    }
    pub fn names(&self, name: &str) -> bool {
        match self {
            Self::All(all) | Self::Any(all) => all.iter().any(|one| one.names(name)),
            Self::Not(one) => one.names(name),
            Self::One { at, .. } => same(&at.name, name),
        }
    }
    pub fn is_just(&self, name: &str) -> Option<&str> {
        match self {
            Self::One {
                at,
                within: None,
                test: Test::Is(Op::Eq, Value::String(text)),
            } if same(&at.name, name)
                && at.sub.is_none()
                && at.schema.as_deref().is_none_or(schemas::is_core) =>
            {
                Some(text)
            }
            _ => None,
        }
    }
    pub fn as_made(&self) -> Option<Map<String, Value>> {
        match self {
            Self::All(all) => all.iter().try_fold(Map::new(), |mut made, one| {
                made.extend(one.as_made()?);
                Some(made)
            }),
            Self::One {
                at:
                    Attribute {
                        schema: None,
                        name,
                        sub: None,
                    },
                within: None,
                test: Test::Is(Op::Eq, value),
            } => Some(Map::from_iter([(name.clone(), value.clone())])),
            _ => None,
        }
    }
}

fn is_there(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(all) => !all.is_empty(),
        Value::Object(all) => !all.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

fn compares(value: &Value, op: Op, given: &Value, exact: bool) -> bool {
    let ordered = |ordering: Ordering| match op {
        Op::Eq => ordering.is_eq(),
        Op::Gt => ordering.is_gt(),
        Op::Ge => ordering.is_ge(),
        Op::Lt => ordering.is_lt(),
        Op::Le => ordering.is_le(),
        Op::Ne | Op::Co | Op::Sw | Op::Ew => false,
    };
    match (value, given) {
        (Value::Bool(one), Value::Bool(other)) => op == Op::Eq && one == other,
        (Value::Bool(one), Value::String(other)) => {
            op == Op::Eq && other.eq_ignore_ascii_case(&one.to_string())
        }
        (Value::Number(one), Value::Number(other)) => match (one.as_f64(), other.as_f64()) {
            (Some(one), Some(other)) => one.partial_cmp(&other).is_some_and(ordered),
            _ => false,
        },
        (Value::String(one), Value::String(other)) => {
            if let (Ok(one), Ok(other)) = (one.parse::<Timestamp>(), other.parse::<Timestamp>()) {
                return ordered(one.cmp(&other));
            }
            let (one, other) = if exact {
                (one.clone(), other.clone())
            } else {
                (one.to_lowercase(), other.to_lowercase())
            };
            match op {
                Op::Co => one.contains(&other),
                Op::Sw => one.starts_with(&other),
                Op::Ew => one.ends_with(&other),
                _ => ordered(one.cmp(&other)),
            }
        }
        _ => false,
    }
}
