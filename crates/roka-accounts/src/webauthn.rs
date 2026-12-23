//! What a site asks of passkeys and how it checks what they answer, after WebAuthn Level 3 (<https://www.w3.org/TR/webauthn-3/>):
//! §7.1 for a new one, §7.2 for one that signs. Only what is asked for here is taken: no page of another site, nor one within
//! another's, and always with his finger, face or PIN.
//!
//! What vouches for the make of an authenticator (its attestation) is not asked for and not looked at: nothing here goes by it.

use aws_lc_rs::{
    digest::{SHA256, digest},
    encoding::AsDer,
    signature::{
        ECDSA_P256_SHA256_ASN1, ParsedPublicKey, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents,
    },
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

/// ECDSA with P-256 and RSA with PKCS #1, each with SHA-256: every authenticator has one of them.
const ES256: i128 = -7;
const RS256: i128 = -257;

/// The longest id of a key there may be, and the longest public key: one of 8192 bits is half of it.
const LONGEST_ID: usize = 1023;
const LONGEST_KEY: usize = 2048;

/// How it is reached, as the standard names it: what is none of these is passed over.
const REACHED: [&str; 6] = ["ble", "hybrid", "internal", "nfc", "smart-card", "usb"];

/// Why an answer is not taken; only for the log.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Wrong {
    #[error("it is not put together as an answer is")]
    Form,
    #[error("it is an answer to something else")]
    Challenge,
    #[error("it is of another site, or of a page within another's")]
    Origin,
    #[error("nobody was there, or did not show that it is he")]
    Unverified,
    #[error("its key is none that was asked for")]
    Key,
    #[error("the signature is not by its key")]
    Signature,
    #[error("its counter did not go up: there may be a second one")]
    Copied,
    #[error("it is not the key it was: whether it can be copied to other devices has changed")]
    Changed,
}

/// The site passkeys are made for: its host, which is never to change, and the very address people open.
pub(crate) struct Site {
    host: String,
    origin: String,
    name: String,
}

/// A key, as it is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub id: Vec<u8>,
    /// The public key (COSE), with nothing in it but what checks a signature.
    pub public: Vec<u8>,
    pub counter: u32,
    /// It may be copied to his other devices, by whoever keeps his passwords.
    pub copies: bool,
    pub reached: Vec<String>,
}

/// What a browser sends: `PublicKeyCredential.toJSON()`.
#[derive(Deserialize)]
struct Credential<R> {
    id: String,
    #[serde(rename = "rawId")]
    raw_id: String,
    r#type: String,
    response: R,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Made {
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    attestation_object: String,
    transports: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signed {
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    authenticator_data: String,
    signature: String,
    user_handle: Option<String>,
}

/// What the browser says it was asked, where.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    r#type: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
    top_origin: Option<String>,
}

/// An answer by a passkey, before anybody knows whether it holds: by which key, and whose it says it is.
pub(crate) struct Answer {
    pub key: Vec<u8>,
    pub account: Option<Uuid>,
    signed: Signed,
}

fn bytes(said: &str) -> Result<Vec<u8>, Wrong> {
    B64.decode(said).map_err(|_| Wrong::Form)
}

impl<R: for<'a> Deserialize<'a>> Credential<R> {
    /// The same key said twice, and its id.
    fn read(answer: Value) -> Result<(Vec<u8>, R), Wrong> {
        let read: Self = serde_json::from_value(answer).map_err(|_| Wrong::Form)?;
        let id = bytes(&read.id)?;
        let whole = read.r#type == "public-key" && read.id == read.raw_id;
        if !whole || id.is_empty() || id.len() > LONGEST_ID {
            return Err(Wrong::Form);
        }
        Ok((id, read.response))
    }
}

impl Answer {
    pub(crate) fn read(answer: Value) -> Result<Self, Wrong> {
        let (key, signed) = Credential::<Signed>::read(answer)?;
        // Some write nothing at all where they do not say it.
        let user = signed.user_handle.as_deref().filter(|u| !u.is_empty());
        let user = user.map(bytes).transpose()?;
        let account = user.map(|user| Uuid::from_slice(&user));
        Ok(Self {
            key,
            account: account.transpose().map_err(|_| Wrong::Form)?,
            signed,
        })
    }
}

impl Site {
    pub(crate) fn new(public_url: &str, name: &str) -> anyhow::Result<Self> {
        let url = Url::parse(public_url)?;
        let host = url
            .domain()
            .ok_or_else(|| anyhow::anyhow!("{public_url} has no name of a host"))?;
        Ok(Self {
            host: host.to_owned(),
            origin: url.origin().ascii_serialization(),
            name: name.to_owned(),
        })
    }

