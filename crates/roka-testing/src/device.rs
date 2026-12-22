//! A device that holds passkeys, as far as a test needs one: it makes them and signs with them as a browser's would, for the site
//! it is on.

use std::sync::{Arc, Mutex, PoisonError};

use aws_lc_rs::{
    digest::{SHA256, digest},
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};

/// One passkey: its id, its key, whose it is.
struct Key {
    id: Vec<u8>,
    pair: EcdsaKeyPair,
    user: Vec<u8>,
    counter: u32,
}

/// Passkeys on one device, used from one site (its origin, `https://example.test`).
#[derive(Clone)]
pub struct Device {
    origin: String,
    keys: Arc<Mutex<Vec<Key>>>,
}

impl Device {
    pub fn new(origin: &str) -> Self {
        Self {
            origin: origin.to_owned(),
            keys: Arc::default(),
        }
    }

    /// The same keys, used from another site.
    pub fn at(&self, origin: &str) -> Self {
        Self {
            origin: origin.to_owned(),
            keys: self.keys.clone(),
        }
    }

    fn rp_id(&self) -> String {
        self.origin
            .split("://")
            .nth(1)
            .unwrap_or_default()
            .split(['/', ':'])
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    fn client_data(&self, kind: &str, challenge: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({"type": kind, "challenge": challenge, "origin": self.origin, "crossOrigin": false})).unwrap()
    }

    /// Makes a passkey as asked (`options` as the site gives them), and gives what the browser sends back.
    pub fn create(&self, options: &Value) -> Value {
        let asked = &options["publicKey"];
        let challenge = asked["challenge"].as_str().unwrap();
        let user = B64.decode(asked["user"]["id"].as_str().unwrap()).unwrap();
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
                .unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        let public = pair.public_key().as_ref().to_vec();
        let id: Vec<u8> = uuid::Uuid::new_v4().as_bytes().to_vec();
        let mut cose = Vec::new();
        map(&mut cose, 5);
        int(&mut cose, 1);
        int(&mut cose, 2);
        int(&mut cose, 3);
        int(&mut cose, -7);
        int(&mut cose, -1);
        int(&mut cose, 1);
        int(&mut cose, -2);
        bytes(&mut cose, &public[1..33]);
        int(&mut cose, -3);
        bytes(&mut cose, &public[33..65]);
        let mut auth = self.head(0x45, 0);
        auth.extend([0; 16]); // no make of authenticator said
        auth.extend(u16::try_from(id.len()).unwrap().to_be_bytes());
        auth.extend(&id);
        auth.extend(cose);
        let mut attestation = Vec::new();
        map(&mut attestation, 3);
        text(&mut attestation, "fmt");
        text(&mut attestation, "none");
        text(&mut attestation, "attStmt");
        map(&mut attestation, 0);
        text(&mut attestation, "authData");
        bytes(&mut attestation, &auth);
        let client = self.client_data("webauthn.create", challenge);
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Key {
                id: id.clone(),
                pair,
                user,
                counter: 0,
            });
        json!({
            "id": B64.encode(&id), "rawId": B64.encode(&id), "type": "public-key", "extensions": {},
            "response": {"attestationObject": B64.encode(attestation), "clientDataJSON": B64.encode(client)}
        })
    }

    /// Signs what is asked with the first of its passkeys; `as_user`: saying it is of another account than it is.
    pub fn get(&self, options: &Value, as_user: Option<&[u8]>) -> Value {
        let challenge = options["publicKey"]["challenge"].as_str().unwrap();
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        let key = keys.first_mut().expect("the device has no passkey");
        key.counter += 1;
        let auth = self.head(0x05, key.counter);
        let client = self.client_data("webauthn.get", challenge);
        let mut signed = auth.clone();
        signed.extend(digest(&SHA256, &client).as_ref());
        let signature = key.pair.sign(&SystemRandom::new(), &signed).unwrap();
        let user = as_user.map_or_else(|| key.user.clone(), <[u8]>::to_vec);
        json!({
            "id": B64.encode(&key.id), "rawId": B64.encode(&key.id), "type": "public-key", "extensions": {},
            "response": {
                "authenticatorData": B64.encode(&auth), "clientDataJSON": B64.encode(client),
                "signature": B64.encode(signature.as_ref()), "userHandle": B64.encode(user)
            }
        })
    }

    /// Whose the first passkey is, as the device has it.
    pub fn user(&self) -> Vec<u8> {
        let keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        keys.first().map(|k| k.user.clone()).unwrap_or_default()
    }

    /// What every answer begins with: for which site, what was shown (present, verified), and the counter.
    fn head(&self, flags: u8, counter: u32) -> Vec<u8> {
        let mut all = digest(&SHA256, self.rp_id().as_bytes()).as_ref().to_vec();
        all.push(flags);
        all.extend(counter.to_be_bytes());
        all
    }
}

/// CBOR, as much as an answer needs.
fn head(out: &mut Vec<u8>, major: u8, n: u64) {
    let major = major << 5;
    match n {
        0..=23 => out.push(major | u8::try_from(n).unwrap()),
        24..=255 => out.extend([major | 24, u8::try_from(n).unwrap()]),
        _ => {
            out.push(major | 25);
            out.extend(u16::try_from(n).unwrap().to_be_bytes());
        }
    }
}
fn map(out: &mut Vec<u8>, n: u64) {
    head(out, 5, n);
}
fn int(out: &mut Vec<u8>, n: i64) {
    if n >= 0 {
        head(out, 0, n.unsigned_abs());
    } else {
        head(out, 1, (-1 - n).unsigned_abs());
    }
}
fn bytes(out: &mut Vec<u8>, b: &[u8]) {
    head(out, 2, b.len() as u64);
    out.extend(b);
}
fn text(out: &mut Vec<u8>, t: &str) {
    head(out, 3, t.len() as u64);
    out.extend(t.as_bytes());
}
