//! From JSON to protobuf and back, by what the messages are: each in one pass over the bytes, and nothing in between.

use std::fmt::Write as _;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use roka_core::{Fault, Refusal};
use serde::de::IgnoredAny;

use crate::shape::{Field, Holds, Many, Message, Method, Place};

const VARINT: u32 = 0;
const FIXED64: u32 = 1;
const SIZED: u32 = 2;
const FIXED32: u32 = 5;
/// So deep a message may go that somebody sends.
const DEEPEST: usize = 64;

pub(crate) fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn tag(out: &mut Vec<u8>, number: u32, wire: u32) {
    varint(out, u64::from(number << 3 | wire));
}

/// Writes something with how long it is before it, which is known only behind it: most are short, and have their one byte there.
fn sized<E>(out: &mut Vec<u8>, write: impl FnOnce(&mut Vec<u8>) -> Result<(), E>) -> Result<(), E> {
    let at = out.len();
    out.push(0);
    write(out)?;
    let n = out.len() - at - 1;
    if let (Ok(short @ 0..=0x7f), Some(first)) = (u8::try_from(n), out.get_mut(at)) {
        *first = short;
    } else {
        let mut size = Vec::with_capacity(5);
        varint(&mut size, n as u64);
        out.splice(at..=at, size);
    }
    Ok(())
}

/// What an address answered is not what it says it does: a mistake of ours, not of whoever asked.
#[derive(Debug, thiserror::Error)]
#[error("the answer is not as it is described, at {at}: {what}")]
pub(crate) struct NotAsSaid {
    at: usize,
    what: &'static str,
}

/// How a message begins that is sent: whether it is packed, and how long it is.
pub(crate) const FRAME: usize = 5;

/// An answer in JSON as this message, as it is sent; none where nothing is told.
pub(crate) fn out(json: Option<&[u8]>, it: usize, all: &[Message]) -> Result<Vec<u8>, NotAsSaid> {
    let mut out = Vec::with_capacity(json.map_or(0, <[u8]>::len) + FRAME);
    out.extend_from_slice(&[0; FRAME]);
    if let (Some(json), Some(message)) = (json, all.get(it)) {
        let mut from = Json { all: json, at: 0 };
        match message.fields.as_slice() {
            [whole] if whole.place == Place::Whole => {
                from.space();
                from.value(whole, all, &mut out)?;
            }
            _ => from.object(message, all, &mut out)?,
        }
    }
    Ok(framed(out))
}

/// Says in the room left for it how long what follows is.
pub(crate) fn framed(mut out: Vec<u8>) -> Vec<u8> {
    let n = u32::try_from(out.len().saturating_sub(FRAME)).unwrap_or(u32::MAX);
    if let Some(size) = out.get_mut(1..FRAME) {
        size.copy_from_slice(&n.to_be_bytes());
    }
    out
}

struct Json<'a> {
    all: &'a [u8],
    at: usize,
}