    /// What `navigator.credentials.create` is given: a key kept on the device itself, for he signs in by it without saying first
    /// who he is, and only such a one is found then. Those he `has` are not made twice.
    pub(crate) fn asks_to_make(
        &self,
        challenge: &[u8],
        (account, login, called): (Uuid, &str, &str),
        has: &[Key],
    ) -> Value {
        let known = |alg: i128| json!({"type": "public-key", "alg": alg});
        json!({ "publicKey": {
            "rp": {"id": self.host, "name": self.name},
            "user": {"id": B64.encode(account.as_bytes()), "name": login, "displayName": called},
            "challenge": B64.encode(challenge),
            "pubKeyCredParams": [known(ES256), known(RS256)],
            "timeout": 300_000,
            "excludeCredentials": listed(has),
            "authenticatorSelection": {
                "residentKey": "required", "requireResidentKey": true, "userVerification": "required"
            },
            "attestation": "none",
            // A security key tells nobody that it has this one before he shows that it is he.
            "extensions": {
                "credentialProtectionPolicy": "userVerificationRequired",
                "enforceCredentialProtectionPolicy": false
            }
        }})
    }

    /// What `navigator.credentials.get` is given: any passkey of this site, or one of `his`.
    pub(crate) fn asks_to_sign(&self, challenge: &[u8], his: &[Key]) -> Value {
        json!({ "publicKey": {
            "rpId": self.host,
            "challenge": B64.encode(challenge),
            "timeout": 300_000,
            "allowCredentials": listed(his),
            "userVerification": "required"
        }})
    }

    /// The key his device made for what was asked by `challenge`.
    pub(crate) fn made(&self, challenge: &[u8], answer: Value) -> Result<Key, Wrong> {
        let (id, made) = Credential::<Made>::read(answer)?;
        self.said(&made.client_data, "webauthn.create", challenge)?;
        let whole = bytes(&made.attestation_object)?;
        let object = cbor::read(&whole).ok_or(Wrong::Form)?;
        let data = object.text("authData").and_then(Cbor::bytes);
        // Not looked at, but it has to be one: a name of its form, and what that form says.
        let vouched = matches!(object.text("fmt"), Some(Cbor::Text(_)))
            && matches!(object.text("attStmt"), Some(Cbor::Map(_)));
        let data = data.filter(|_| vouched).ok_or(Wrong::Form)?;
        let data = self.authenticator(data)?;
        let (named, public) = data.made.ok_or(Wrong::Form)?;
        if named != id {
            return Err(Wrong::Form);
        }
        if public.len() > LONGEST_KEY {
            return Err(Wrong::Form);
        }
        let public = Public::read(public).ok_or(Wrong::Key)?;
        public.checks().ok_or(Wrong::Key)?;
        let mut reached = made.transports.unwrap_or_default();
        reached.retain(|one| REACHED.contains(&one.as_str()));
        reached.sort_unstable();
        reached.dedup();
        Ok(Key {
            id,
            public: public.written(),
            counter: data.counter,
            copies: data.copies,
            reached,
        })
    }

    /// That this key signed what was asked by `challenge`: how far its counter is now.
    pub(crate) fn signed(
        &self,
        challenge: &[u8],
        key: &Key,
        answer: &Answer,
    ) -> Result<u32, Wrong> {
        if answer.key != key.id {
            return Err(Wrong::Key);
        }
        let client = self.said(&answer.signed.client_data, "webauthn.get", challenge)?;
        let mut whole = bytes(&answer.signed.authenticator_data)?;
        let data = self.authenticator(&whole)?;
        let (counter, copies) = (data.counter, data.copies);
        whole.extend(digest(&SHA256, &client).as_ref());
        let signature = bytes(&answer.signed.signature)?;
        let public = Public::read(&key.public).and_then(|key| key.checks());
        let public = public.ok_or(Wrong::Key)?;
        let holds = public.verify_sig(&whole, &signature);
        holds.map_err(|_| Wrong::Signature)?;
        if copies != key.copies {
            return Err(Wrong::Changed);
        }
        // One that counts goes up each time; one that is copied to other devices does not count.
        if (counter > 0 || key.counter > 0) && counter <= key.counter {
            return Err(Wrong::Copied);
        }
        Ok(counter)
    }

    /// What the browser says it was asked, as it is signed: this, by this site, on a page of its own.
    fn said(&self, client_data: &str, what: &str, challenge: &[u8]) -> Result<Vec<u8>, Wrong> {
        let client = bytes(client_data)?;
        // All of it is text, also what is not looked at.
        let text = str::from_utf8(&client).map_err(|_| Wrong::Form)?;
        let said: ClientData = serde_json::from_str(text).map_err(|_| Wrong::Form)?;
        if said.r#type != what || said.challenge != B64.encode(challenge) {
            return Err(Wrong::Challenge);
        }
        if said.origin != self.origin || said.cross_origin || said.top_origin.is_some() {
            return Err(Wrong::Origin);
        }
        Ok(client)
    }

