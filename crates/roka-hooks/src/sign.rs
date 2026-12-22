//! Signatures as Standard Webhooks has them (https://www.standardwebhooks.com): an HMAC-SHA256 of the id, the moment and the
//! body, under a secret written `whsec_` and its bytes in base64.

use aws_lc_rs::{constant_time, hmac};
use base64::{Engine, prelude::BASE64_STANDARD};

/// How far the moment of a message may be from ours.
pub(crate) const LEEWAY: i64 = 5 * 60;

/// A new secret: 24 random bytes.
pub(crate) fn new_secret() -> String {
    format!(
        "whsec_{}",
        BASE64_STANDARD.encode(rand::random::<[u8; 24]>())
    )
}

/// Whether a secret is one Standard Webhooks can sign with: `whsec_` and 24 to 64 bytes in base64.
pub(crate) fn fits(secret: &str) -> bool {
    BASE64_STANDARD
        .decode(secret.strip_prefix("whsec_").unwrap_or(secret))
        .is_ok_and(|bytes| (24..=64).contains(&bytes.len()))
}

fn key(secret: &str) -> Option<hmac::Key> {
    let bytes = BASE64_STANDARD
        .decode(secret.strip_prefix("whsec_").unwrap_or(secret))
        .ok()?;
    Some(hmac::Key::new(hmac::HMAC_SHA256, &bytes))
}

/// `v1,…` of one secret.
fn one(secret: &str, id: &str, at: i64, body: &[u8]) -> Option<String> {
    let mut context = hmac::Context::with_key(&key(secret)?);
    context.update(format!("{id}.{at}.").as_bytes());
    context.update(body);
    Some(format!("v1,{}", BASE64_STANDARD.encode(context.sign())))
}

/// The header `webhook-signature`: one signature for each secret, apart by blanks.
pub(crate) fn signature(secrets: &[&str], id: &str, at: i64, body: &[u8]) -> String {
    let all: Vec<String> = secrets
        .iter()
        .filter_map(|s| one(s, id, at, body))
        .collect();
    all.join(" ")
}

/// Whether one of the signatures is of this secret, and the moment is near enough to ours.
pub(crate) fn verify(secret: &str, id: &str, at: &str, said: &str, body: &[u8], now: i64) -> bool {
    let Ok(at) = at.trim().parse::<i64>() else {
        return false;
    };
    if (now - at).abs() > LEEWAY {
        return false;
    }
    let Some(key) = key(secret) else {
        return false;
    };
    let mut signed = format!("{id}.{at}.").into_bytes();
    signed.extend_from_slice(body);
    said.split_whitespace().any(|one| {
        let Some(tag) = one
            .strip_prefix("v1,")
            .and_then(|b| BASE64_STANDARD.decode(b).ok())
        else {
            return false;
        };
        hmac::verify(&key, &signed, &tag).is_ok()
    })
}

/// Whether `said` is the HMAC-SHA256 of the body, in hexadecimal, behind `prefix` (`sha256=`).
pub(crate) fn body_hmac(secret: &str, prefix: &str, said: &str, body: &[u8]) -> bool {
    let Some(tag) = said
        .trim()
        .strip_prefix(prefix)
        .and_then(|h| hex::decode(h).ok())
    else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, body, &tag).is_ok()
}

/// Whether two tokens are the same, in a time that does not tell how much of them is.
pub(crate) fn same(a: &str, b: &str) -> bool {
    constant_time::verify_slices_are_equal(a.as_bytes(), b.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example of the standard's own libraries.
    const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    const ID: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
    const AT: i64 = 1_614_265_330;
    const BODY: &[u8] = br#"{"test": 2432232314}"#;
    const SIGNED: &str = "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";

    #[test]
    fn it_signs_as_the_standard_does() {
        assert_eq!(signature(&[SECRET], ID, AT, BODY), SIGNED);
        let two = signature(&[SECRET, &new_secret()], ID, AT, BODY);
        assert!(two.starts_with(SIGNED) && two.split(' ').count() == 2);
    }

    #[test]
    fn it_takes_what_is_signed_and_near_and_nothing_else() {
        let at = AT.to_string();
        assert!(verify(SECRET, ID, &at, SIGNED, BODY, AT + 10));
        assert!(verify(
            SECRET,
            ID,
            &at,
            &format!("v1,bm9wZQ== {SIGNED}"),
            BODY,
            AT
        ));
        // A byte more, another id, an old message, another secret.
        assert!(!verify(
            SECRET,
            ID,
            &at,
            SIGNED,
            br#"{"test": 2432232315}"#,
            AT
        ));
        assert!(!verify(SECRET, "msg_other", &at, SIGNED, BODY, AT));
        assert!(!verify(SECRET, ID, &at, SIGNED, BODY, AT + LEEWAY + 1));
        assert!(!verify(&new_secret(), ID, &at, SIGNED, BODY, AT));
        assert!(!verify(SECRET, ID, "soon", SIGNED, BODY, AT));
    }

    #[test]
    fn a_body_signed_in_hex_and_a_token() {
        // GitHub's example: the secret "It's a Secret to Everybody", the body "Hello, World!".
        let said = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(body_hmac(
            "It's a Secret to Everybody",
            "sha256=",
            said,
            b"Hello, World!"
        ));
        assert!(!body_hmac(
            "It's a Secret to Everybody",
            "sha256=",
            said,
            b"Hello, World?"
        ));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
