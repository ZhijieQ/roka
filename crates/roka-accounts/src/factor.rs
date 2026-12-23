//! What somebody has besides what he knows: the codes his telephone works out (TOTP, RFC 6238), and a few to write down, each good
//! once, for the day it is lost.

use anyhow::anyhow;
use jiff::Timestamp;
use roka_core::Result;
use roka_guard::{Place, Purpose};
use totp_rs::{Builder, Totp};

pub(crate) const SECRET: Place = Place {
    purpose: Purpose::SecondFactor,
    table: "roka_accounts.factor",
    id: "account_id",
    column: "secret",
    marked: false,
};
/// One he has not shown yet that he has.
pub(crate) const PENDING: Place = Place {
    column: "pending",
    ..SECRET
};
pub(crate) const RECOVERY: Place = Place {
    table: "roka_accounts.recovery_code",
    id: "id",
    column: "code",
    ..SECRET
};
/// How many of those there are.
pub(crate) const RECOVERY_CODES: usize = 10;
/// No I, L, O, U, 0 or 1: nobody reads one for another.
const LETTERS: &[u8; 30] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";

pub(crate) fn random_secret() -> [u8; 20] {
    rand::random()
}

/// The codes of a secret, as the telephone has them under the name of the system and his login.
pub(crate) fn codes(secret: &[u8], system: &str, login: &str) -> Result<Totp> {
    // A colon would part the two names in the wrong place.
    let plain = |s: &str| s.replace(':', " ");
    let codes = Builder::new()
        .with_secret(secret.to_vec())
        .with_account_name(plain(login))
        .with_issuer(Some(plain(system)))
        .build();
    codes.map_err(|e| anyhow!("codes: {e:?}").into())
}

/// Which of its steps a code of the telephone is of, if it is one of just now.
pub(crate) fn step_of(secret: &[u8], code: &str, now: Timestamp) -> Result<Option<i64>> {
    let seconds = u64::try_from(now.as_second()).unwrap_or(0);
    let step = codes(secret, "", "account")?.check(code, seconds);
    Ok(step.and_then(|step| i64::try_from(step).ok()))
}

/// One to write down, such as `K7QMX-3RTVA`: forty-nine bits, tried a few times in a quarter of an hour.
pub(crate) fn recovery_code() -> String {
    let mut out = String::with_capacity(11);
    for nth in 0..10 {
        if nth == 5 {
            out.push('-');
        }
        let letter = LETTERS.get(rand::random_range(0..LETTERS.len()));
        out.push(char::from(letter.copied().unwrap_or(b'A')));
    }
    out
}

/// As it is kept and compared, however he types it.
pub(crate) fn plain(code: &str) -> String {
    let code = code.chars().filter(char::is_ascii_alphanumeric);
    code.collect::<String>().to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_those_of_the_standard() {
        // RFC 6238, appendix B, the last six of its eight digits.
        let codes = codes(b"12345678901234567890", "The: firm", "ann").unwrap();
        for (at, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (2_000_000_000, "279037"),
        ] {
            assert!(codes.check(code, at).is_some(), "{code}");
            assert!(codes.check(code, at + 120).is_none(), "{code} is over");
        }
        let one = recovery_code();
        assert_eq!((one.len(), plain(&one.to_lowercase()).len()), (11, 10));
    }
}