    /// What the authenticator says (§6.1): 32 bytes for which site, a byte of what was shown, its counter, then the key it made and
    /// what it says besides, each where the byte says so, and nothing after them.
    fn authenticator<'a>(&self, data: &'a [u8]) -> Result<Authenticator<'a>, Wrong> {
        const PRESENT: u8 = 1;
        const VERIFIED: u8 = 1 << 2;
        const COPIES: u8 = 1 << 3;
        const COPIED: u8 = 1 << 4;
        const MADE: u8 = 1 << 6;
        const MORE: u8 = 1 << 7;
        let mut from = data;
        let mut take = |many: usize| {
            let (some, rest) = from.split_at_checked(many)?;
            from = rest;
            Some(some)
        };
        let site = take(32).ok_or(Wrong::Form)?;
        let shown = take(1).ok_or(Wrong::Form)?[0];
        let counter = take(4).and_then(|c| c.try_into().ok()).ok_or(Wrong::Form)?;
        if site != digest(&SHA256, self.host.as_bytes()).as_ref() {
            return Err(Wrong::Origin);
        }
        if shown & PRESENT == 0 || shown & VERIFIED == 0 {
            return Err(Wrong::Unverified);
        }
        let copies = shown & COPIES != 0;
        if shown & COPIED != 0 && !copies {
            return Err(Wrong::Form);
        }
        let made = if shown & MADE == 0 {
            None
        } else {
            take(16).ok_or(Wrong::Form)?; // of what make it is
            let long = take(2).and_then(|l| l.try_into().ok()).ok_or(Wrong::Form)?;
            let id = take(usize::from(u16::from_be_bytes(long))).ok_or(Wrong::Form)?;
            let (_, rest) = cbor::one(from).ok_or(Wrong::Form)?;
            let public = &from[..from.len() - rest.len()];
            from = rest;
            Some((id, public))
        };
        if shown & MORE != 0 {
            let (more, rest) = cbor::one(from).ok_or(Wrong::Form)?;
            if !matches!(more, Cbor::Map(_)) {
                return Err(Wrong::Form);
            }
            from = rest;
        }
        if !from.is_empty() {
            return Err(Wrong::Form);
        }
        Ok(Authenticator {
            counter: u32::from_be_bytes(counter),
            copies,
            made,
        })
    }
}

struct Authenticator<'a> {
    counter: u32,
    copies: bool,
    /// The id and the public key of the one it made.
    made: Option<(&'a [u8], &'a [u8])>,
}

fn listed(keys: &[Key]) -> Value {
    let one = |key: &Key| {
        let mut one = json!({"type": "public-key", "id": B64.encode(&key.id)});
        if !key.reached.is_empty() {
            one["transports"] = json!(key.reached);
        }
        one
    };
    keys.iter().map(one).collect()
}

/// What of a key checks a signature, out of how the authenticator wrote it (COSE, RFC 9053 and RFC 8230): only of the two kinds that
/// are asked for.
enum Public<'a> {
    /// A point of P-256, each half of it.
    Point(&'a [u8], &'a [u8]),
    /// A modulus and an exponent.
    Rsa(&'a [u8], &'a [u8]),
}

impl<'a> Public<'a> {
    fn read(cose: &'a [u8]) -> Option<Self> {
        let key = cbor::read(cose)?;
        let number = |label: i128| key.at(label).and_then(Cbor::number);
        let part = |label: i128| key.at(label).and_then(Cbor::bytes);
        match (number(1)?, number(3)?) {
            (2, ES256) if number(-1)? == 1 => Some(Self::Point(part(-2)?, part(-3)?)),
            (3, RS256) => Some(Self::Rsa(part(-1)?, part(-2)?)),
            _ => None,
        }
    }

    /// Written anew, the same way whoever wrote it. What else stood in it is not kept: a careless device could have put the private part
    /// there.
    fn written(&self) -> Vec<u8> {
        match self {
            Self::Point(x, y) => cbor::map(&[
                (1, Cbor::Number(2)),
                (3, Cbor::Number(ES256)),
                (-1, Cbor::Number(1)),
                (-2, Cbor::Bytes(x)),
                (-3, Cbor::Bytes(y)),
            ]),
            Self::Rsa(n, e) => cbor::map(&[
                (1, Cbor::Number(3)),
                (3, Cbor::Number(RS256)),
                (-1, Cbor::Bytes(n)),
                (-2, Cbor::Bytes(e)),
            ]),
        }
    }

    /// The key that checks: a point that lies on its curve, or a modulus of 2048 bits at least.
    fn checks(&self) -> Option<ParsedPublicKey> {
        match *self {
            Self::Point(x, y) => {
                if x.len() != 32 || y.len() != 32 {
                    return None;
                }
                let point = [&[4], x, y].concat();
                ParsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &point).ok()
            }
            Self::Rsa(n, e) => {
                let bits = n.len() * 8 - n.first()?.leading_zeros() as usize;
                if !(2048..=8192).contains(&bits) {
                    return None;
                }
                let der = RsaPublicKeyComponents { n, e }.as_der().ok()?;
                ParsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, der.as_ref()).ok()
            }
        }
    }
}

