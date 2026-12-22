//! Sealing what is too large to be held at once, such as a copy of the whole database: piece by piece, as it comes. Each such
//! stream has a key of its own, worked out of one of the [`Keys`] and of chance; its pieces are counted and the last is marked, so
//! that none can be changed, left out, put elsewhere or cut off; and it is tied to what it is called.

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

use crate::{
    Keys,
    keys::{head, parted, worked_out},
};

/// So much is sealed at once.
const PIECE: usize = 64 << 10;
const TAG: usize = 16;
const CHANCE: usize = 32;

/// Why a stream cannot be opened.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unsealed {
    #[error("{0} is sealed by the key {1}, which is not among those given")]
    Key(String, String),
    #[error("{0} is not what was sealed under this name, or not all of it, or it was changed")]
    Spoilt(String),
    #[error("{0} cannot be sealed: there is no key, or it is too large")]
    Broken(String),
}

/// Counts its pieces.
struct Pieces {
    what: String,
    key: LessSafeKey,
    nth: u32,
}

impl Pieces {
    fn new(keys: &Keys, what: &str, name: Option<&str>, chance: &[u8]) -> Option<Self> {
        let (_, root) = keys.root(name)?;
        let key = worked_out(root, &[b"stream|", chance, what.as_bytes()])?;
        Some(Self {
            what: what.to_owned(),
            key: LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).ok()?),
            nth: 0,
        })
    }
    /// Never the same again for this key.
    fn nonce(&mut self, last: bool) -> Option<Nonce> {
        let mut nonce = [0; NONCE_LEN];
        nonce[..4].copy_from_slice(&self.nth.to_be_bytes());
        nonce[4] = u8::from(last);
        self.nth = self.nth.checked_add(1)?;
        Some(Nonce::assume_unique_for_key(nonce))
    }
}

pub struct Sealing {
    of: Pieces,
    /// Sealed and not yet taken.
    out: Vec<u8>,
    held: Vec<u8>,
}

impl Sealing {
    /// Takes some more, and gives what is sealed of it so far.
    pub fn push(&mut self, some: &[u8]) -> Result<Vec<u8>, Unsealed> {
        self.held.extend_from_slice(some);
        // What may be the last piece waits: it is sealed as such.
        let whole = self.held.len().saturating_sub(1) / PIECE * PIECE;
        let rest = self.held.split_off(whole);
        let held = std::mem::replace(&mut self.held, rest);
        for piece in held.chunks(PIECE) {
            self.piece(piece, false)?;
        }
        Ok(std::mem::take(&mut self.out))
    }
    /// The end of it, without which it does not open.
    pub fn end(mut self) -> Result<Vec<u8>, Unsealed> {
        let held = std::mem::take(&mut self.held);
        self.piece(&held, true)?;
        Ok(self.out)
    }
    fn piece(&mut self, piece: &[u8], last: bool) -> Result<(), Unsealed> {
        let broken = |of: &Pieces| Unsealed::Broken(of.what.clone());
        let nonce = self.of.nonce(last).ok_or_else(|| broken(&self.of))?;
        let mut text = piece.to_vec();
        let sealed = self
            .of
            .key
            .seal_in_place_append_tag(nonce, Aad::empty(), &mut text);
        sealed.map_err(|_| broken(&self.of))?;
        self.out.append(&mut text);
        Ok(())
    }
}

pub struct Opening<'k> {
    keys: &'k Keys,
    what: String,
    /// None until it has been read by which key it is sealed.
    of: Option<Pieces>,
    held: Vec<u8>,
}

impl Opening<'_> {
    /// Takes some more, and gives what is opened of it so far. All of it is what was sealed, but only [`Opening::end`] says
    /// whether it is the whole.
    pub fn push(&mut self, some: &[u8]) -> Result<Vec<u8>, Unsealed> {
        self.held.extend_from_slice(some);
        if self.of.is_none() && !self.begin()? {
            return Ok(Vec::new());
        }
        let whole = self.held.len().saturating_sub(1) / (PIECE + TAG) * (PIECE + TAG);
        let rest = self.held.split_off(whole);
        let held = std::mem::replace(&mut self.held, rest);
        let mut out = Vec::with_capacity(held.len());
        for piece in held.chunks(PIECE + TAG) {
            self.piece(piece, false, &mut out)?;
        }
        Ok(out)
    }
    pub fn end(mut self) -> Result<Vec<u8>, Unsealed> {
        let (mut out, held) = (Vec::new(), std::mem::take(&mut self.held));
        self.piece(&held, true, &mut out)?;
        Ok(out)
    }

    /// Whether enough has come to know its key.
    fn begin(&mut self) -> Result<bool, Unsealed> {
        let Some(long) = self.held.get(1).map(|n| 2 + usize::from(*n) + CHANCE) else {
            return Ok(false);
        };
        if self.held.len() < long {
            return Ok(false);
        }
        let rest = self.held.split_off(long);
        let first = std::mem::replace(&mut self.held, rest);
        let spoilt = || Unsealed::Spoilt(self.what.clone());
        let (name, chance) = parted(&first).ok_or_else(spoilt)?;
        if !self.keys.has(name) {
            return Err(Unsealed::Key(self.what.clone(), name.to_owned()));
        }
        let of = Pieces::new(self.keys, &self.what, Some(name), chance);
        self.of = Some(of.ok_or_else(spoilt)?);
        Ok(true)
    }
    fn piece(&mut self, piece: &[u8], last: bool, out: &mut Vec<u8>) -> Result<(), Unsealed> {
        let mut text = piece.to_vec();
        let plain = self.of.as_mut().and_then(|of| {
            let nonce = of.nonce(last)?;
            of.key.open_in_place(nonce, Aad::empty(), &mut text).ok()
        });
        let plain = plain.ok_or_else(|| Unsealed::Spoilt(self.what.clone()))?;
        out.extend_from_slice(plain);
        Ok(())
    }
}

impl Keys {
    /// Begins to seal something large, called `what`: under another name it does not open.
    pub fn sealing(&self, what: &str) -> Result<Sealing, Unsealed> {
        let broken = || Unsealed::Broken(what.to_owned());
        let chance: [u8; CHANCE] = {
            let mut chance = [0; CHANCE];
            aws_lc_rs::rand::fill(&mut chance).map_err(|_| broken())?;
            chance
        };
        let (name, _) = self.root(None).ok_or_else(broken)?;
        let out = [head(name), chance.to_vec()].concat();
        let of = Pieces::new(self, what, None, &chance).ok_or_else(broken)?;
        Ok(Sealing {
            of,
            out,
            held: Vec::new(),
        })
    }
    /// Begins to open it, by whichever of the keys sealed it.
    pub fn opening(&self, what: &str) -> Opening<'_> {
        Opening {
            keys: self,
            what: what.to_owned(),
            of: None,
            held: Vec::new(),
        }
    }
    /// Whether something sealed is as long as what had this length would be, by any of the keys.
    pub fn fits(&self, plain: u64, sealed: u64) -> bool {
        let pieces = plain.div_ceil(PIECE as u64).max(1);
        let long = |name: &str| 2 + name.len() + CHANCE;
        let mut names = self.names();
        names.any(|name| long(name) as u64 + plain + pieces * TAG as u64 == sealed)
    }
}
