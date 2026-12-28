//! What is chosen of an answer is cut out of it as it stands: its bytes are gone over once, and what is given is copied from them. No tree
//! is made of the whole, and no number or text is read and written again.

use std::ops::Range;

use crate::plan::{Chosen, Pick, Takes};

/// Where it stands in the bytes.
type Span = Range<usize>;

/// One value of an answer, as much of it as is chosen.
#[derive(Debug, PartialEq)]
pub enum Cut {
    /// Not there, or `null`.
    Nothing,
    /// As it stands.
    Is(Span),
    /// What was picked, in the order of [`Chosen`].
    Object(Vec<Self>),
    List(Vec<Self>),
}

/// The bytes are not the JSON they are said to be: a mistake of the program.
#[derive(Debug, PartialEq)]
pub struct Broken(usize);

impl From<Broken> for roka_core::Error {
    fn from(broken: Broken) -> Self {
        anyhow::anyhow!("an answer is no JSON at byte {}", broken.0).into()
    }
}

/// `chosen`: none where all of it is given.
pub fn cut(json: &[u8], chosen: Option<&Chosen>) -> Result<Cut, Broken> {
    let mut going = Going { json, at: 0 };
    going.value(chosen)
}

/// The same of each in the list that begins at `at`, or stands there in the field called `within`.
pub fn cut_each(
    json: &[u8],
    at: usize,
    within: Option<&str>,
    chosen: &Chosen,
) -> Result<Vec<Cut>, Broken> {
    let mut going = Going { json, at };
    let list = match within {
        None => going.value(Some(chosen))?,
        Some(name) => {
            going.wants(b'{')?;
            loop {
                if going.takes(b'}')? {
                    return Ok(Vec::new());
                }
                let field = going.text()?;
                going.wants(b':')?;
                if json.get(field) == Some(name.as_bytes()) {
                    break going.value(Some(chosen))?;
                }
                going.whole()?;
                going.takes(b',')?;
            }
        }
    };
    match list {
        Cut::List(each) => Ok(each),
        Cut::Nothing | Cut::Is(_) | Cut::Object(_) => Err(Broken(at)),
    }
}

struct Going<'j> {
    json: &'j [u8],
    at: usize,
}

impl Going<'_> {
    fn blanks(&mut self) {
        while matches!(self.json.get(self.at), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.at += 1;
        }
    }
    fn next(&mut self) -> Result<u8, Broken> {
        self.blanks();
        self.json.get(self.at).copied().ok_or(Broken(self.at))
    }
    fn takes(&mut self, mark: u8) -> Result<bool, Broken> {
        let there = self.next()? == mark;
        self.at += usize::from(there);
        Ok(there)
    }
    fn wants(&mut self, mark: u8) -> Result<(), Broken> {
        if self.takes(mark)? {
            Ok(())
        } else {
            Err(Broken(self.at))
        }
    }

    /// Behind the text that begins here.
    fn text(&mut self) -> Result<Span, Broken> {
        self.wants(b'"')?;
        let from = self.at;
        loop {
            let rest = self.json.get(self.at..).unwrap_or_default();
            let end = memchr::memchr2(b'"', b'\\', rest).ok_or(Broken(from))?;
            self.at += end + 1;
            if rest.get(end) == Some(&b'"') {
                return Ok(from..self.at - 1);
            }
            self.at += 1;
        }
    }

    /// Behind the value that begins here, whatever it is.
    fn whole(&mut self) -> Result<Cut, Broken> {
        let first = self.next()?;
        let from = self.at;
        match first {
            b'n' => {
                self.at += 4;
                return Ok(Cut::Nothing);
            }
            b'"' => {
                self.text()?;
            }
            b'{' | b'[' => {
                let mut deep = 0_usize;
                loop {
                    let rest = self.json.get(self.at..).unwrap_or_default();
                    let mark = |c: &u8| matches!(c, b'"' | b'{' | b'}' | b'[' | b']');
                    self.at += rest.iter().position(mark).ok_or(Broken(from))?;
                    match self.json.get(self.at) {
                        Some(b'"') => {
                            self.text()?;
                            continue;
                        }
                        Some(b'{' | b'[') => deep += 1,
                        _ => deep -= 1,
                    }
                    self.at += 1;
                    if deep == 0 {
                        break;
                    }
                }
            }
            _ => {
                let rest = self.json.get(self.at..).unwrap_or_default();
                let ends = |c: &u8| matches!(c, b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t');
                self.at += rest.iter().position(ends).unwrap_or(rest.len());
            }
        }
        Ok(Cut::Is(from..self.at))
    }

    fn value(&mut self, chosen: Option<&Chosen>) -> Result<Cut, Broken> {
        let Some(chosen) = chosen else {
            return self.whole();
        };
        match self.next()? {
            b'[' => {
                self.at += 1;
                let mut all = Vec::new();
                while !self.takes(b']')? {
                    all.push(self.value(Some(chosen))?);
                    self.takes(b',')?;
                }
                Ok(Cut::List(all))
            }
            b'{' => self.object(chosen),
            _ => self.whole(),
        }
    }

    fn object(&mut self, chosen: &Chosen) -> Result<Cut, Broken> {
        self.at += 1;
        let mut picked: Vec<Cut> = Vec::new();
        picked.resize_with(chosen.picks.len(), || Cut::Nothing);
        while !self.takes(b'}')? {
            let name = self.text()?;
            self.wants(b':')?;
            self.next()?;
            let (name, from) = (self.json.get(name).unwrap_or_default(), self.at);
            let mut behind = None;
            for (pick, there) in chosen.picks.iter().zip(&mut picked) {
                if pick.name.as_bytes() != name {
                    continue;
                }
                self.at = from;
                *there = self.pick(pick)?;
                behind = Some(self.at);
            }
            match behind {
                Some(behind) => self.at = behind,
                None => {
                    self.whole()?;
                }
            }
            self.takes(b',')?;
        }
        Ok(Cut::Object(picked))
    }

    fn pick(&mut self, pick: &Pick) -> Result<Cut, Broken> {
        match &pick.takes {
            Takes::Known(_) => Ok(Cut::Nothing),
            Takes::Field(inner) => self.value(inner.as_ref()),
            Takes::Id | Takes::One { .. } | Takes::Many { .. } | Takes::Rows { .. } => self.id(),
        }
    }

    /// An id, or that of the record that is named: `{"id": "…", "label": "…"}`.
    fn id(&mut self) -> Result<Cut, Broken> {
        if self.next()? != b'{' {
            return self.whole();
        }
        self.at += 1;
        let mut id = Cut::Nothing;
        while !self.takes(b'}')? {
            let name = self.text()?;
            self.wants(b':')?;
            let value = self.whole()?;
            if self.json.get(name) == Some(b"id") {
                id = value;
            }
            self.takes(b',')?;
        }
        Ok(id)
    }
}
