//! Passkeys (WebAuthn): a key his device or his password manager holds, unlocked by his finger, face or PIN. It counts as a second
//! factor, shows anew that it is he, and signs him in without a password.

use std::sync::Arc;

use jiff::SignedDuration;
use roka_core::{Account, Id, Reader, Record, Refusal, Result, Schema, Tx, check, refuse};
use roka_web::{Created, Json, Path, Reply, Visit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Webauthn, WebauthnBuilder,
};

use crate::{
    Accounts,
    factors::{may_add, only_this_session},
    message::{What, told},
    sessions,
};

/// A passkey answers within so long.
const ANSWERS_WITHIN: SignedDuration = SignedDuration::from_mins(5);

/// The party passkeys are made for: the host of the address people open, which is never to change, and the address itself.
pub(crate) fn party(public_url: &str, name: &str) -> anyhow::Result<Webauthn> {
    let origin = Url::parse(public_url)?;
    let host = origin
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("APP_PUBLIC_URL has no host"))?
        .to_owned();
    Ok(WebauthnBuilder::new(&host, &origin)?
        .rp_name(name)
        .build()?)
}

fn webauthn(accounts: &Accounts) -> Result<&Webauthn> {
    accounts
        .passkeys
        .as_ref()
        .ok_or_else(|| Refusal::new(503, "passkeys_unavailable").into())
}

/// Something a passkey was asked, kept until it answers.
async fn asked(
    tx: &Tx,
    purpose: &str,
    account: Option<Id<Account>>,
    state: &impl Serialize,
) -> Result<Uuid> {
    let id = tx.new_id::<Ceremony>().uuid();
    tx.execute(
        "INSERT INTO roka_accounts.ceremony (id, purpose, account_id, state, until) VALUES ($1, $2, $3, $4, $5)",
        &[&id, &purpose, &account, &serde_json::to_value(state)?, &(tx.now() + ANSWERS_WITHIN)],
    )
    .await?;
    Ok(id)
}

#[derive(Record)]
struct Ceremony {
    account_id: Option<Id<Account>>,
    state: Value,
}

/// What was asked, used up: an answer comes once.
async fn answered<S: serde::de::DeserializeOwned>(
    tx: &Tx,
    id: Uuid,
    purpose: &str,
) -> Result<(Option<Id<Account>>, S)> {
    let found: Option<Ceremony> = tx
        .maybe(
            "DELETE FROM roka_accounts.ceremony WHERE id = $1 AND purpose = $2 AND until > $3 RETURNING account_id, state",
            &[&id, &purpose, &tx.now()],
        )
        .await?;
    let found = found.ok_or_else(|| refuse("passkey_not_asked"))?;
    Ok((found.account_id, serde_json::from_value(found.state)?))
}

#[derive(Record)]
struct Kept {
    id: Uuid,
    key: Value,
}

async fn keys_of(tx: &Reader, account: Id<Account>) -> Result<Vec<(Uuid, Passkey)>> {
    let all: Vec<Kept> = tx
        .all(
            "SELECT id, key FROM roka_accounts.passkey WHERE account_id = $1",
            &[&account],
        )
        .await?;
    all.into_iter()
        .map(|k| Ok((k.id, serde_json::from_value(k.key)?)))
        .collect()
}

#[derive(Serialize, Schema)]
pub(crate) struct Asked {
    /// To give back with the answer.
    ceremony: Uuid,
    /// For `navigator.credentials` in the page, as WebAuthn has it.
    options: Value,
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewPasskey {
    /// What he calls it: `laptop`.
    #[check(length = 1..=60)]
    name: String,
}

/// Asks his device to make a passkey; one he has already is not made twice.
pub(crate) async fn begin(tx: Tx, Json(input): Json<NewPasskey>) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = tx.account()?;
    may_add(&tx, me).await?;
    let have: Vec<_> = keys_of(&tx, me)
        .await?
        .into_iter()
        .map(|(_, k)| k.cred_id().clone())
        .collect();
    let login: String = tx
        .scalar("SELECT coalesce((SELECT value FROM roka_accounts.login WHERE account_id = $1 ORDER BY kind LIMIT 1), '')", &[&me])
        .await?;
    let (options, state) = webauthn(&accounts)?
        .start_passkey_registration(me.uuid(), &login, &input.name, Some(have))
        .map_err(|e| anyhow::anyhow!("passkey: {e}"))?;
    let ceremony = asked(&tx, "register", Some(me), &(input.name, state)).await?;
    Ok(Json(Asked {
        ceremony,
        options: serde_json::to_value(options)?,
    }))
}

