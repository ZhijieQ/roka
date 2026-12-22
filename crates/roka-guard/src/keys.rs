//! The keys of the program: what is kept sealed, what is given out and has to come back as it was, and marks by which
//! something sealed is found. Nothing else does any of this by itself.
//!
//! There are several keys: the first seals, the others only open what they sealed, until it is all sealed anew by the first
//! and they can go. Of each a key for every [`Purpose`] is worked out, so that one that gets out gives nothing away of the rest.

use std::{
    fmt,
    sync::{PoisonError, RwLock},
};

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey},
    hkdf::{HKDF_SHA256, Prk, Salt},
    hmac,
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use uuid::Uuid;

/// What a key is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// What second factors are worked out from.
    SecondFactor,
    /// The columns that are kept sealed.
    Field,
    /// What a browser holds for us, and cannot read.
    Cookie,
    /// What is given out to be read and comes back unchanged: addresses, and where in a list somebody is.
    Link,
}

impl Purpose {
    const ALL: [Self; 4] = [Self::SecondFactor, Self::Field, Self::Cookie, Self::Link];

    /// Goes into the key: another word, and what was sealed is lost.
    fn word(self) -> &'static str {
        match self {
            Self::SecondFactor => "second factor",
            Self::Field => "field",
            Self::Cookie => "cookie",
            Self::Link => "link",
        }
    }
}

/// A column of a table that holds something sealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub purpose: Purpose,
    pub table: &'static str,
    /// The column with the id of the row, which what is sealed is tied to.
    pub id: &'static str,
    pub column: &'static str,
    /// Beside it, in a column called as it with `_find` behind, is a mark to find it by.
    pub find: bool,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.table, self.column)
    }
}

/// Why something sealed cannot be opened, or nothing be sealed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Shut {
    #[error("{0} is sealed by the key {1}, which APP_KEYS does not have")]
    Key(Place, String),
    #[error("what is in {0} was not sealed there, or is not as it was")]
    Spoilt(Place),
    /// Nobody would seal it anew, nor miss its key.
    #[error("{0} is no place that was told of (Keys::keeps)")]
    Place(Place),
    #[error("it cannot be sealed")]
    Broken,
}

/// The form of what is sealed: this, how long the name of the key is, its name, a nonce, and the text with its tag.
const FORM: u8 = 1;

/// All keys there are, the one in use first. Without any nothing is sealed or signed.
#[derive(Default)]
pub struct Keys {
    all: Vec<One>,
    places: RwLock<Vec<Place>>,
}

struct One {
    name: String,
    root: Prk,
    /// As [`Purpose::ALL`] has them.
    of: Vec<Own>,
}

/// What is worked out of a key for one purpose.
struct Own {
    seals: RandomizedNonceKey,
    signs: hmac::Key,
    marks: hmac::Key,
}

impl Own {
    fn of(root: &Prk, purpose: Purpose) -> Option<Self> {
        let part = |act: &str| worked_out(root, &[purpose.word().as_bytes(), b"|", act.as_bytes()]);
        let mac = |key: [u8; 32]| hmac::Key::new(hmac::HMAC_SHA256, &key);
        Some(Self {
            seals: RandomizedNonceKey::new(&AES_256_GCM, &part("seal")?).ok()?,
            signs: mac(part("sign")?),
            marks: mac(part("find")?),
        })
    }
}

/// Another key, out of one.
pub(crate) fn worked_out(root: &Prk, info: &[&[u8]]) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    let okm = root.expand(info, HKDF_SHA256).ok()?;
    okm.fill(&mut out).ok().map(|()| out)
}

