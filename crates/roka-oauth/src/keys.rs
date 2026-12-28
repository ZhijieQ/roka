//! What the tokens are signed by that say who somebody is: RS256, for that is what every library knows. Each key signs for a time and
//! then there is another; it is shown before it signs and after, as long as others may go by a list they fetched before.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

use anyhow::anyhow;
use aws_lc_rs::{
    encoding::AsDer as _,
    rand::SystemRandom,
    rsa::{KeyPair, KeySize, PublicKeyComponents},
    signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256},
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use jiff::{SignedDuration, Timestamp};
use roka_core::{Due, Reader, Record, Result, Tx};
use roka_guard::{Place, Purpose};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use crate::clients::any_system;

/// So long one signs.
const SIGNS: SignedDuration = SignedDuration::from_hours(90 * 24);
/// So long it is shown before it signs, and after.
const SHOWN: SignedDuration = SignedDuration::from_hours(24);
/// So long what it signed is known again, once it is shown no more: one signs out with what he was given long before.
const KNOWN: SignedDuration = SignedDuration::from_hours(90 * 24);
/// So long whoever fetched the list may go by it, in seconds: less than [`SHOWN`].
pub(crate) const FRESH: u32 = 3600;

/// For when the keys of the deployment are changed.
pub const SEALED: [Place; 1] = [SECRET];
const SECRET: Place = Place {
    purpose: Purpose::Field,
    table: "roka_oauth.key",
    id: "id",
    column: "secret",
    marked: false,
};

type Opened = Mutex<HashMap<Uuid, Arc<KeyPair>>>;
/// To read one takes longer than to sign with it.
static OPENED: LazyLock<Opened> = LazyLock::new(Opened::default);

#[derive(Record)]
struct Signs {
    id: Uuid,
    name: String,
    secret: Vec<u8>,
}

#[derive(Record)]
struct Seen {
    name: String,
    modulus: Vec<u8>,
    exponent: Vec<u8>,
}

fn opened(tx: &Reader, one: &Signs) -> Result<Arc<KeyPair>> {
    let all = || OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pair) = all().get(&one.id) {
        return Ok(pair.clone());
    }
    let plain = tx.context().keys.open(&SECRET, one.id, &one.secret)?;
    let pair = KeyPair::from_pkcs8(&plain).map_err(|no| anyhow!("the key {}: {no}", one.name))?;
    let pair = Arc::new(pair);
    all().insert(one.id, pair.clone());
    Ok(pair)
}

async fn make(tx: &Tx, from: Timestamp) -> Result<()> {
    let pair = tokio::task::spawn_blocking(|| KeyPair::generate(KeySize::Rsa2048))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|_| anyhow!("no key was made"))?;
    let plain = pair.as_der().map_err(|_| anyhow!("a key without a form"))?;
    let id = tx.new_id::<Uuid>().uuid();
    let public = pair.public_key();
    let modulus = public.modulus().big_endian_without_leading_zero().to_vec();
    let exponent = public.exponent().big_endian_without_leading_zero().to_vec();
    let name = hex::encode(&Sha256::digest(&modulus)[..8]);
    let secret = tx.context().keys.seal(&SECRET, id, plain.as_ref())?;
    tx.execute(
        "INSERT INTO roka_oauth.key (id, name, modulus, exponent, secret, signs_from) VALUES ($1, $2, $3, $4, $5, $6)",
        &[&id, &name, &modulus, &exponent, &secret, &from],
    )
    .await?;
    tx.note("key", name);
    Ok(())
}

async fn current(tx: &Tx) -> Result<Signs> {
    let sql = "SELECT id, name, secret FROM roka_oauth.key WHERE secret IS NOT NULL AND signs_from <= $1 AND (signs_until IS NULL OR signs_until > $1) ORDER BY signs_from DESC LIMIT 1";
    if let Some(one) = tx.maybe(sql, &[&tx.now()]).await? {
        return Ok(one);
    }
    tx.one_at_a_time("roka_oauth.key").await?;
    if let Some(one) = tx.maybe(sql, &[&tx.now()]).await? {
        return Ok(one);
    }
    make(tx, tx.now()).await?;
    tx.one(sql, &[&tx.now()]).await
}

/// There is one to sign by.
pub(crate) async fn there_is_one(tx: &Tx) -> Result<()> {
    current(tx).await.map(|_| ())
}

fn part(value: &Value) -> Result<String> {
    Ok(BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(value)?))
}

