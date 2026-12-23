use std::sync::OnceLock;

use anyhow::anyhow;
use argon2::{
    Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version,
    password_hash::phc::PasswordHash,
};
use roka_core::{Result, check};
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;

/// How many passwords are worked out at once: each takes 19 MiB and tens of milliseconds.
static WORKING: Semaphore = Semaphore::const_new(4);

/// How hard a password is to work out: the memory in KiB and the passes over it. A login has to take some tens of
/// milliseconds on the machine it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    pub memory: u32,
    pub passes: u32,
}

impl Default for Cost {
    /// What OWASP gives as the least.
    fn default() -> Self {
        Self {
            memory: 19 * 1024,
            passes: 2,
        }
    }
}

impl Cost {
    /// The string kept for a password, its cost with it.
    pub async fn hash(self, password: String) -> Result<String> {
        apart(move || {
            let params = Params::new(self.memory, self.passes, 1, Some(32))
                .map_err(|e| anyhow!("the cost of a password: {e}"))?;
            let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            argon
                .hash_password(password.as_bytes())
                .map(|h| h.to_string())
                .map_err(|e| anyhow!("a password: {e}"))
        })
        .await
    }
}

static COST: OnceLock<Cost> = OnceLock::new();

/// What new passwords of this program cost; said once, before the first. Tests make them cheap.
pub fn cost(new: Option<Cost>) -> Cost {
    *COST.get_or_init(|| new.unwrap_or_default())
}

/// Whether a password was kept by another cost than new ones have.
pub(crate) fn of_another_cost(hash: &str) -> bool {
    let kept = PasswordHash::new(hash).ok();
    let params = kept.and_then(|kept| Params::try_from(&kept).ok());
    let new = cost(None);
    params.is_some_and(|p| (p.m_cost(), p.t_cost(), p.p_cost()) != (new.memory, new.passes, 1))
}

/// What a new password has to be: long enough, and nothing somebody guesses who knows the login. No kinds of letters are asked for,
/// which makes passwords no better.
pub(crate) fn fit(password: &str, logins: &[String]) -> Result<()> {
    let length = password.chars().count();
    check(length >= 8, "password_too_short")?;
    check(length <= 200, "password_too_long")?;
    let small = password.to_lowercase();
    let names = logins
        .iter()
        .map(|login| login.split('@').next().unwrap_or(login));
    let tells = names
        .filter(|name| name.len() >= 4)
        .any(|name| small.contains(name));
    let first = small.chars().next();
    let same = small.chars().all(|c| Some(c) == first);
    let row = "12345678901234567890 abcdefghijklmnopqrstuvwxyz qwertyuiopasdfghjklzxcvbnm password";
    check(
        !tells && !same && !row.contains(&small),
        "password_too_easy",
    )?;
    check(!is_known(&small), "password_known")
}

/// The hundred thousand most used passwords, of which every list of a system that was broken into is full: whoever tries passwords
/// begins with them. The first four bytes of the SHA-256 of each, in order (known/make.py).
static KNOWN: &[u8] = include_bytes!("../known/known.bin");

/// One in forty thousand others is taken for one of them.
fn is_known(small: &str) -> bool {
    let print = Sha256::digest(small.as_bytes());
    let (all, _) = KNOWN.as_chunks::<4>();
    all.binary_search_by(|one| one[..].cmp(&print[..4])).is_ok()
}

/// Whether a password is the one a hash was made of.
pub(crate) async fn matches(password: String, hash: String) -> Result<bool> {
    apart(move || {
        let kept =
            PasswordHash::new(&hash).map_err(|e| anyhow!("a kept hash of another form: {e}"))?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &kept)
            .is_ok())
    })
    .await
}

/// Works it out on a thread of its own: it would hold up everything else that is waited for. Who has gone away does not wait
/// for his turn.
async fn apart<O: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<O> + Send + 'static,
) -> Result<O> {
    let turn = WORKING.acquire().await.map_err(|e| anyhow!(e))?;
    let done = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    });
    Ok(done.await.map_err(|e| anyhow!("a password: {e}"))??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_others_are_known_to_use_is_not_taken() {
        let of = |password: &str| {
            let no = fit(password, &["ann".to_owned()]).err()?;
            no.refusal().map(|no| no.code.clone())
        };
        for known in ["iloveyou", "Football1", "trustno1", "sunshine"] {
            assert_eq!(of(known).as_deref(), Some("password_known"), "{known}");
        }
        for fine in ["correct horse battery", "tuesday-lamp-river"] {
            assert_eq!(of(fine), None, "{fine}");
        }
        let (all, rest) = KNOWN.as_chunks::<4>();
        assert!(rest.is_empty() && all.is_sorted());
    }

    #[tokio::test]
    async fn a_password_matches_its_own_hash_alone_whatever_the_cost() {
        let hash = Cost {
            memory: 64,
            passes: 1,
        }
        .hash("correct horse".to_owned())
        .await
        .unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=64,t=1,p=1$"), "{hash}");
        assert!(
            matches("correct horse".to_owned(), hash.clone())
                .await
                .unwrap()
        );
        assert!(!matches("correct horse ".to_owned(), hash).await.unwrap());
    }
}
