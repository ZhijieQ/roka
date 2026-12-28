//! A question as it is written (GraphQL, October 2021 and what came since of the same): only what asks. How deep it goes is counted as
//! it is read, so that none makes the program run out of its stack.

use std::collections::HashMap;

use serde_json::{Number, Value};

use crate::wrong::Wrong;

/// Longer than this no question is read.
pub const LONGEST: usize = 64 << 10;
/// Nested deeper than this nothing is read, whatever a system lets be asked.
const DEEPEST: usize = 100;

/// Where in the text something stands, in bytes.
pub type At = usize;

#[derive(Debug, Default)]
pub struct Questions<'a> {
    pub operations: Vec<Operation<'a>>,
    pub fragments: HashMap<&'a str, Fragment<'a>>,
}

#[derive(Debug)]
pub struct Operation<'a> {
    pub at: At,
    /// `query`, `mutation`, `subscription`.
    pub does: &'a str,
    pub name: Option<&'a str>,
    pub variables: Vec<Variable<'a>>,
    pub selection: Vec<Selected<'a>>,
}

#[derive(Debug)]
pub struct Variable<'a> {
    pub at: At,
    pub name: &'a str,
    pub of: Of<'a>,
    pub usual: Option<Said<'a>>,
}

/// A type as it is written.
#[derive(Debug, PartialEq)]
pub enum Of<'a> {
    Named(&'a str),
    List(Box<Self>),
    Always(Box<Self>),
}

#[derive(Debug)]
pub struct Fragment<'a> {
    pub at: At,
    pub on: &'a str,
    pub selection: Vec<Selected<'a>>,
}

#[derive(Debug)]
pub enum Selected<'a> {
    Field(Field<'a>),
    Spread {
        at: At,
        name: &'a str,
        when: Vec<Directive<'a>>,
    },
    Inline {
        at: At,
        on: Option<&'a str>,
        when: Vec<Directive<'a>>,
        selection: Vec<Self>,
    },
}

#[derive(Debug)]
pub struct Field<'a> {
    pub at: At,
    pub key: &'a str,
    pub name: &'a str,
    pub arguments: Vec<(&'a str, Said<'a>)>,
    pub when: Vec<Directive<'a>>,
    pub selection: Vec<Selected<'a>>,
}

#[derive(Debug)]
pub struct Directive<'a> {
    pub at: At,
    pub name: &'a str,
    pub arguments: Vec<(&'a str, Said<'a>)>,
}