#[derive(Deserialize, Schema)]
pub(crate) struct Answer {
    ceremony: Uuid,
    /// What `navigator.credentials` gave, as JSON.
    credential: Value,
    /// Signing in on a device, as he calls it: the answer has a token, and no cookie is set.
    #[check(length = 1..=100)]
    device: Option<String>,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct PasskeySeen {
    id: Id<PasskeySeen>,
    name: String,
    created_at: jiff::Timestamp,
    used_at: Option<jiff::Timestamp>,
}

/// Keeps the passkey his device made. His other sessions are over, and he is told by mail.
pub(crate) async fn finish(tx: Tx, Json(input): Json<Answer>) -> Result<Created<PasskeySeen>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = tx.account()?;
    may_add(&tx, me).await?;
    let (whose, (name, state)): (_, (String, PasskeyRegistration)) =
        answered(&tx, input.ceremony, "register").await?;
    check(whose == Some(me), "passkey_not_asked")?;
    let credential: RegisterPublicKeyCredential =
        serde_json::from_value(input.credential).map_err(|_| refuse("passkey_invalid"))?;
    let key = webauthn(&accounts)?
        .finish_passkey_registration(&credential, &state)
        .map_err(|error| {
            tracing::info!(%error, "a passkey not taken");
            refuse("passkey_invalid")
        })?;
    let key_id: Vec<u8> = key.cred_id().clone();
    let seen: PasskeySeen = tx
        .one(
            "INSERT INTO roka_accounts.passkey (id, account_id, name, key_id, key, created_at) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id, name, created_at, used_at",
            &[&tx.new_id::<PasskeySeen>(), &me, &name, &key_id, &serde_json::to_value(&key)?, &tx.now()],
        )
        .await
        .map_err(|e: roka_core::Error| if e.refusal().is_some() { refuse("passkey_there_already") } else { e })?;
    only_this_session(&tx)?;
    // He has shown it in this session.
    if let Some(session) = tx.caller().session.clone() {
        tx.execute(
            "UPDATE roka_accounts.session SET second = true WHERE digest = $1",
            &[&session],
        )
        .await?;
    }
    told(&tx, me, What::PasskeyAdded).await?;
    tx.about("account", me);
    Ok(Created(seen))
}

pub(crate) async fn list(db: Reader) -> Result<Json<Vec<PasskeySeen>>> {
    db.all("SELECT id, name, created_at, used_at FROM roka_accounts.passkey WHERE account_id = $1 ORDER BY id", &[&db.account()?])
        .await
        .map(Json)
}

/// He does without this one from now on. Where a second factor is wanted, not without the last he has. His other sessions are over,
/// and he is told by mail.
pub(crate) async fn remove(tx: Tx, Path(id): Path<Id<PasskeySeen>>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = tx.account()?;
    crate::factors::one_change(&tx, me).await?;
    let gone = tx
        .execute(
            "DELETE FROM roka_accounts.passkey WHERE id = $1 AND account_id = $2",
            &[&id, &me],
        )
        .await?;
    if gone == 0 {
        return Err(Refusal::not_found().into());
    }
    if accounts.settings().second_factor {
        crate::factors::one_left(&tx, me, true).await?;
    }
    only_this_session(&tx)?;
    told(&tx, me, What::PasskeyRemoved).await?;
    tx.about("account", me);
    Ok(())
}

/// Asks any passkey of this site to sign: he chooses which on his device, and so who he is.
pub(crate) async fn sign_in_begin(tx: Tx) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let (options, state) = webauthn(&accounts)?
        .start_discoverable_authentication()
        .map_err(|e| anyhow::anyhow!("passkey: {e}"))?;
    let ceremony = asked(&tx, "sign_in", None, &state).await?;
    Ok(Json(Asked {
        ceremony,
        options: serde_json::to_value(options)?,
    }))
}