impl<'a> Json<'a> {
    fn wrong(&self, what: &'static str) -> NotAsSaid {
        NotAsSaid { at: self.at, what }
    }
    fn next(&self) -> u8 {
        self.all.get(self.at).copied().unwrap_or_default()
    }
    fn space(&mut self) {
        while matches!(self.next(), b' ' | b'\n' | b'\r' | b'\t') {
            self.at += 1;
        }
    }
    fn takes(&mut self, one: u8) -> bool {
        self.space();
        let there = self.next() == one;
        self.at += usize::from(there);
        there
    }
    fn expects(&mut self, one: u8, what: &'static str) -> Result<(), NotAsSaid> {
        if self.takes(one) {
            Ok(())
        } else {
            Err(self.wrong(what))
        }
    }
    fn since(&self, from: usize) -> &'a [u8] {
        self.all.get(from..self.at).unwrap_or_default()
    }

    /// What stands between the quotes, and whether anything of it is written in another way than it is.
    fn string(&mut self) -> Result<(&'a [u8], bool), NotAsSaid> {
        self.expects(b'"', "no text")?;
        let (from, mut plain) = (self.at, true);
        loop {
            let rest = self.all.get(self.at..).unwrap_or_default();
            let n = memchr::memchr2(b'"', b'\\', rest).ok_or_else(|| self.wrong("no end"))?;
            self.at += n;
            if self.next() == b'"' {
                let said = self.since(from);
                self.at += 1;
                return Ok((said, plain));
            }
            plain = false;
            self.at += 2;
        }
    }

    /// Goes past one value, whatever it is, and gives it as it stands.
    fn any(&mut self) -> Result<&'a [u8], NotAsSaid> {
        self.space();
        let from = self.at;
        let mut deep = 0_usize;
        loop {
            match self.next() {
                b'"' => {
                    self.string()?;
                }
                b'{' | b'[' => {
                    deep += 1;
                    self.at += 1;
                }
                b'}' | b']' if deep > 0 => {
                    deep -= 1;
                    self.at += 1;
                }
                b',' | b':' | b' ' | b'\n' | b'\r' | b'\t' if deep > 0 => self.at += 1,
                b'-' | b'0'..=b'9' | b'a'..=b'z' => {
                    self.word();
                }
                _ => return Err(self.wrong("no value")),
            }
            if deep == 0 {
                return Ok(self.since(from));
            }
        }
    }

    /// A number, `true`, `false` or `null`.
    fn word(&mut self) -> &'a [u8] {
        let from = self.at;
        while matches!(self.next(), b'-' | b'+' | b'.' | b'0'..=b'9' | b'a'..=b'z' | b'E') {
            self.at += 1;
        }
        self.since(from)
    }

    fn object(
        &mut self,
        message: &Message,
        all: &[Message],
        out: &mut Vec<u8>,
    ) -> Result<(), NotAsSaid> {
        self.expects(b'{', "no object")?;
        if self.takes(b'}') {
            return Ok(());
        }
        // They mostly come in the order they are described in.
        let mut next = 0;
        loop {
            self.space();
            let (name, _) = self.string()?;
            self.expects(b':', "no value")?;
            self.space();
            let is = |field: &Field| field.said.as_bytes() == name;
            let found = match message.fields.get(next) {
                Some(field) if is(field) => Some(next),
                _ => message.fields.iter().position(is),
            };
            match found.and_then(|n| Some((n, message.fields.get(n)?))) {
                Some((n, field)) => {
                    next = n + 1;
                    self.value(field, all, out)?;
                }
                None => {
                    self.any()?;
                }
            }
            if !self.takes(b',') {
                return self.expects(b'}', "no end of the object");
            }
        }
    }

    fn value(
        &mut self,
        field: &Field,
        all: &[Message],
        out: &mut Vec<u8>,
    ) -> Result<(), NotAsSaid> {
        if self.next() == b'n' {
            // Nothing is said by saying nothing.
            self.word();
            return Ok(());
        }
        match field.many {
            Many::One => self.one(field.holds, field.number, all, out),
            Many::List => self.list(field, all, out),
            Many::Named => self.named(field, all, out),
        }
    }

    fn list(&mut self, field: &Field, all: &[Message], out: &mut Vec<u8>) -> Result<(), NotAsSaid> {
        self.expects(b'[', "no list")?;
        if self.takes(b']') {
            return Ok(());
        }
        let is_packed = matches!(
            field.holds,
            Holds::Bool | Holds::Int32 | Holds::Int64 | Holds::Double
        );
        let mut each = |out: &mut Vec<u8>, packed: bool| {
            loop {
                self.space();
                if packed {
                    self.bare(field.holds, out)?;
                } else {
                    self.one(field.holds, field.number, all, out)?;
                }
                if !self.takes(b',') {
                    return self.expects(b']', "no end of the list");
                }
            }
        };
        if is_packed {
            tag(out, field.number, SIZED);
            sized(out, |out| each(out, true))
        } else {
            each(out, false)
        }
    }

    fn named(
        &mut self,
        field: &Field,
        all: &[Message],
        out: &mut Vec<u8>,
    ) -> Result<(), NotAsSaid> {
        self.expects(b'{', "nothing with names")?;
        if self.takes(b'}') {
            return Ok(());
        }
        loop {
            tag(out, field.number, SIZED);
            sized(out, |out| {
                self.space();
                self.one(Holds::Text, 1, all, out)?;
                self.expects(b':', "no value")?;
                self.space();
                self.one(field.holds, 2, all, out)
            })?;
            if !self.takes(b',') {
                return self.expects(b'}', "no end of what has names");
            }
        }
    }

    fn one(
        &mut self,
        holds: Holds,
        number: u32,
        all: &[Message],
        out: &mut Vec<u8>,
    ) -> Result<(), NotAsSaid> {
        match holds {
            Holds::Text if self.next() == b'"' => {
                let (said, plain) = self.string()?;
                tag(out, number, SIZED);
                if plain {
                    varint(out, said.len() as u64);
                    out.extend_from_slice(said);
                    return Ok(());
                }
                let from = self.at - said.len() - 2;
                let whole = self.since(from);
                let said: String =
                    serde_json::from_slice(whole).map_err(|_| self.wrong("no text"))?;
                varint(out, said.len() as u64);
                out.extend_from_slice(said.as_bytes());
                Ok(())
            }
            Holds::Text | Holds::Json => {
                let said = self.any()?;
                tag(out, number, SIZED);
                varint(out, said.len() as u64);
                out.extend_from_slice(said);
                Ok(())
            }
            Holds::Bool | Holds::Int32 | Holds::Int64 => {
                tag(out, number, VARINT);
                self.bare(holds, out)
            }
            Holds::Double => {
                tag(out, number, FIXED64);
                self.bare(holds, out)
            }
            Holds::Message(it) => {
                tag(out, number, SIZED);
                sized(out, |out| match all.get(it) {
                    Some(message) => self.object(message, all, out),
                    None => self.any().map(|_| ()),
                })
            }
        }
    }

    fn bare(&mut self, holds: Holds, out: &mut Vec<u8>) -> Result<(), NotAsSaid> {
        let word = self.word();
        if holds == Holds::Bool {
            out.push(u8::from(word == b"true"));
            return Ok(());
        }
        let word = std::str::from_utf8(word).unwrap_or_default();
        if holds == Holds::Double {
            let n: f64 = word.parse().map_err(|_| self.wrong("no number"))?;
            out.extend_from_slice(&n.to_le_bytes());
        } else {
            let n: i64 = word.parse().map_err(|_| self.wrong("no whole number"))?;
            varint(out, n.cast_unsigned());
        }
        Ok(())
    }
}

