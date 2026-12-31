use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use std::{
    borrow::Cow,
    cmp::Ordering,
    hash::{Hash, Hasher},
};
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type, private::BytesMut};

/// A number somebody else gave. It is kept in a `text` column and shown as it was written, `PO 12` or `aB-12`, only without the blanks
/// around it and the letters nobody sees; and two are the same (`==`, a rule, a filter, `?search=`) however they were written: ` f-1`,
/// `F–1` and `Ｆ-1` are one. In the database that is `roka.serial(…)`, and what no two rows may have the same is said with it:
/// `CREATE UNIQUE INDEX … ON orders.bill (roka.serial(their_no))`.
/// Of one to 100 letters. Where small and capital letters are two things (a token, the id of a payment somewhere else), it is a `String`.
#[derive(Clone, Debug)]
pub struct Serial(String);

/// Nothing is left of it without the blanks, or it has over 100 letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("no serial: it has from 1 to 100 letters, and not only blanks")]
pub struct NoSerial;

const MOST: usize = 100;

fn is_unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{feff}')
}

impl Serial {
    /// As it was written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Which one it is, however it was written: in capitals, without blanks, wide letters made narrow, every dash a hyphen. Two are the same
    /// where this is: for a map by them, or to find one in what somebody else sent. It is never what is shown.
    pub fn which(&self) -> Cow<'_, str> {
        let is_plain = |b: u8| b.is_ascii_graphic() && !b.is_ascii_lowercase();
        if self.0.bytes().all(is_plain) {
            return Cow::Borrowed(&self.0);
        }
        let plain = |c: char| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            c => c,
        };
        let seen = self.0.chars();
        let seen = seen.filter(|c| !c.is_whitespace() && !is_unseen(*c));
        seen.map(plain).flat_map(char::to_uppercase).collect()
    }
}
impl PartialEq for Serial {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || self.which() == other.which()
    }
}
impl Eq for Serial {}
impl PartialOrd for Serial {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Serial {
    fn cmp(&self, other: &Self) -> Ordering {
        self.which().cmp(&other.which())
    }
}
impl Hash for Serial {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.which().hash(state);
    }
}

impl std::str::FromStr for Serial {
    type Err = NoSerial;
    fn from_str(written: &str) -> Result<Self, NoSerial> {
        let seen = written.chars();
        let seen = seen.filter(|c| c.is_whitespace() || !is_unseen(*c));
        let seen: String = seen.map(|c| if c.is_control() { ' ' } else { c }).collect();
        let written = seen.trim();
        if written.is_empty() || written.chars().count() > MOST {
            return Err(NoSerial);
        }
        Ok(Self(written.to_owned()))
    }
}
impl TryFrom<String> for Serial {
    type Error = NoSerial;
    fn try_from(written: String) -> Result<Self, NoSerial> {
        written.parse()
    }
}
impl From<Serial> for String {
    fn from(serial: Serial) -> Self {
        serial.0
    }
}
impl AsRef<str> for Serial {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Display for Serial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(&self.0)
    }
}

impl Serialize for Serial {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Serial {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let written = Cow::<'de, str>::deserialize(d)?;
        written.parse().map_err(D::Error::custom)
    }
}

type SqlError = Box<dyn std::error::Error + Sync + Send>;

impl ToSql for Serial {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.0.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <String as ToSql>::accepts(ty)
    }
    tokio_postgres::types::to_sql_checked!();
}
impl<'a> FromSql<'a> for Serial {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, SqlError> {
        Ok(<&str as FromSql>::from_sql(ty, raw)?.parse()?)
    }
    fn accepts(ty: &Type) -> bool {
        <&str as FromSql>::accepts(ty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(written: &str) -> Serial {
        written.parse().unwrap()
    }
    fn unescaped(text: &str) -> String {
        let mut parts = text.split("\\u{");
        let mut out = parts.next().unwrap().to_owned();
        for part in parts {
            let (code, rest) = part.split_once('}').unwrap();
            let c = u32::from_str_radix(code, 16).ok().and_then(char::from_u32);
            out.push(c.unwrap());
            out.push_str(rest);
        }
        out
    }

    #[test]
    fn it_is_kept_as_it_was_written_and_is_one_however_that_was() {
        let list = include_str!("serials.tsv");
        assert!(list.lines().count() > 10);
        for line in list.lines() {
            let all: Vec<_> = line.split('\t').map(unescaped).collect();
            let [written, kept, which] = all.as_slice() else {
                panic!("{line}")
            };
            let serial = of(written);
            assert_eq!((serial.as_str(), &*serial.which()), (&**kept, &**which));
            assert_eq!((&serial, &serial), (&of(kept), &of(which)));
        }
        let letters = (0..0x4_0000).chain(0xE_0000..0xE_1000);
        for c in letters.filter_map(char::from_u32) {
            let Ok(once) = c.to_string().parse::<Serial>() else {
                continue;
            };
            assert_eq!(of(&once.which()).which(), once.which(), "{c:?}");
        }
        let json = serde_json::from_str::<Serial>("\" f-1\"").unwrap();
        assert_eq!(serde_json::to_string(&json).unwrap(), "\"f-1\"");
        let all = std::collections::HashSet::from([of("f-1"), of("F–1"), of("F-2")]);
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn nothing_is_none_and_neither_is_a_whole_page() {
        for no in ["", " ", "\u{200b}", &"x".repeat(101)] {
            assert!(no.parse::<Serial>().is_err(), "{no:?}");
        }
        assert!("x".repeat(100).parse::<Serial>().is_ok());
        assert!(serde_json::from_str::<Serial>("1").is_err());
        assert!(Serial::from_sql(&Type::TEXT, b" ").is_err());
    }
}