/// What a key is called stands in what it sealed and signed.
fn name_fits(name: &str) -> bool {
    (1..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl Keys {
    /// Reads `name:key,name:key`, the one in use first; a key is 32 random bytes or more, in hex. What is wrong is told without
    /// telling a key.
    pub fn read(said: &str) -> Result<Self, String> {
        let mut seen: Vec<(String, Vec<u8>)> = Vec::new();
        for (nth, one) in said.split(',').enumerate() {
            let nth = nth + 1;
            let (name, key) = one
                .trim()
                .split_once(':')
                .ok_or_else(|| format!("key {nth} is not written name:key"))?;
            if !name_fits(name) {
                return Err(format!(
                    "what key {nth} is called is not 1 to 16 letters, digits and -"
                ));
            }
            let key = hex::decode(key)
                .ok()
                .filter(|key| key.len() >= 32)
                .ok_or_else(|| {
                    format!(
                        "the key {name} is not 64 hexadecimal digits or more (openssl rand -hex 32)"
                    )
                })?;
            if seen.iter().any(|(n, k)| n == name || *k == key) {
                return Err(format!("the key {name} is there twice"));
            }
            seen.push((name.to_owned(), key));
        }
        let one = |(name, key): (String, Vec<u8>)| {
            let root = Salt::new(HKDF_SHA256, b"roka").extract(&key);
            let of: Option<_> = Purpose::ALL
                .into_iter()
                .map(|p| Own::of(&root, p))
                .collect();
            let of = of?;
            Some(One { name, root, of })
        };
        let all: Option<Vec<One>> = seen.into_iter().map(one).collect();
        Ok(Self {
            all: all.ok_or("no keys can be worked out")?,
            places: RwLock::default(),
        })
    }

    /// Tells of places where something sealed is kept. Only there it can be: so each is found when the keys are changed.
    pub fn keeps(&self, places: &[Place]) {
        let mut all = self.places.write().unwrap_or_else(PoisonError::into_inner);
        for place in places {
            if !all.contains(place) {
                all.push(*place);
            }
        }
    }
    /// Every place there is.
    pub fn places(&self) -> Vec<Place> {
        let mut all = self
            .places
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        all.sort_by_key(|p| (p.table, p.column));
        all
    }

    /// How what the first key seals begins, and nothing else does.
    pub fn begins(&self) -> Vec<u8> {
        self.all
            .first()
            .map_or_else(Vec::new, |one| head(&one.name))
    }
    /// Whether there is a key of this name.
    pub fn has(&self, name: &str) -> bool {
        self.all.iter().any(|one| one.name == name)
    }
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.all.iter().map(|one| one.name.as_str())
    }
    /// The name of the key in use.
    pub fn first(&self) -> &str {
        self.all.first().map_or("", |one| &one.name)
    }

    /// The key in use, or the one of this name, to work others out of.
    pub(crate) fn root(&self, name: Option<&str>) -> Option<(&str, &Prk)> {
        let mut all = self.all.iter();
        let one = all.find(|one| name.is_none_or(|name| one.name == name))?;
        Some((&one.name, &one.root))
    }

    /// Seals something for one row of a place: in another row, or another column, it does not open.
    pub fn seal(&self, at: &Place, id: Uuid, plain: &[u8]) -> Result<Vec<u8>, Shut> {
        let told = self.places.read().unwrap_or_else(PoisonError::into_inner);
        if !told.contains(at) {
            return Err(Shut::Place(*at));
        }
        self.close(at.purpose, &tied(at, id), plain)
    }
    pub fn open(&self, at: &Place, id: Uuid, sealed: &[u8]) -> Result<Vec<u8>, Shut> {
        let Some((name, _)) = parted(sealed) else {
            return Err(Shut::Spoilt(*at));
        };
        if !self.has(name) {
            return Err(Shut::Key(*at, name.to_owned()));
        }
        self.opened(at.purpose, &tied(at, id), sealed)
            .ok_or(Shut::Spoilt(*at))
    }

    /// What something sealed is found by: the same for the same text, whatever blanks and capitals it is written with, and for
    /// nothing else. By each key there is, the one in use first: until all is sealed anew it may be there by any.
    pub fn marks(&self, at: &Place, plain: &str) -> Vec<Vec<u8>> {
        let mut text = format!("{at}|");
        let plain = plain.chars().filter(|c| !c.is_whitespace());
        text.extend(plain.flat_map(char::to_lowercase));
        let mark = |one: &One| hmac::sign(&own(one, at.purpose).marks, text.as_bytes());
        self.all.iter().map(|o| mark(o).as_ref().to_vec()).collect()
    }
    /// By the key in use, as it is kept.
    pub fn mark(&self, at: &Place, plain: &str) -> Vec<u8> {
        self.marks(at, plain).into_iter().next().unwrap_or_default()
    }

    /// Seals something for a browser to hold; `what` it is, so that nothing else passes for it. How long it is good is for whoever
    /// opens it to say.
    pub fn lend(&self, what: &str, plain: &[u8]) -> Result<String, Shut> {
        let sealed = self.close(Purpose::Cookie, what.as_bytes(), plain)?;
        Ok(BASE64_URL_SAFE_NO_PAD.encode(sealed))
    }
    /// What was lent; none where it was not, or is not as it was.
    pub fn back(&self, what: &str, lent: &str) -> Option<Vec<u8>> {
        let sealed = BASE64_URL_SAFE_NO_PAD.decode(lent).ok()?;
        self.opened(Purpose::Cookie, what.as_bytes(), &sealed)
    }

    /// Signs what is given out for anybody to read; `what` it is, so that the signature does for nothing else.
    pub fn sign(&self, what: &str, said: &[u8]) -> String {
        let Some(one) = self.all.first() else {
            return String::new();
        };
        let signed = hmac::sign(&own(one, Purpose::Link).signs, &named(what, said));
        format!("{}.{}", one.name, BASE64_URL_SAFE_NO_PAD.encode(signed))
    }
    /// Whether one of the keys has signed this.
    pub fn signed(&self, what: &str, said: &[u8], signature: &str) -> bool {
        let found = signature.split_once('.').and_then(|(name, signed)| {
            let one = self.all.iter().find(|one| one.name == name)?;
            Some((one, BASE64_URL_SAFE_NO_PAD.decode(signed).ok()?))
        });
        found.is_some_and(|(one, signed)| {
            hmac::verify(&own(one, Purpose::Link).signs, &named(what, said), &signed).is_ok()
        })
    }

    fn close(&self, purpose: Purpose, to: &[u8], plain: &[u8]) -> Result<Vec<u8>, Shut> {
        let one = self.all.first().ok_or(Shut::Broken)?;
        let (mut out, mut text) = (head(&one.name), plain.to_vec());
        let to = [out.as_slice(), to].concat();
        let nonce = own(one, purpose)
            .seals
            .seal_in_place_append_tag(Aad::from(to), &mut text)
            .map_err(|_| Shut::Broken)?;
        out.extend_from_slice(nonce.as_ref());
        out.append(&mut text);
        Ok(out)
    }
    fn opened(&self, purpose: Purpose, to: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let (name, rest) = parted(sealed)?;
        let one = self.all.iter().find(|one| one.name == name)?;
        let (nonce, text) = rest.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let (to, mut text) = ([&head(name), to].concat(), text.to_vec());
        let seals = &own(one, purpose).seals;
        let plain = seals.open_in_place(nonce, Aad::from(to), &mut text).ok()?;
        Some(plain.to_vec())
    }
}

/// Never what they are.
impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.all.iter().map(|one| &one.name))
            .finish()
    }
}