/// These, signed: a JWT of this type.
pub(crate) async fn signed(tx: &Tx, kind: &str, said: Map<String, Value>) -> Result<String> {
    let key = current(tx).await?;
    let pair = opened(tx, &key)?;
    let head = part(&json!({"alg": "RS256", "kid": key.name, "typ": kind}))?;
    let said = format!("{head}.{}", part(&Value::Object(said))?);
    let mut signature = vec![0; pair.public_modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        said.as_bytes(),
        &mut signature,
    )
    .map_err(|_| anyhow!("nothing was signed"))?;
    Ok(format!(
        "{said}.{}",
        BASE64_URL_SAFE_NO_PAD.encode(signature)
    ))
}

/// What an id token of ours says, however old: none where it is not ours.
pub(crate) async fn ours(db: &Reader, token: &str) -> Result<Option<Map<String, Value>>> {
    let read = |part: &str| {
        let plain = BASE64_URL_SAFE_NO_PAD.decode(part).ok()?;
        serde_json::from_slice::<Map<String, Value>>(&plain).ok()
    };
    let parts: Vec<_> = token.split('.').collect();
    let [head, said, signature] = parts[..] else {
        return Ok(None);
    };
    let (Some(first), Ok(signature)) = (read(head), BASE64_URL_SAFE_NO_PAD.decode(signature))
    else {
        return Ok(None);
    };
    let is = |name: &str, what: &str| first.get(name).and_then(Value::as_str) == Some(what);
    let Some(name) = first.get("kid").and_then(Value::as_str) else {
        return Ok(None);
    };
    if !is("alg", "RS256") || !is("typ", "JWT") {
        return Ok(None);
    }
    let sql = "SELECT name, modulus, exponent FROM roka_oauth.key WHERE name = $1";
    let Some(key) = db.maybe::<Seen>(sql, &[&name]).await? else {
        return Ok(None);
    };
    let public = PublicKeyComponents {
        n: &key.modulus,
        e: &key.exponent,
    };
    let whole = format!("{head}.{said}");
    let fits = public.verify(&RSA_PKCS1_2048_8192_SHA256, whole.as_bytes(), &signature);
    Ok(fits.ok().and_then(|()| read(said)))
}

/// Those to know a signature by: the one that signs, the next, and the last as long as somebody may go by an older list.
pub(crate) async fn shown(db: &Reader) -> Result<Value> {
    let sql = "SELECT name, modulus, exponent FROM roka_oauth.key WHERE signs_until IS NULL OR signs_until > $1 ORDER BY signs_from DESC";
    let all: Vec<Seen> = db.all(sql, &[&(db.now() - SHOWN)]).await?;
    let all = all.iter().map(|key| {
        json!({
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": key.name,
            "n": BASE64_URL_SAFE_NO_PAD.encode(&key.modulus),
            "e": BASE64_URL_SAFE_NO_PAD.encode(&key.exponent),
        })
    });
    Ok(json!({"keys": all.collect::<Vec<_>>()}))
}

/// Makes the next where the one that signs comes to its end, and lets go of what is over.
pub(crate) async fn change(due: Due) -> Result<()> {
    let wanted = {
        let db = due.read().await?;
        any_system(&db).await?
    };
    due.transaction(|tx| async move {
        tx.one_at_a_time("roka_oauth.key").await?;
        let now = tx.now();
        if wanted {
            current(&tx).await?;
            let sql = "SELECT max(signs_from) FROM roka_oauth.key";
            let last: Option<Timestamp> = tx.scalar(sql, &[]).await?;
            if last.is_some_and(|last| last + SIGNS - SHOWN <= now) {
                let from = now + SHOWN;
                let sql = "UPDATE roka_oauth.key SET signs_until = $1 WHERE signs_until IS NULL";
                tx.execute(sql, &[&from]).await?;
                make(&tx, from).await?;
            }
        }
        let sql = "UPDATE roka_oauth.key SET secret = NULL WHERE signs_until <= $1 AND secret IS NOT NULL";
        tx.execute(sql, &[&now]).await?;
        let sql = "DELETE FROM roka_oauth.key WHERE signs_until < $1";
        tx.execute(sql, &[&(now - KNOWN)]).await?;
        Ok(())
    })
    .await
}

/// A new one signs from now on, and nothing signed by those before is known any more: a secret got out.
pub async fn renew_signing(tx: &Tx) -> Result<()> {
    tx.one_at_a_time("roka_oauth.key").await?;
    tx.execute("DELETE FROM roka_oauth.key", &[]).await?;
    make(tx, tx.now()).await
}
