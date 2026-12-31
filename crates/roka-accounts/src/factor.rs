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
pub(crate) const RECOVERY_CODES: usize = 10;
const LETTERS: &[u8; 30] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";

pub(crate) fn random_secret() -> [u8; 20] {
    rand::random()
}

pub(crate) fn codes(secret: &[u8], system: &str, login: &str) -> Result<Totp> {
    let plain = |s: &str| s.replace(':', " ");
    let codes = Builder::new()
        .with_secret(secret.to_vec())
        .with_account_name(plain(login))
        .with_issuer(Some(plain(system)))
        .build();
    codes.map_err(|e| anyhow!("codes: {e:?}").into())
}

pub(crate) fn step_of(secret: &[u8], code: &str, now: Timestamp) -> Result<Option<i64>> {
    let seconds = u64::try_from(now.as_second()).unwrap_or(0);
    let step = codes(secret, "", "account")?.check(code, seconds);
    Ok(step.and_then(|step| i64::try_from(step).ok()))
}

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

pub(crate) fn plain(code: &str) -> String {
    let code = code.chars().filter(char::is_ascii_alphanumeric);
    code.collect::<String>().to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_those_of_the_standard() {
        // RFC 6238, appendix B: the last six of its eight digits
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