fn own(one: &One, purpose: Purpose) -> &Own {
    &one.of[purpose as usize]
}

pub(crate) fn head(name: &str) -> Vec<u8> {
    // No name is longer than 16.
    let long = u8::try_from(name.len()).unwrap_or_default();
    [&[FORM, long], name.as_bytes()].concat()
}

/// The name of the key something is sealed by, and what follows it.
pub(crate) fn parted(sealed: &[u8]) -> Option<(&str, &[u8])> {
    let (&[form, long], rest) = sealed.split_first_chunk()?;
    let (name, rest) = rest.split_at_checked(usize::from(long))?;
    let name = std::str::from_utf8(name).ok()?;
    (form == FORM && name_fits(name)).then_some((name, rest))
}

/// What something sealed is tied to. No name of a table or a column has a | in it.
fn tied(at: &Place, id: Uuid) -> Vec<u8> {
    [
        format!("{}|{}|", at.table, at.column).as_bytes(),
        id.as_bytes(),
    ]
    .concat()
}

/// So that none can be read as another, however the two are cut.
fn named(what: &str, said: &[u8]) -> Vec<u8> {
    [&(what.len() as u64).to_be_bytes(), what.as_bytes(), said].concat()
}

/// Makes a text that cannot be kept into one that can be known again: the same for the same, and nothing is found out of it
/// without the key. For the audit, where such marks stay for years: its key is one of its own and is not changed.
pub struct Marks(hmac::Key);

impl Marks {
    pub fn new(key: &str) -> Self {
        Self(hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes()))
    }
    pub fn of(&self, text: &str) -> Vec<u8> {
        hmac::sign(&self.0, text.as_bytes()).as_ref().to_vec()
    }
}