/// What somebody asks with, as the address takes it.
pub(crate) struct Asked {
    /// With what stands behind the question mark.
    pub address: String,
    pub body: Option<Vec<u8>>,
}

/// A value as it came, not looked at yet.
#[derive(Clone, Copy)]
enum Came<'a> {
    Whole(u64),
    Sized(&'a [u8]),
}

/// What is wrong in what was sent, as an address says it of a JSON.
struct Wrongs(Vec<Fault>);

/// What was sent cannot be read as this message at all.
struct Unreadable;

const IN_ADDRESS: AsciiSet = NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

pub(crate) fn asked(sent: &[u8], method: &Method, all: &[Message]) -> Result<Asked, Box<Refusal>> {
    let unreadable = |Unreadable| Box::new(Refusal::new(400, "malformed"));
    let none = Message::default();
    let message = all.get(method.asks).unwrap_or(&none);
    let mut wrongs = Wrongs(Vec::new());
    let said = sorted(sent, message, "", &mut wrongs).map_err(unreadable)?;
    let mut address = method.path.clone();
    let (mut query, mut body) = (String::new(), None);
    for (field, came) in message.fields.iter().zip(&said) {
        match field.place {
            Place::Path => {
                let word = came
                    .last()
                    .map(|one| word(field, *one, &field.name, &mut wrongs));
                match word.transpose().map_err(unreadable)? {
                    Some(word) if !word.is_empty() => {
                        let word = utf8_percent_encode(&word, &IN_ADDRESS).to_string();
                        address = address.replace(&format!("{{{}}}", field.said), &word);
                    }
                    _ => wrongs.0.push(Fault::new(field.name.clone(), "required")),
                }
            }
            Place::Query if !came.is_empty() => {
                let words = came
                    .iter()
                    .map(|one| word(field, *one, &field.name, &mut wrongs));
                let words = words.collect::<Result<Vec<_>, _>>().map_err(unreadable)?;
                let words = match field.many {
                    Many::One => words.last().cloned().unwrap_or_default(),
                    Many::List | Many::Named => words.join(","),
                };
                let sign = if query.is_empty() { '?' } else { '&' };
                let _ = write!(
                    query,
                    "{sign}{}={}",
                    utf8_percent_encode(&field.said, &IN_ADDRESS),
                    utf8_percent_encode(&words, &IN_ADDRESS)
                );
            }
            Place::Body => {
                let mut json = Vec::with_capacity(sent.len() * 2 + 2);
                // Nothing said is an object of which nothing is said: what of it is missing is told by its name.
                let came = if came.is_empty() && matches!(field.holds, Holds::Message(_)) {
                    &vec![Came::Sized(&[])]
                } else {
                    came
                };
                values(field, came, "", all, 0, &mut wrongs, &mut json).map_err(unreadable)?;
                body = Some(json);
            }
            Place::Query | Place::Within | Place::Whole | Place::Emptied => {}
        }
    }
    if !wrongs.0.is_empty() {
        return Err(Box::new(Refusal::invalid(wrongs.0)));
    }
    address.push_str(&query);
    Ok(Asked { address, body })
}