/// A value as it is written.
#[derive(Clone, Debug, PartialEq)]
pub enum Said<'a> {
    Variable(&'a str),
    Number(Number),
    Text(String),
    Bool(bool),
    Null,
    Word(&'a str),
    List(Vec<Self>),
    Object(Vec<(&'a str, Self)>),
}

/// What was given for a variable, which is JSON.
impl From<&Value> for Said<'_> {
    fn from(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(is) => Self::Bool(*is),
            Value::Number(number) => Self::Number(number.clone()),
            Value::String(text) => Self::Text(text.clone()),
            Value::Array(all) => Self::List(all.iter().map(Self::from).collect()),
            Value::Object(_) => Self::Object(Vec::new()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Mark(&'a str),
    Name(&'a str),
    /// As it is written, which is as JSON writes one.
    Number(&'a str),
    /// What stands between the quotes, as it is written.
    Text(&'a str),
    Block(&'a str),
    End,
}

struct Reading<'a> {
    text: &'a str,
    /// Behind the token that comes next.
    behind: At,
    at: At,
    next: Token<'a>,
    deep: usize,
}

type Read<T> = Result<T, Wrong>;

pub fn read(text: &str) -> Read<Questions<'_>> {
    if text.len() > LONGEST {
        return Err(Wrong::new(format!(
            "the question is {} bytes long, and none may have more than {LONGEST}",
            text.len()
        )));
    }
    let mut reading = Reading {
        text,
        behind: 0,
        at: 0,
        next: Token::End,
        deep: 0,
    };
    reading.goes_on()?;
    reading.questions()
}

impl<'a> Reading<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.behind..).unwrap_or_default()
    }

    /// Takes the token that is next and reads the one behind it.
    fn goes_on(&mut self) -> Read<Token<'a>> {
        let token = self.next;
        self.passes_blanks();
        self.at = self.behind;
        let rest = self.rest();
        let Some(first) = rest.bytes().next() else {
            self.next = Token::End;
            return Ok(token);
        };
        let (next, long) = match first {
            b'.' if rest.starts_with("...") => (Token::Mark("..."), 3),
            b'!' | b'$' | b'&' | b'(' | b')' | b':' | b'=' | b'@' | b'[' | b']' | b'{' | b'|'
            | b'}' => (Token::Mark(rest.get(..1).unwrap_or_default()), 1),
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let is_in = |c: &u8| *c == b'_' || c.is_ascii_alphanumeric();
                let long = rest.bytes().take_while(is_in).count();
                (Token::Name(rest.get(..long).unwrap_or_default()), long)
            }
            b'-' | b'0'..=b'9' => {
                let is_in = |c: &u8| c.is_ascii_alphanumeric() || b"+-._".contains(c);
                let long = rest.bytes().take_while(is_in).count();
                let number = rest.get(..long).unwrap_or_default();
                (Token::Number(number), long)
            }
            b'"' => self.quoted(rest)?,
            _ => {
                let what = rest.chars().next().unwrap_or_default();
                return Err(Wrong::at(self.at, format!("{what:?} has no place here")));
            }
        };
        self.behind += long;
        self.next = next;
        Ok(token)
    }

    fn passes_blanks(&mut self) {
        let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | ',' | '\u{feff}');
        loop {
            let rest = self.rest();
            let left = rest.trim_start_matches(blank);
            self.behind += rest.len() - left.len();
            if !left.starts_with('#') {
                return;
            }
            self.behind += left.find(['\n', '\r']).unwrap_or(left.len());
        }
    }

    fn quoted(&self, rest: &'a str) -> Read<(Token<'a>, usize)> {
        let ends = || Wrong::at(self.at, "a text begins here and has no end");
        if let Some(inner) = rest.strip_prefix("\"\"\"") {
            let mut from = 0;
            loop {
                let end = from
                    + inner
                        .get(from..)
                        .and_then(|r| r.find("\"\"\""))
                        .ok_or_else(ends)?;
                if !inner
                    .get(..end)
                    .is_some_and(|before| before.ends_with('\\'))
                {
                    let text = inner.get(..end).unwrap_or_default();
                    return Ok((Token::Block(text), end + 6));
                }
                from = end + 3;
            }
        }
        let inner = rest.get(1..).unwrap_or_default();
        let mut escaped = false;
        for (at, c) in inner.char_indices() {
            match c {
                '\n' | '\r' => return Err(ends()),
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => return Ok((Token::Text(inner.get(..at).unwrap_or_default()), at + 2)),
                _ => {}
            }
        }
        Err(ends())
    }

    fn is_next(&self, mark: &str) -> bool {
        self.next == Token::Mark(mark)
    }
    fn takes(&mut self, mark: &str) -> Read<bool> {
        let there = self.is_next(mark);
        if there {
            self.goes_on()?;
        }
        Ok(there)
    }
    fn wants(&mut self, mark: &str) -> Read<()> {
        if self.takes(mark)? {
            return Ok(());
        }
        Err(self.wanted(&format!("{mark:?}")))
    }
    fn wanted(&self, what: &str) -> Wrong {
        let there = match self.next {
            Token::Mark(it) | Token::Name(it) | Token::Number(it) => format!("{it:?}"),
            Token::Text(_) | Token::Block(_) => "a text".to_owned(),
            Token::End => "the end".to_owned(),
        };
        Wrong::at(
            self.at,
            format!("{what} is wanted here, and there is {there}"),
        )
    }
    fn name(&mut self) -> Read<&'a str> {
        let Token::Name(name) = self.next else {
            return Err(self.wanted("a name"));
        };
        self.goes_on()?;
        Ok(name)
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        self.deep += 1;
        if self.deep > DEEPEST {
            return Err(Wrong::too_large("depth", self.deep, DEEPEST));
        }
        let read = read(self);
        self.deep -= 1;
        read
    }

    fn questions(&mut self) -> Read<Questions<'a>> {
        let mut questions = Questions::default();
        while self.next != Token::End {
            let at = self.at;
            if self.is_next("{") {
                questions.operations.push(Operation {
                    at,
                    does: "query",
                    name: None,
                    variables: Vec::new(),
                    selection: self.selection()?,
                });
                continue;
            }
            match self.name()? {
                "fragment" => {
                    let name = self.name()?;
                    let of = self.name()?;
                    if name == "on" || of != "on" {
                        return Err(Wrong::at(
                            at,
                            "a fragment is written `fragment Name on Type`",
                        ));
                    }
                    let fragment = Fragment {
                        at,
                        on: self.name()?,
                        selection: self.selection()?,
                    };
                    if questions.fragments.insert(name, fragment).is_some() {
                        return Err(Wrong::at(at, format!("there are two fragments {name}")));
                    }
                }
                does @ ("query" | "mutation" | "subscription") => {
                    let name = match self.next {
                        Token::Name(_) => Some(self.name()?),
                        Token::Mark(_)
                        | Token::Number(_)
                        | Token::Text(_)
                        | Token::Block(_)
                        | Token::End => None,
                    };
                    let variables = self.variables()?;
                    self.directives()?;
                    questions.operations.push(Operation {
                        at,
                        does,
                        name,
                        variables,
                        selection: self.selection()?,
                    });
                }
                other => {
                    let why = format!("{other} begins nothing that is asked here");
                    return Err(Wrong::at(at, why));
                }
            }
        }
        Ok(questions)
    }

    fn variables(&mut self) -> Read<Vec<Variable<'a>>> {
        let mut all = Vec::new();
        if !self.takes("(")? {
            return Ok(all);
        }
        while !self.takes(")")? {
            let at = self.at;
            self.wants("$")?;
            let name = self.name()?;
            self.wants(":")?;
            let of = self.of()?;
            let usual = match self.takes("=")? {
                true => Some(self.said()?),
                false => None,
            };
            self.directives()?;
            all.push(Variable {
                at,
                name,
                of,
                usual,
            });
        }
        Ok(all)
    }

    fn of(&mut self) -> Read<Of<'a>> {
        self.deeper(|read| {
            let of = if read.takes("[")? {
                let inner = read.of()?;
                read.wants("]")?;
                Of::List(Box::new(inner))
            } else {
                Of::Named(read.name()?)
            };
            Ok(match read.takes("!")? {
                true => Of::Always(Box::new(of)),
                false => of,
            })
        })
    }

    fn selection(&mut self) -> Read<Vec<Selected<'a>>> {
        self.deeper(|read| {
            read.wants("{")?;
            let mut all = Vec::new();
            while !read.takes("}")? {
                all.push(read.selected()?);
            }
            if all.is_empty() {
                return Err(Wrong::at(read.at, "nothing is asked for between { and }"));
            }
            Ok(all)
        })
    }

    fn selected(&mut self) -> Read<Selected<'a>> {
        let at = self.at;
        if self.takes("...")? {
            let on = match self.next {
                Token::Name("on") => {
                    self.goes_on()?;
                    Some(self.name()?)
                }
                Token::Name(_) => {
                    return Ok(Selected::Spread {
                        at,
                        name: self.name()?,
                        when: self.directives()?,
                    });
                }
                Token::Mark(_)
                | Token::Number(_)
                | Token::Text(_)
                | Token::Block(_)
                | Token::End => None,
            };
            return Ok(Selected::Inline {
                at,
                on,
                when: self.directives()?,
                selection: self.selection()?,
            });
        }
        let mut name = self.name()?;
        let key = name;
        if self.takes(":")? {
            name = self.name()?;
        }
        Ok(Selected::Field(Field {
            at,
            key,
            name,
            arguments: self.arguments()?,
            when: self.directives()?,
            selection: match self.is_next("{") {
                true => self.selection()?,
                false => Vec::new(),
            },
        }))
    }

    fn arguments(&mut self) -> Read<Vec<(&'a str, Said<'a>)>> {
        match self.takes("(")? {
            true => self.pairs(")"),
            false => Ok(Vec::new()),
        }
    }

    /// Names with their values, up to this mark.
    fn pairs(&mut self, end: &str) -> Read<Vec<(&'a str, Said<'a>)>> {
        let mut all: Vec<(&str, Said<'_>)> = Vec::new();
        while !self.takes(end)? {
            let at = self.at;
            let name = self.name()?;
            self.wants(":")?;
            if all.iter().any(|(there, _)| *there == name) {
                return Err(Wrong::at(at, format!("{name} is said twice")));
            }
            all.push((name, self.said()?));
        }
        Ok(all)
    }

    fn directives(&mut self) -> Read<Vec<Directive<'a>>> {
        let mut all = Vec::new();
        while self.is_next("@") {
            let at = self.at;
            self.goes_on()?;
            all.push(Directive {
                at,
                name: self.name()?,
                arguments: self.arguments()?,
            });
        }
        Ok(all)
    }

    fn said(&mut self) -> Read<Said<'a>> {
        self.deeper(|read| {
            let at = read.at;
            Ok(match read.goes_on()? {
                Token::Mark("$") => Said::Variable(read.name()?),
                Token::Mark("[") => {
                    let mut all = Vec::new();
                    while !read.takes("]")? {
                        all.push(read.said()?);
                    }
                    Said::List(all)
                }
                Token::Mark("{") => Said::Object(read.pairs("}")?),
                Token::Number(number) => {
                    let read = serde_json::from_str(number);
                    Said::Number(read.map_err(|_| Wrong::at(at, format!("{number} is no number")))?)
                }
                Token::Text(text) => Said::Text(unescaped(text, at)?),
                Token::Block(text) => Said::Text(block(text)),
                Token::Name("true") => Said::Bool(true),
                Token::Name("false") => Said::Bool(false),
                Token::Name("null") => Said::Null,
                Token::Name(word) => Said::Word(word),
                Token::Mark(it) => {
                    return Err(Wrong::at(
                        at,
                        format!("a value is wanted here, and there is {it:?}"),
                    ));
                }
                Token::End => return Err(Wrong::at(at, "a value is wanted here, and it ends")),
            })
        })
    }
}