use cbor::Cbor;

/// CBOR (RFC 8949) as authenticators write it: every length said beforehand, no tags, nothing deep.
mod cbor {
    #[derive(Clone, Debug, PartialEq)]
    pub(super) enum Cbor<'a> {
        Number(i128),
        Bytes(&'a [u8]),
        Text(&'a str),
        List(Vec<Cbor<'a>>),
        Map(Vec<(Cbor<'a>, Cbor<'a>)>),
        /// Yes, no, none, and fractions: nothing here goes by them.
        Other,
    }

    /// What stands deeper is no authenticator's, nor a list or a map of more.
    const DEEPEST: usize = 8;
    const MOST: u64 = 64;

    /// One value, and nothing after it.
    pub(super) fn read(from: &[u8]) -> Option<Cbor<'_>> {
        let (value, rest) = one(from)?;
        rest.is_empty().then_some(value)
    }

    /// One value, and what stands after it.
    pub(super) fn one(from: &[u8]) -> Option<(Cbor<'_>, &[u8])> {
        let mut rest = from;
        let value = value(&mut rest, 0)?;
        Some((value, rest))
    }

    fn value<'a>(from: &mut &'a [u8], deep: usize) -> Option<Cbor<'a>> {
        if deep > DEEPEST {
            return None;
        }
        let head = *from.split_off_first()?;
        let (kind, small) = (head >> 5, head & 0x1f);
        let long = match small {
            0..24 => 0,
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return None,
        };
        let said = from.split_off(..long)?;
        let said = said.iter().fold(0, |n, b| n << 8 | u64::from(*b));
        let count = if long == 0 { u64::from(small) } else { said };
        match kind {
            0 => Some(Cbor::Number(i128::from(count))),
            1 => Some(Cbor::Number(-1 - i128::from(count))),
            2 | 3 => {
                let some = from.split_off(..usize::try_from(count).ok()?)?;
                if kind == 2 {
                    return Some(Cbor::Bytes(some));
                }
                std::str::from_utf8(some).ok().map(Cbor::Text)
            }
            4 | 5 if count > MOST => None,
            4 => {
                let mut all = Vec::new();
                for _ in 0..count {
                    all.push(value(from, deep + 1)?);
                }
                Some(Cbor::List(all))
            }
            5 => {
                let mut all: Vec<(Cbor<'a>, Cbor<'a>)> = Vec::new();
                for _ in 0..count {
                    let name = value(from, deep + 1)?;
                    if !matches!(name, Cbor::Number(_) | Cbor::Text(_)) {
                        return None;
                    }
                    // Said twice, two readers could take different ones.
                    if all.iter().any(|(there, _)| *there == name) {
                        return None;
                    }
                    all.push((name, value(from, deep + 1)?));
                }
                Some(Cbor::Map(all))
            }
            7 => Some(Cbor::Other),
            _ => None,
        }
    }

    /// A map of numbers and bytes by numbers, each length as short as it can be said.
    pub(super) fn map(all: &[(i128, Cbor<'_>)]) -> Vec<u8> {
        fn head(to: &mut Vec<u8>, kind: u8, count: u64) {
            let said = count.to_be_bytes();
            let (small, long) = match count {
                0..24 => (said[7], 0),
                24..0x100 => (24, 1),
                0x100..0x1_0000 => (25, 2),
                0x1_0000..0x1_0000_0000 => (26, 4),
                _ => (27, 8),
            };
            to.push(kind << 5 | small);
            to.extend(&said[8 - long..]);
        }
        fn number(to: &mut Vec<u8>, n: i128) {
            let (kind, count) = if n < 0 { (1, -1 - n) } else { (0, n) };
            head(to, kind, u64::try_from(count).unwrap_or(u64::MAX));
        }
        let mut to = Vec::new();
        head(&mut to, 5, all.len() as u64);
        for (label, value) in all {
            number(&mut to, *label);
            match value {
                Cbor::Number(n) => number(&mut to, *n),
                Cbor::Bytes(some) => {
                    head(&mut to, 2, some.len() as u64);
                    to.extend(*some);
                }
                Cbor::Text(_) | Cbor::List(_) | Cbor::Map(_) | Cbor::Other => {}
            }
        }
        to
    }

    impl<'a> Cbor<'a> {
        fn get(&self, name: &Cbor<'_>) -> Option<&Cbor<'a>> {
            let Self::Map(all) = self else { return None };
            all.iter().find(|(n, _)| n == name).map(|(_, value)| value)
        }
        pub(super) fn text(&self, name: &str) -> Option<&Cbor<'a>> {
            self.get(&Cbor::Text(name))
        }
        pub(super) fn at(&self, label: i128) -> Option<&Cbor<'a>> {
            self.get(&Cbor::Number(label))
        }
        pub(super) fn bytes(&self) -> Option<&'a [u8]> {
            match self {
                Self::Bytes(some) => Some(some),
                Self::Number(_) | Self::Text(_) | Self::List(_) | Self::Map(_) | Self::Other => {
                    None
                }
            }
        }
        pub(super) fn number(&self) -> Option<i128> {
            match self {
                Self::Number(n) => Some(*n),
                Self::Bytes(_) | Self::Text(_) | Self::List(_) | Self::Map(_) | Self::Other => None,
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]
mod tests {
    use super::*;

    /// The examples of the standard (§16), each a key that is made and signs once, for `https://example.org`.
    #[derive(Clone, Deserialize)]
    struct Example {
        name: String,
        register: Registered,
        sign: Signs,
    }
    #[derive(Clone, Deserialize)]
    struct Registered {
        challenge: String,
        id: String,
        client: String,
        object: String,
    }
    #[derive(Clone, Deserialize)]
    struct Signs {
        challenge: String,
        client: String,
        data: String,
        signature: String,
    }

    fn examples() -> Vec<Example> {
        serde_json::from_str(include_str!("webauthn/examples.json")).unwrap()
    }
    fn example(number: &str) -> Example {
        let all = examples().into_iter();
        let mut these = all.filter(|e| e.name.starts_with(number));
        these.next().unwrap()
    }
    fn site() -> Site {
        Site::new("https://example.org/", "Example").unwrap()
    }
    fn plain(hexed: &str) -> Vec<u8> {
        hex::decode(hexed).unwrap()
    }
    fn b64(hexed: &str) -> String {
        B64.encode(plain(hexed))
    }

    impl Registered {
        fn answer(&self) -> Value {
            json!({"id": b64(&self.id), "rawId": b64(&self.id), "type": "public-key", "clientExtensionResults": {}, "response": {
                "clientDataJSON": b64(&self.client), "attestationObject": b64(&self.object), "transports": ["usb", "internal", "pigeon"]
            }})
        }
        fn is_made(&self) -> Result<Key, Wrong> {
            site().made(&plain(&self.challenge), self.answer())
        }
    }
    impl Signs {
        fn answer(&self, id: &str) -> Value {
            json!({"id": b64(id), "rawId": b64(id), "type": "public-key", "clientExtensionResults": {}, "response": {
                "clientDataJSON": b64(&self.client), "authenticatorData": b64(&self.data), "signature": b64(&self.signature), "userHandle": null
            }})
        }
        fn is_signed(&self, key: &Key) -> Result<u32, Wrong> {
            let answer = Answer::read(self.answer(&hex::encode(&key.id)))?;
            site().signed(&plain(&self.challenge), key, &answer)
        }
    }

    /// The key as the example has it, whatever else is not as it is wanted here.
    fn key_of(example: &Example) -> Key {
        let object = plain(&example.register.object);
        let object = cbor::read(&object).unwrap();
        let data = object.text("authData").and_then(Cbor::bytes).unwrap();
        let id = plain(&example.register.id);
        let (_, rest) = cbor::one(&data[55 + id.len()..]).unwrap();
        Key {
            public: data[55 + id.len()..data.len() - rest.len()].to_vec(),
            id,
            counter: 0,
            copies: data[32] & 8 != 0,
            reached: Vec::new(),
        }
    }

    /// Every signature of the standard holds that is of a kind asked for here, and none by a changed key, or over changed data.
    #[test]
    fn the_signatures_of_the_standard_hold() {
        let mut held = Vec::new();
        for one in examples() {
            let key = key_of(&one);
            let Some(public) = public_key(&key.public) else {
                continue;
            };
            let mut signed = plain(&one.sign.data);
            signed.extend(digest(&SHA256, &plain(&one.sign.client)).as_ref());
            let signature = plain(&one.sign.signature);
            assert!(
                public.verify_sig(&signed, &signature).is_ok(),
                "{}",
                one.name
            );
            for at in [0, 33, signed.len() - 1] {
                let mut other = signed.clone();
                other[at] ^= 1;
                assert!(public.verify_sig(&other, &signature).is_err());
            }
            held.push(one.name.split(' ').next().unwrap().to_owned());
        }
        // Not those of kinds nobody is asked for: ES384, ES512, Ed25519, Ed448.
        let all = "16.2. 16.3. 16.4. 16.5. 16.6. 16.7. 16.10. 16.13. 16.14. 16.15. 16.16.";
        assert_eq!(held.join(" "), all);
    }

    /// Each example is taken or refused for what it is.
    #[test]
    fn the_examples_of_the_standard_are_judged() {
        for one in examples() {
            let number = one.name.split(' ').next().unwrap();
            let (object, signed) = (plain(&one.register.object), plain(&one.sign.data));
            let object = cbor::read(&object).unwrap();
            let made = object.text("authData").and_then(Cbor::bytes).unwrap();
            let verified = |data: &[u8]| data[32] & 5 == 5;
            let elsewhere = ["16.4.", "16.5."].contains(&number);
            let unknown = ["16.8.", "16.9.", "16.11.", "16.12."].contains(&number);
            let expected = |data: &[u8]| match () {
                () if elsewhere => Some(Wrong::Origin),
                () if !verified(data) => Some(Wrong::Unverified),
                () if unknown => Some(Wrong::Key),
                () => None,
            };
            let key = one.register.is_made();
            assert_eq!(key.as_ref().err(), expected(made).as_ref(), "{number} made");
            let key = key.unwrap_or_else(|_| key_of(&one));
            let done = one.sign.is_signed(&key);
            assert_eq!(done.err(), expected(&signed), "{number} signed");
        }
    }

    /// One that is taken as it is: its key made here, for the flags to be as they are wanted.
    struct Device {
        pair: aws_lc_rs::signature::EcdsaKeyPair,
        id: Vec<u8>,
    }
    const FLAGS: u8 = 0b0000_0101;
    const CHALLENGE: &[u8] = b"thirty two bytes that were asked";

    impl Device {
        fn new() -> Self {
            use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING as KIND, EcdsaKeyPair};
            Self {
                pair: EcdsaKeyPair::generate(&KIND).unwrap(),
                id: b"key".to_vec(),
            }
        }
        fn key(&self) -> Key {
            use aws_lc_rs::signature::KeyPair;
            let point = self.pair.public_key().as_ref();
            let head = plain("a5010203262001215820");
            Key {
                id: self.id.clone(),
                public: [&head, &point[1..33], &plain("225820"), &point[33..]].concat(),
                counter: 7,
                copies: false,
                reached: Vec::new(),
            }
        }
        fn data(host: &str, flags: u8, counter: u32, rest: &[u8]) -> Vec<u8> {
            let host = digest(&SHA256, host.as_bytes());
            [host.as_ref(), &[flags], &counter.to_be_bytes(), rest].concat()
        }
        fn client(what: &str) -> Value {
            json!({"type": what, "challenge": B64.encode(CHALLENGE), "origin": "https://example.org", "crossOrigin": false})
        }
        fn signs(&self, client: &str, data: &[u8]) -> Value {
            let whole = [data, digest(&SHA256, client.as_bytes()).as_ref()].concat();
            let signature = self
                .pair
                .sign(&aws_lc_rs::rand::SystemRandom::new(), &whole)
                .unwrap();
            json!({"id": B64.encode(&self.id), "rawId": B64.encode(&self.id), "type": "public-key", "response": {
                "clientDataJSON": B64.encode(client), "authenticatorData": B64.encode(data), "signature": B64.encode(signature.as_ref())
            }})
        }
        fn makes(&self, flags: u8, rest: &[u8]) -> Value {
            let long = u16::try_from(self.id.len()).unwrap().to_be_bytes();
            let made = [
                &[0; 16],
                long.as_slice(),
                &self.id,
                &self.key().public,
                rest,
            ]
            .concat();
            let data = Self::data("example.org", flags, 0, &made);
            let head = plain("a363666d74646e6f6e656761747453746d74a0686175746844617461");
            let long = u16::try_from(data.len()).unwrap().to_be_bytes();
            let object = [&head, [0x59].as_slice(), &long, &data].concat();
            json!({"id": B64.encode(&self.id), "rawId": B64.encode(&self.id), "type": "public-key", "response": {
                "clientDataJSON": B64.encode(Self::client("webauthn.create").to_string()), "attestationObject": B64.encode(object)
            }})
        }
    }

    fn public_key(cose: &[u8]) -> Option<ParsedPublicKey> {
        Public::read(cose)?.checks()
    }

    fn signed(device: &Device, key: &Key, answer: Value) -> Result<u32, Wrong> {
        let _ = device;
        site().signed(CHALLENGE, key, &Answer::read(answer)?)
    }

    #[test]
    fn what_is_signed_is_what_was_asked_here_and_now() {
        let device = Device::new();
        let key = device.key();
        let client = Device::client("webauthn.get");
        let good = Device::data("example.org", FLAGS, 8, &[]);
        let done = signed(&device, &key, device.signs(&client.to_string(), &good));
        assert_eq!(done, Ok(8));

        let said = |name: &str, value: Value| {
            let mut client = client.clone();
            client[name] = value;
            signed(&device, &key, device.signs(&client.to_string(), &good)).unwrap_err()
        };
        assert_eq!(said("type", json!("webauthn.create")), Wrong::Challenge);
        assert_eq!(
            said("challenge", json!(B64.encode(b"another"))),
            Wrong::Challenge
        );
        for origin in [
            "https://example.org.evil.example",
            "https://www.example.org",
            "https://example.org:444",
            "http://example.org",
            "https://example.org/",
            "HTTPS://example.org",
            "null",
        ] {
            assert_eq!(said("origin", json!(origin)), Wrong::Origin, "{origin}");
        }
        assert_eq!(said("crossOrigin", json!(true)), Wrong::Origin);
        assert_eq!(
            said("topOrigin", json!("https://example.org")),
            Wrong::Origin
        );
        // Said twice: which of the two holds is nobody's to choose.
        let twice = client
            .to_string()
            .replacen('{', r#"{"origin":"https://evil.example","#, 1);
        let done = signed(&device, &key, device.signs(&twice, &good));
        assert_eq!(done, Err(Wrong::Form));

        let shown = |data: Vec<u8>| signed(&device, &key, device.signs(&client.to_string(), &data));
        let data = |flags| Device::data("example.org", flags, 8, &[]);
        assert_eq!(
            shown(Device::data("evil.example", FLAGS, 8, &[])),
            Err(Wrong::Origin)
        );
        assert_eq!(shown(data(0b0000_0001)), Err(Wrong::Unverified));
        assert_eq!(shown(data(0b0000_0100)), Err(Wrong::Unverified));
        // Copied, but not to be copied; and one that may be copied now, and might not before.
        assert_eq!(shown(data(FLAGS | 0b0001_0000)), Err(Wrong::Form));
        assert_eq!(shown(data(FLAGS | 0b0000_1000)), Err(Wrong::Changed));
        // The counter goes up.
        for counter in [0, 6, 7] {
            let data = Device::data("example.org", FLAGS, counter, &[]);
            assert_eq!(shown(data), Err(Wrong::Copied), "{counter}");
        }
        // Not cut short, nor with more than it says there is.
        assert_eq!(shown(good[..36].to_vec()), Err(Wrong::Form));
        assert_eq!(shown([&good[..], &[0]].concat()), Err(Wrong::Form));
        let more = |rest: &[u8]| Device::data("example.org", FLAGS | 0x80, 8, rest);
        assert_eq!(shown(more(&plain("a16b6372656450726f7465637403"))), Ok(8));
        assert_eq!(shown(more(&plain("03"))), Err(Wrong::Form));
        assert_eq!(shown(more(&[])), Err(Wrong::Form));

        // By another key, or by none.
        let other = Device::new().key();
        let answer = device.signs(&client.to_string(), &good);
        assert_eq!(
            signed(&device, &other, answer.clone()),
            Err(Wrong::Signature)
        );
        let named = Key {
            id: b"another".to_vec(),
            ..key.clone()
        };
        assert_eq!(signed(&device, &named, answer.clone()), Err(Wrong::Key));
        for (at, value) in [
            ("signature", ""),
            ("signature", "AAAA"),
            ("authenticatorData", "!"),
        ] {
            let mut broken = answer.clone();
            broken["response"][at] = json!(value);
            assert!(signed(&device, &key, broken).is_err(), "{at} {value}");
        }
        let mut broken = answer;
        broken["rawId"] = json!(B64.encode(b"another"));
        assert_eq!(signed(&device, &key, broken), Err(Wrong::Form));
    }

    #[test]
    fn a_new_key_is_whole_and_of_a_kind_that_was_asked_for() {
        let device = Device::new();
        let made = |answer| site().made(CHALLENGE, answer);
        let key = Key {
            counter: 0,
            ..device.key()
        };
        assert_eq!(made(device.makes(FLAGS | 0x40, &[])), Ok(key.clone()));
        let copies = Key {
            copies: true,
            ..key
        };
        assert_eq!(made(device.makes(FLAGS | 0x58, &[])), Ok(copies));
        assert_eq!(made(device.makes(FLAGS, &[])), Err(Wrong::Form));
        assert_eq!(made(device.makes(0x41, &[])), Err(Wrong::Unverified));
        assert_eq!(made(device.makes(FLAGS | 0x40, &[0])), Err(Wrong::Form));
        // Of another challenge.
        let answer = device.makes(FLAGS | 0x40, &[]);
        assert_eq!(
            site().made(b"another", answer.clone()),
            Err(Wrong::Challenge)
        );
        // Not all of it text, where nobody looks.
        let mut broken = answer.clone();
        let mut client = Device::client("webauthn.create").to_string().into_bytes();
        client.splice(1..1, *b"\"more\":\"\xff\",");
        broken["response"]["clientDataJSON"] = json!(B64.encode(client));
        assert_eq!(made(broken), Err(Wrong::Form));
        // Named otherwise than its authenticator names it.
        let mut other = answer;
        (other["id"], other["rawId"]) = (json!("AAAA"), json!("AAAA"));
        assert_eq!(made(other), Err(Wrong::Form));

        // A point that is on no curve, and too small a modulus.
        let mut off = device.key().public;
        let last = off.len() - 1;
        off[last] ^= 1;
        assert!(public_key(&off).is_none());
        let small = [
            &plain("a401030339010020590080")[..],
            &[0xC1; 128],
            &plain("2143010001"),
        ]
        .concat();
        assert!(cbor::read(&small).is_some());
        assert!(public_key(&small).is_none());
        // Of one kind, said to be of the other.
        let mut other = device.key().public;
        other[2] = 0x03;
        assert!(public_key(&other).is_none());
    }

    /// What else a device writes beside its key may be the private part of it: that is not kept.
    #[test]
    fn nothing_is_kept_of_a_key_but_what_checks() {
        use aws_lc_rs::{rsa, signature::KeyPair};
        let pair = rsa::KeyPair::generate(rsa::KeySize::Rsa2048).unwrap();
        // Two numbers in DER, each behind its length.
        let public = pair.public_key().as_ref();
        let (n, e) = (&public[9..265], &public[267..]);
        let private = [0x77; 64];
        let whole = [
            (1, Cbor::Number(3)),
            (3, Cbor::Number(RS256)),
            (-1, Cbor::Bytes(n)),
            (-2, Cbor::Bytes(e)),
            (-3, Cbor::Bytes(&private)),
        ];
        let kept = Public::read(&cbor::map(&whole)).unwrap().written();
        assert_eq!(kept, cbor::map(&whole[..4]));
        assert!(public_key(&kept).is_some());
        let device = Device::new().key();
        let mut more = device.public.clone();
        more[0] += 1;
        more.extend(plain("234177"));
        assert_eq!(Public::read(&more).unwrap().written(), device.public);
    }

    #[test]
    fn what_vouches_is_not_looked_at_but_is_there() {
        let device = Device::new();
        let object = |fmt: Vec<u8>, statement: Vec<u8>| {
            let mut answer = device.makes(FLAGS | 0x40, &[]);
            let whole = B64.decode(answer["response"]["attestationObject"].as_str().unwrap());
            let whole = hex::encode(whole.unwrap());
            let (fmt, statement) = (hex::encode(fmt), hex::encode(statement));
            let whole = whole.replacen("646e6f6e65", &fmt, 1);
            let whole = whole.replacen("746d74a0", &format!("746d74{statement}"), 1);
            answer["response"]["attestationObject"] = json!(B64.encode(plain(&whole)));
            site().made(CHALLENGE, answer)
        };
        let (none, empty) = (plain("646e6f6e65"), plain("a0"));
        assert!(object(none.clone(), empty.clone()).is_ok());
        assert!(object(plain("667061636b6564"), plain("a1637369674101")).is_ok());
        assert_eq!(object(none, plain("03")), Err(Wrong::Form));
        assert_eq!(object(plain("03"), empty), Err(Wrong::Form));
    }

    #[test]
    fn what_is_no_cbor_of_an_authenticator_is_not_read() {
        let no = |hexed: &str| assert_eq!(cbor::read(&plain(hexed)), None, "{hexed}");
        no("");
        no("18"); // cut short
        no("4201");
        no("5bffffffffffffffff00"); // longer than all there is
        no("9bffffffffffffffff");
        no("bf6161ff"); // of no length said beforehand
        no("a2010101 02".replace(' ', "").as_str()); // the same name twice
        no("a1a000"); // called by a map
        no("c000"); // a tag
        no(&"81".repeat(100)); // deep
        no("61ff"); // no text
        no("0000"); // two
        assert_eq!(cbor::read(&plain("3903e7")), Some(Cbor::Number(-1000)));
    }

    /// Whatever is changed in a good answer, nothing panics and nothing else is taken for it.
    #[test]
    fn no_byte_can_be_another() {
        let one = example("16.7.");
        let key = one.register.is_made();
        let key = key.unwrap_or_else(|_| key_of(&one));
        assert!(one.sign.is_signed(&key).is_ok());
        for (which, whole) in [&one.sign.client, &one.sign.data, &one.sign.signature]
            .into_iter()
            .enumerate()
        {
            for at in 0..whole.len() / 2 {
                for bit in 0..8 {
                    let mut other = plain(whole);
                    other[at] ^= 1 << bit;
                    let other = hex::encode(other);
                    let mut sign = one.sign.clone();
                    match which {
                        0 => sign.client = other,
                        1 => sign.data = other,
                        _ => sign.signature = other,
                    }
                    assert!(sign.is_signed(&key).is_err(), "{which} {at} {bit}");
                }
            }
        }
        for at in 0..one.register.object.len() / 2 {
            let mut other = one.register.clone();
            let mut object = plain(&other.object);
            object[at] ^= 0xFF;
            other.object = hex::encode(object);
            let _ = other.is_made();
        }
    }
}