fn way(at: &str, name: &str) -> String {
    if at.is_empty() {
        name.to_owned()
    } else {
        format!("{at}.{name}")
    }
}

/// What came of a message, by its fields.
fn sorted<'a>(
    mut sent: &'a [u8],
    message: &Message,
    at: &str,
    wrongs: &mut Wrongs,
) -> Result<Vec<Vec<Came<'a>>>, Unreadable> {
    let mut all: Vec<Vec<Came<'a>>> = vec![Vec::new(); message.fields.len()];
    while !sent.is_empty() {
        let key = u32::try_from(takes_varint(&mut sent)?).map_err(|_| Unreadable)?;
        let (number, wire) = (key >> 3, key & 7);
        let came = takes(&mut sent, wire)?;
        let found = message.fields.iter().position(|one| one.number == number);
        let slot = found.and_then(|n| Some((message.fields.get(n)?, all.get_mut(n)?)));
        let Some((field, slot)) = slot else {
            let name = way(at, &format!("#{number}"));
            wrongs.0.push(Fault::new(name, "unknown"));
            continue;
        };
        match (field.holds, field.many, came) {
            (
                Holds::Bool | Holds::Int32 | Holds::Int64 | Holds::Double,
                Many::List,
                Came::Sized(mut packed),
            ) => {
                let wire = if field.holds == Holds::Double {
                    FIXED64
                } else {
                    VARINT
                };
                while !packed.is_empty() {
                    slot.push(takes(&mut packed, wire)?);
                }
            }
            (Holds::Bool | Holds::Int32 | Holds::Int64, Many::One | Many::List, Came::Whole(_))
                if wire == VARINT =>
            {
                slot.push(came)
            }
            (Holds::Double, Many::One | Many::List, Came::Whole(_)) if wire == FIXED64 => {
                slot.push(came)
            }
            (Holds::Text | Holds::Json | Holds::Message(_), _, Came::Sized(_))
            | (_, Many::Named, Came::Sized(_)) => slot.push(came),
            _ => return Err(Unreadable),
        }
    }
    Ok(all)
}