/// What a text says: written as JSON writes it, and with `\u{1F600}` too.
fn unescaped(text: &str, at: At) -> Read<String> {
    let no = || {
        Wrong::at(
            at,
            "a text has a \\ in it with nothing it could mean behind",
        )
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(slash) = rest.find('\\') {
        out.push_str(rest.get(..slash).unwrap_or_default());
        rest = rest.get(slash..).unwrap_or_default();
        if let Some(braced) = rest.strip_prefix("\\u{") {
            let (digits, behind) = braced.split_once('}').ok_or_else(no)?;
            let code = u32::from_str_radix(digits, 16)
                .ok()
                .and_then(char::from_u32);
            out.push(code.ok_or_else(no)?);
            rest = behind;
            continue;
        }
        let one = |rest: &str| match rest.as_bytes().get(1) {
            Some(b'u') => 6,
            _ => 2,
        };
        let first = one(rest);
        let pair = rest
            .get(first..)
            .filter(|b| first == 6 && b.starts_with("\\u"));
        let mut read = |long: usize| {
            let quoted = format!("\"{}\"", rest.get(..long)?);
            serde_json::from_str::<String>(&quoted).ok().map(|said| {
                out.push_str(&said);
                long
            })
        };
        let long = read(first)
            .or_else(|| pair.and_then(|_| read(first + 6)))
            .ok_or_else(no)?;
        rest = rest.get(long..).unwrap_or_default();
    }
    out.push_str(rest);
    Ok(out)
}

/// A text between three quotes: without what all of its lines begin with, and without the empty ones at its ends.
fn block(text: &str) -> String {
    let text = text
        .replace("\\\"\"\"", "\"\"\"")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let blank = |line: &&str| line.trim_matches([' ', '\t']).is_empty();
    let lines: Vec<&str> = text.split('\n').collect();
    let indent = |line: &&str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let same = lines
        .iter()
        .skip(1)
        .filter(|line| !blank(line))
        .map(indent)
        .min();
    let cut = lines.iter().enumerate().map(|(nth, line)| match nth {
        0 => *line,
        _ => line.get(same.unwrap_or_default()..).unwrap_or_default(),
    });
    let cut: Vec<&str> = cut.collect();
    let first = cut
        .iter()
        .position(|line| !blank(line))
        .unwrap_or(cut.len());
    let last = cut
        .iter()
        .rposition(|line| !blank(line))
        .map_or(first, |last| last + 1);
    cut.get(first..last).unwrap_or_default().join("\n")
}
