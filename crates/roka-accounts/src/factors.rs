//! Setting up a second factor, and doing without it again.

use roka_core::{Account, Id, Refusal, Result, Schema, Tx, refuse};
use roka_web::Json;
use serde::{Deserialize, Serialize};

use crate::{
    Accounts,
    elsewhere::OF_ELSEWHERE,
    factor::{self, PENDING, RECOVERY, SECRET},
    message::{What, told},
    sessions,
    signing_in::himself,
    texts::OF_THE_NUMBER_SHOWN,
};

#[derive(Serialize, Schema)]
#[schema(name = "FactorBegun")]
pub(crate) struct Begun {
    /// In letters, to type into the telephone.
    secret: String,
    /// The same as an address (`otpauth://…`), to show as a QR code.
    url: String,
}

/// Makes a secret for his telephone. It counts only once he has shown a code of it; one he has stays good until then.
pub(crate) async fn begin(tx: Tx) -> Result<Json<Begun>> {
    let accounts = tx.shared::<Accounts>()?;
    let account = may_add(&tx).await?;
    let secret = factor::random_secret();
    let sealed = tx.context().keys.seal(&PENDING, account.uuid(), &secret)?;
    let login: String = tx
        .scalar(
            "INSERT INTO roka_accounts.factor (account_id, pending) VALUES ($1, $2) ON CONFLICT (account_id) DO UPDATE SET pending = $2 RETURNING (SELECT value FROM roka_accounts.login WHERE account_id = $1 ORDER BY kind LIMIT 1)",
            &[&account, &sealed],
        )
        .await?;
    let codes = factor::codes(&secret, &accounts.settings().name, &login)?;
    let url = codes
        .to_url()
        .map_err(|e| anyhow::anyhow!("codes: {e:?}"))?;
    Ok(Json(Begun {
        secret: codes.secret().to_base32(),
        url,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "FactorCode")]
pub(crate) struct Verify {
    code: String,
}

#[derive(Serialize, Schema)]
pub(crate) struct RecoveryCodes {
    /// To write down: each is good once, for the day the telephone is lost.
    recovery_codes: Vec<String>,
}

/// He has shown that his telephone has it: from now on it is asked of him. His other sessions are over, and he is told by mail.
pub(crate) async fn verify(tx: Tx, Json(input): Json<Verify>) -> Result<Json<RecoveryCodes>> {
    let (account, now) = (may_add(&tx).await?, tx.now());
    let pending: Option<Vec<u8>> = tx
        .scalar(
            "SELECT pending FROM roka_accounts.factor WHERE account_id = $1 FOR UPDATE",
            &[&account],
        )
        .await
        .map_err(|error| {
            if error.refusal().is_some() {
                not_begun().into()
            } else {
                error
            }
        })?;
    let pending = pending.ok_or_else(not_begun)?;
    let keys = &tx.context().keys;
    let secret = keys.open(&PENDING, account.uuid(), &pending)?;
    let step = factor::step_of(&secret, &factor::plain(&input.code), now)?;
    let step = step.ok_or_else(|| refuse("code_wrong"))?;
    let sealed = keys.seal(&SECRET, account.uuid(), &secret)?;
    let recovery_codes: Vec<String> = (0..factor::RECOVERY_CODES)
        .map(|_| factor::recovery_code())
        .collect();
    let (mut ids, mut all) = (Vec::new(), Vec::new());
    for code in &recovery_codes {
        let id = roka_values::made(now);
        all.push(keys.seal(&RECOVERY, id, factor::plain(code).as_bytes())?);
        ids.push(id);
    }
    tx.execute(
        "UPDATE roka_accounts.factor SET secret = $2, pending = NULL, since = $3, step = $4 WHERE account_id = $1",
        &[&account, &sealed, &now, &step],
    )
    .await?;
    tx.execute(
        "DELETE FROM roka_accounts.recovery_code WHERE account_id = $1",
        &[&account],
    )
    .await?;
    tx.execute(
        "INSERT INTO roka_accounts.recovery_code (account_id, id, code) SELECT $1, * FROM unnest($2::uuid[], $3::bytea[])",
        &[&account, &ids, &all],
    )
    .await?;
    only_this_session(&tx)?;
    // He has shown it in this session.
    if let Some(session) = tx.caller().session.clone() {
        tx.execute(
            "UPDATE roka_accounts.session SET second = true WHERE digest = $1",
            &[&session],
        )
        .await?;
    }
    told(&tx, account, What::FactorAdded).await?;
    Ok(Json(RecoveryCodes { recovery_codes }))
}

fn not_begun() -> Refusal {
    Refusal::conflict("factor_not_begun")
}

/// He does without from now on; where a second factor is wanted, only while he has a passkey. His other sessions are over,
/// and he is told by mail.
pub(crate) async fn remove(tx: Tx) -> Result<()> {
    let accounts: std::sync::Arc<crate::Accounts> = tx.shared()?;
    let me = himself(&tx).await?;
    if accounts.settings().second_factor {
        one_left(&tx, me, false).await?;
    }
    let had = tx
        .execute(
            "DELETE FROM roka_accounts.factor WHERE account_id = $1 AND since IS NOT NULL",
            &[&me],
        )
        .await?;
    forget(&tx, me, &OF_THE_TELEPHONE).await?;
    if had > 0 {
        told(&tx, me, What::FactorRemoved).await?;
    }
    only_this_session(&tx)
}

/// What there is of the code of a telephone, and of passkeys: with both gone, an account has no second factor.
const OF_THE_TELEPHONE: [&str; 2] = [
    "DELETE FROM roka_accounts.factor WHERE account_id = $1",
    "DELETE FROM roka_accounts.recovery_code WHERE account_id = $1",
];
const OF_PASSKEYS: [&str; 1] = ["DELETE FROM roka_accounts.passkey WHERE account_id = $1"];

/// Every way he comes in by beside his password is gone.
pub(crate) async fn forget_every_way(tx: &Tx, account: Id<Account>) -> Result<()> {
    for what in [
        &OF_THE_TELEPHONE[..],
        &OF_PASSKEYS,
        &OF_ELSEWHERE,
        &OF_THE_NUMBER_SHOWN,
    ] {
        forget(tx, account, what).await?;
    }
    Ok(())
}

pub(crate) async fn forget(tx: &Tx, account: Id<Account>, what: &[&str]) -> Result<()> {
    for sql in what {
        tx.execute(sql, &[&account]).await?;
    }
    Ok(())
}

/// Whether he may set up a second factor here. Whoever came by a password alone where a second factor is wanted sets up the first
/// there is; one that is there already he shows instead, or whoever has the password would only have to add one of his own.
pub(crate) async fn may_add(tx: &Tx) -> Result<Id<Account>> {
    let me = himself(tx).await?;
    if tx.caller().second_factor_missing && has_one(tx, me, true).await? {
        return Err(Refusal::new(403, "second_factor_missing").passing().into());
    }
    Ok(me)
}

/// How he shows that it is he is another now.
pub(crate) fn only_this_session(tx: &Tx) -> Result<()> {
    let (account, session) = (tx.account()?, tx.caller().session.clone());
    tx.with_commit(|last| sessions::end(last, account, session));
    Ok(())
}

/// Where a second factor is wanted, he keeps one: a passkey, or (`code`) the code of his telephone.
pub(crate) async fn one_left(tx: &Tx, me: Id<Account>, code: bool) -> Result<()> {
    roka_core::check(has_one(tx, me, code).await?, "last_second_factor")
}

/// Whether he has a passkey, or (`code`) the code of his telephone.
async fn has_one(tx: &Tx, me: Id<Account>, code: bool) -> Result<bool> {
    let accounts: std::sync::Arc<crate::Accounts> = tx.shared()?;
    tx.scalar(
        "SELECT ($3 AND EXISTS (SELECT FROM roka_accounts.passkey WHERE account_id = $1))
             OR ($2 AND EXISTS (SELECT FROM roka_accounts.factor WHERE account_id = $1 AND since IS NOT NULL))",
        &[&me, &code, &accounts.by_passkey()],
    )
    .await
}