fn takes_varint(sent: &mut &[u8]) -> Result<u64, Unreadable> {
    let mut n = 0_u64;
    for (place, byte) in sent.iter().enumerate().take(10) {
        n |= u64::from(byte & 0x7f) << (7 * place);
        if byte & 0x80 == 0 {
            *sent = sent.get(place + 1..).unwrap_or_default();
            return Ok(n);
        }
    }
    Err(Unreadable)
}

fn takes<'a>(sent: &mut &'a [u8], wire: u32) -> Result<Came<'a>, Unreadable> {
    let mut first = |n: usize| {
        let (first, rest) = sent.split_at_checked(n).ok_or(Unreadable)?;
        *sent = rest;
        Ok(first)
    };
    match wire {
        VARINT => takes_varint(sent).map(Came::Whole),
        FIXED64 => {
            let first: [u8; 8] = first(8)?.try_into().map_err(|_| Unreadable)?;
            Ok(Came::Whole(u64::from_le_bytes(first)))
        }
        FIXED32 => {
            let first: [u8; 4] = first(4)?.try_into().map_err(|_| Unreadable)?;
            Ok(Came::Whole(u64::from(u32::from_le_bytes(first))))
        }
        SIZED => {
            let n = takes_varint(sent)?;
            let n = usize::try_from(n).map_err(|_| Unreadable)?;
            let (first, rest) = sent.split_at_checked(n).ok_or(Unreadable)?;
            *sent = rest;
            Ok(Came::Sized(first))
        }
        _ => Err(Unreadable),
    }
}

/// A value as it stands in an address.
fn word(
    field: &Field,
    came: Came<'_>,
    at: &str,
    wrongs: &mut Wrongs,
) -> Result<String, Unreadable> {
    let mut json = Vec::new();
    match came {
        Came::Sized(said) => {
            let said = std::str::from_utf8(said).map_err(|_| Unreadable)?;
            Ok(said.to_owned())
        }
        Came::Whole(_) => {
            value(field.holds, came, at, &[], 0, wrongs, &mut json)?;
            String::from_utf8(json).map_err(|_| Unreadable)
        }
    }
}