/// Checks what a passkey signed: for this site, by a key of the account it says, for what was asked of it now.
async fn signed(
    tx: &Tx,
    accounts: &Accounts,
    credential: Value,
    state: DiscoverableAuthentication,
) -> Result<Id<Account>> {
    let wrong = || -> roka_core::Error { Refusal::new(401, "login_failed").into() };
    let credential: PublicKeyCredential =
        serde_json::from_value(credential).map_err(|_| wrong())?;
    let webauthn = webauthn(accounts)?;
    let (user, key_id) = webauthn
        .identify_discoverable_authentication(&credential)
        .map_err(|_| wrong())?;
    let found: Option<Kept> = tx
        .maybe(
            "SELECT p.id, p.key FROM roka_accounts.passkey p JOIN roka_accounts.account a ON a.id = p.account_id WHERE p.key_id = $1 AND p.account_id = $2 AND a.state = 'active' FOR UPDATE OF p",
            &[&key_id.to_vec(), &Id::<Account>::new(user)],
        )
        .await?;
    let found = found.ok_or_else(wrong)?;
    let mut key: Passkey = serde_json::from_value(found.key)?;
    let done = webauthn
        .finish_discoverable_authentication_v2(&credential, state, &key)
        .map_err(|error| {
            tracing::info!(%error, "a passkey that does not sign for this");
            wrong()
        })?;
    if key.update_credential(&done) == Some(true) {
        tx.execute(
            "UPDATE roka_accounts.passkey SET key = $2 WHERE id = $1",
            &[&found.id, &serde_json::to_value(&key)?],
        )
        .await?;
    }
    tx.execute(
        "UPDATE roka_accounts.passkey SET used_at = $2 WHERE id = $1",
        &[&found.id, &tx.now()],
    )
    .await?;
    Ok(Id::new(user))
}

/// Signs him in by the passkey he chose: it is a second factor as well.
pub(crate) async fn sign_in_finish(visit: Visit, Json(input): Json<Answer>) -> Result<Reply> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let secret = sessions::random();
    let opening = sessions::Opening::of(visit.caller(), input.device.clone());
    visit
        .transaction_as("accounts.passkey_login", |tx| {
            let (accounts, secret, credential, opening) = (
                accounts.clone(),
                secret.clone(),
                input.credential.clone(),
                opening.clone(),
            );
            async move {
                let (_, state) = answered(&tx, input.ceremony, "sign_in").await?;
                let account = signed(&tx, &accounts, credential, state).await?;
                let now = tx.now();
                tx.with_commit(|last| sessions::begin(last, &secret, account, now, true, &opening));
                tx.about("account", account);
                Ok(())
            }
        })
        .await?;
    opening.reply(&secret)
}

/// Asks his passkeys to show anew that it is he.
pub(crate) async fn confirm_begin(tx: Tx) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = tx.account()?;
    let keys: Vec<Passkey> = keys_of(&tx, me)
        .await?
        .into_iter()
        .map(|(_, k)| k)
        .collect();
    check(!keys.is_empty(), "no_passkey")?;
    let (options, state) = webauthn(&accounts)?
        .start_discoverable_authentication()
        .map_err(|e| anyhow::anyhow!("passkey: {e}"))?;
    let ceremony = asked(&tx, "confirm", Some(me), &state).await?;
    Ok(Json(Asked {
        ceremony,
        options: serde_json::to_value(options)?,
    }))
}

/// He has shown anew that it is he, by a passkey of his own: also the second factor of this session, which goes on under a new number.
pub(crate) async fn confirm_finish(visit: Visit, Json(input): Json<Answer>) -> Result<Reply> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let caller = visit.caller().clone();
    let me = caller.account()?;
    let session = caller.session.clone().ok_or_else(Refusal::not_signed_in)?;
    let secret = sessions::random();
    visit
        .transaction(|tx| {
            let (accounts, secret, session, credential) = (
                accounts.clone(),
                secret.clone(),
                session.clone(),
                input.credential.clone(),
            );
            async move {
                let (whose, state) = answered(&tx, input.ceremony, "confirm").await?;
                check(whose == Some(me), "passkey_not_asked")?;
                let by = signed(&tx, &accounts, credential, state).await?;
                if by != me {
                    return Err(Refusal::new(403, "somebody_else").into());
                }
                let now = tx.now();
                tx.with_commit(|last| sessions::renew(last, &session, &secret, me, now, true));
                Ok(())
            }
        })
        .await?;
    sessions::renewed(&caller, &secret)
}