/// What came of one field, as JSON.
fn values(
    field: &Field,
    came: &[Came<'_>],
    at: &str,
    all: &[Message],
    deep: usize,
    wrongs: &mut Wrongs,
    json: &mut Vec<u8>,
) -> Result<(), Unreadable> {
    match field.many {
        Many::One => match came.last() {
            Some(last) => value(field.holds, *last, at, all, deep, wrongs, json),
            None => {
                json.extend_from_slice(b"null");
                Ok(())
            }
        },
        Many::List => {
            json.push(b'[');
            for (n, one) in came.iter().enumerate() {
                if n > 0 {
                    json.push(b',');
                }
                let at = way(at, &n.to_string());
                value(field.holds, *one, &at, all, deep, wrongs, json)?;
            }
            json.push(b']');
            Ok(())
        }
        Many::Named => {
            json.push(b'{');
            let part = |holds, number| Field {
                name: String::new(),
                said: String::new(),
                about: None,
                number,
                holds,
                many: Many::One,
                always: false,
                wanted: false,
                empties: false,
                place: Place::Within,
            };
            let entry = Message {
                fields: vec![part(Holds::Text, 1), part(field.holds, 2)],
                ..Message::default()
            };
            for (n, one) in came.iter().enumerate() {
                let Came::Sized(one) = *one else {
                    return Err(Unreadable);
                };
                if n > 0 {
                    json.push(b',');
                }
                let both = sorted(one, &entry, at, wrongs)?;
                let last = |n: usize| both.get(n).and_then(|all| all.last().copied());
                let nothing = match field.holds {
                    Holds::Text | Holds::Json | Holds::Message(_) => Came::Sized(&[]),
                    Holds::Bool | Holds::Int32 | Holds::Int64 | Holds::Double => Came::Whole(0),
                };
                let name = last(0).unwrap_or(Came::Sized(&[]));
                value(Holds::Text, name, at, all, deep, wrongs, json)?;
                json.push(b':');
                let is = last(1).unwrap_or(nothing);
                value(field.holds, is, at, all, deep, wrongs, json)?;
            }
            json.push(b'}');
            Ok(())
        }
    }
}

fn value(
    holds: Holds,
    came: Came<'_>,
    at: &str,
    all: &[Message],
    deep: usize,
    wrongs: &mut Wrongs,
    json: &mut Vec<u8>,
) -> Result<(), Unreadable> {
    match (holds, came) {
        (Holds::Text, Came::Sized(said)) => {
            let said = std::str::from_utf8(said).map_err(|_| Unreadable)?;
            serde_json::to_writer(json, said).map_err(|_| Unreadable)
        }
        (Holds::Json, Came::Sized(said)) => {
            if serde_json::from_slice::<IgnoredAny>(said).is_err() {
                wrongs.0.push(Fault::new(at.to_owned(), "invalid"));
            }
            json.extend_from_slice(said);
            Ok(())
        }
        (Holds::Message(it), Came::Sized(said)) => {
            let message = all.get(it).ok_or(Unreadable)?;
            if deep == DEEPEST {
                return Err(Unreadable);
            }
            object(message, said, at, all, deep + 1, wrongs, json)
        }
        (Holds::Bool, Came::Whole(n)) => {
            json.extend_from_slice(if n == 0 { b"false" } else { b"true" });
            Ok(())
        }
        (Holds::Int32 | Holds::Int64, Came::Whole(n)) => {
            json.extend_from_slice(n.cast_signed().to_string().as_bytes());
            Ok(())
        }
        (Holds::Double, Came::Whole(n)) => {
            let n = f64::from_bits(n);
            if !n.is_finite() {
                wrongs.0.push(Fault::new(at.to_owned(), "invalid"));
            }
            serde_json::to_writer(json, &n).map_err(|_| Unreadable)
        }
        (Holds::Text | Holds::Json | Holds::Message(_), Came::Whole(_))
        | (Holds::Bool | Holds::Int32 | Holds::Int64 | Holds::Double, Came::Sized(_)) => {
            Err(Unreadable)
        }
    }
}

fn object(
    message: &Message,
    sent: &[u8],
    at: &str,
    all: &[Message],
    deep: usize,
    wrongs: &mut Wrongs,
    json: &mut Vec<u8>,
) -> Result<(), Unreadable> {
    let said = sorted(sent, message, at, wrongs)?;
    let mut emptied = Vec::new();
    for (field, came) in message.fields.iter().zip(&said) {
        if field.place == Place::Emptied {
            for one in came {
                let name = word(field, *one, at, wrongs)?;
                let may =
                    message.fields.iter().zip(&said).any(|(field, came)| {
                        field.name == name && field.empties && came.is_empty()
                    });
                if may {
                    emptied.push(name);
                } else {
                    // It is none that can be empty, or something was given for it.
                    let mut fault = Fault::new(way(at, &field.name), "invalid");
                    fault.given = Some(name);
                    wrongs.0.push(fault);
                }
            }
        }
    }
    json.push(b'{');
    let mut first = true;
    for (field, came) in message.fields.iter().zip(&said) {
        let is_emptied = emptied.contains(&field.name);
        let none = field.wanted && field.many != Many::One;
        if field.place == Place::Emptied || (came.is_empty() && !is_emptied && !none) {
            continue;
        }
        if !std::mem::take(&mut first) {
            json.push(b',');
        }
        serde_json::to_writer(&mut *json, &field.said).map_err(|_| Unreadable)?;
        json.push(b':');
        values(field, came, &way(at, &field.said), all, deep, wrongs, json)?;
    }
    json.push(b'}');
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use std::collections::BTreeMap;

    use prost::Message as _;
    use serde_json::{Value, json};

    use super::{FRAME, asked, out};
    use crate::{file, shape, shape::Shape};

    #[derive(Clone, PartialEq, prost::Message)]
    struct Thing {
        #[prost(string, tag = "1")]
        name: String,
        #[prost(int64, tag = "2")]
        left: i64,
        #[prost(string, optional, tag = "3")]
        note: Option<String>,
        #[prost(int32, repeated, tag = "4")]
        numbers: Vec<i32>,
        #[prost(btree_map = "string, bool", tag = "5")]
        marks: BTreeMap<String, bool>,
        #[prost(double, tag = "6")]
        took: f64,
        #[prost(string, tag = "7")]
        any: String,
        #[prost(message, repeated, tag = "8")]
        within: Vec<Self>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    struct Change {
        #[prost(string, optional, tag = "1")]
        id: Option<String>,
        #[prost(string, repeated, tag = "2")]
        only: Vec<String>,
        #[prost(message, optional, tag = "3")]
        body: Option<Changed>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    struct Changed {
        #[prost(string, optional, tag = "1")]
        note: Option<String>,
        #[prost(int64, optional, tag = "2")]
        left: Option<i64>,
        #[prost(btree_map = "string, bool", tag = "3")]
        marks: BTreeMap<String, bool>,
        #[prost(string, repeated, tag = "4")]
        emptied: Vec<String>,
    }

    fn things() -> Shape {
        let edit = |of: &str| json!({"anyOf": [{"type": of}, {"type": "null"}], "x-empties": true});
        let marks = json!({"type": "object", "additionalProperties": {"type": "boolean"}});
        let described = json!({
            "paths": {"/lab/things/{id}": {"patch": {
                "operationId": "things.change",
                "parameters": [
                    {"name": "id", "in": "path", "schema": {"type": "string"}},
                    {"name": "only", "in": "query", "schema": {"type": "array", "items": {"type": "string"}}},
                ],
                "requestBody": {"content": {"application/json": {"schema": {
                    "type": "object",
                    "properties": {"note": edit("string"), "left": edit("integer"), "marks": marks.clone()},
                }}}},
                "responses": {"200": {"content": {"application/json": {
                    "schema": {"$ref": "#/components/schemas/things.Thing"},
                }}}},
            }}},
            "components": {"schemas": {"things.Thing": {
                "type": "object",
                "required": ["name", "left", "numbers", "marks", "took", "any", "within"],
                "properties": {
                    "name": {"type": "string"},
                    "left": {"type": "integer"},
                    "note": {"type": "string"},
                    "numbers": {"type": "array", "items": {"type": "integer", "format": "int32"}},
                    "marks": marks,
                    "took": {"type": "number"},
                    "any": {},
                    "within": {"type": "array", "items": {"$ref": "#/components/schemas/things.Thing"}},
                },
            }}},
        });
        let mut shape = shape::of("lab", &described, &["things"]).unwrap();
        file::number(&mut shape, &file::Kept::default());
        shape
    }

    #[test]
    fn an_answer_is_read_by_others_as_it_is() {
        let shape = things();
        let small = |name: &str| Thing {
            name: name.to_owned(),
            any: "null".to_owned(),
            ..Thing::default()
        };
        let thing = Thing {
            name: "a \"b\"\n\u{1f375} \\".to_owned(),
            left: i64::MIN,
            note: None,
            numbers: vec![0, -1, 300],
            marks: [("x y".to_owned(), true), (String::new(), false)].into(),
            took: 0.25,
            any: r#"{"a": [1, "}"]}"#.to_owned(),
            within: vec![small(&"long ".repeat(50)), small("")],
        };
        let as_json = |one: &Thing| -> Value {
            json!({
                "name": one.name, "left": one.left, "numbers": one.numbers, "marks": one.marks,
                "took": one.took, "within": [], "more": {"unknown": ["]", 1]},
            })
        };
        let mut json = as_json(&thing);
        json["note"] = Value::Null;
        json["within"] = thing.within.iter().map(as_json).collect();
        let any = thing.any.as_str();
        let json =
            json.to_string()
                .replacen("\"more\":", &format!("\"any\" : {any} , \"more\":"), 1);
        let told = out(
            Some(json.as_bytes()),
            shape.services[0].methods[0].gives,
            &shape.messages,
        );
        let told = told.unwrap();
        let mut read = Thing::decode(&told[FRAME..]).unwrap();
        // The first `more` stands in the first within, and there `any` was put in.
        let of = &mut read.within[0];
        assert_eq!(std::mem::take(&mut of.any), any);
        read.any = any.to_owned();
        let mut wanted = thing;
        for one in &mut wanted.within {
            one.any = String::new();
        }
        assert_eq!(read, wanted);
    }

    fn turned(change: &Change) -> Result<(String, Value), Vec<(String, String)>> {
        let shape = things();
        let sent = change.encode_to_vec();
        match asked(&sent, &shape.services[0].methods[0], &shape.messages) {
            Ok(asked) => {
                let body = serde_json::from_slice(&asked.body.unwrap()).unwrap();
                Ok((asked.address, body))
            }
            Err(no) => {
                let faults = no.faults.iter();
                Err(faults
                    .map(|one| (one.field.clone(), one.code.to_string()))
                    .collect())
            }
        }
    }

    #[test]
    fn what_is_said_becomes_the_request_and_what_is_not_is_left_out() {
        let all = Change {
            id: Some("a/../b?c".to_owned()),
            only: vec!["x".to_owned(), "y&z".to_owned()],
            body: Some(Changed {
                note: Some(String::new()),
                marks: [("k\"".to_owned(), true)].into(),
                emptied: vec!["left".to_owned()],
                ..Changed::default()
            }),
        };
        let (address, body) = turned(&all).unwrap();
        assert_eq!(address, "/lab/things/a%2F..%2Fb%3Fc?only=x%2Cy%26z");
        assert_eq!(
            body,
            json!({"note": "", "left": null, "marks": {"k\"": true}})
        );
        let least = Change {
            id: Some("1".to_owned()),
            ..Change::default()
        };
        assert_eq!(
            turned(&least).unwrap(),
            ("/lab/things/1".to_owned(), json!({}))
        );
        let wrong = Change {
            id: None,
            body: Some(Changed {
                left: Some(0),
                emptied: vec!["left".to_owned(), "marks".to_owned(), "none".to_owned()],
                ..Changed::default()
            }),
            ..Change::default()
        };
        let fault = |field: &str, code: &str| (field.to_owned(), code.to_owned());
        assert_eq!(
            turned(&wrong).unwrap_err(),
            [
                fault("id", "required"),
                fault("emptied", "invalid"),
                fault("emptied", "invalid"),
                fault("emptied", "invalid"),
            ]
        );
    }

    #[test]
    fn whatever_is_sent_comes_to_an_end() {
        let shape = things();
        let method = &shape.services[0].methods[0];
        let good = Change {
            id: Some("one".to_owned()),
            only: vec!["x".to_owned()],
            body: Some(Changed {
                note: Some("n".to_owned()),
                left: Some(-1),
                marks: [("k".to_owned(), true)].into(),
                emptied: Vec::new(),
            }),
        }
        .encode_to_vec();
        for at in 0..good.len() {
            let _ = asked(&good[..at], method, &shape.messages);
            for byte in 0..=u8::MAX {
                let mut bad = good.clone();
                bad[at] = byte;
                let _ = asked(&bad, method, &shape.messages);
            }
        }
        for end in [
            "",
            "{",
            "{\"name\"",
            "{\"name\":\"\\",
            "{\"any\":[",
            "[1]",
            "{\"left\":1.5}",
        ] {
            assert!(
                out(Some(end.as_bytes()), method.gives, &shape.messages).is_err(),
                "{end}"
            );
        }
    }
}
