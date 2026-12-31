use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, CallersOf, Happening, Id, Permission, Reader, Record, Refusal, Result, Schema, Tx,
    check, refuse,
};
use roka_web::{Json, Path};
use serde::{Deserialize, Serialize};

use crate::{Kind, State, beside, sessions::judged_anew, signing_in::himself};

/// To see the system as somebody else sees it, without changing anything.
pub const LOOK_AS: Permission = Permission::new(
    "accounts.look_as",
    "See the system as somebody else sees it, without changing anything",
);

const LONGEST: SignedDuration = SignedDuration::from_hours(1);

/// Somebody looks as another from now on.
#[derive(Clone, Debug)]
pub struct Looks {
    pub by: Id<Account>,
    pub as_account: Id<Account>,
    pub why: String,
    pub until: Timestamp,
}

impl Happening for Looks {
    const NAME: &'static str = "accounts.looks";
}

#[derive(Deserialize, Schema)]
#[schema(name = "LookAs")]
pub(crate) struct Why {
    /// What for: the one he looks as reads it.
    #[check(length = 1..=500)]
    why: String,
}

/// That he looks as another now.
#[derive(Serialize, Schema, Record)]
#[schema(name = "Looking")]
pub(crate) struct Looking {
    /// As whom.
    account_id: Id<Account>,
    until: Timestamp,
}

pub(crate) async fn begin(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<Why>,
) -> Result<Json<Looking>> {
    tx.caller().is_here_himself()?;
    tx.require_everywhere(LOOK_AS)?;
    let me = himself(&tx).await?;
    check(me != account, "is_himself")?;
    let (kind, state) = beside::standing(&tx, account)
        .await?
        .ok_or_else(Refusal::not_found)?;
    check(kind == Kind::Person, "not_a_person")?;
    check(state == State::Active, "account_shut")?;
    let callers = tx.shared::<CallersOf>()?;
    callers.no_more_than_caller(&tx, account, LOOK_AS).await?;
    let until = tx.now() + LONGEST;
    let session = tx.caller().session.clone();
    let set = tx
        .execute(
            "UPDATE roka_accounts.session SET looks_as = $2, looks_until = $3 WHERE digest = $1",
            &[&session, &account, &until],
        )
        .await?;
    if set != 1 {
        return Err(Refusal::not_signed_in().into());
    }
    judged_anew(&tx, me);
    tx.about("account", account);
    tx.note("why", input.why.clone());
    tx.tell(Looks {
        by: me,
        as_account: account,
        why: input.why,
        until,
    })
    .await?;
    Ok(Json(Looking {
        account_id: account,
        until,
    }))
}

pub(crate) async fn now(db: Reader) -> Result<Json<Option<Looking>>> {
    let session = db.caller().session.clone();
    db.maybe(
        "SELECT looks_as AS account_id, looks_until AS until FROM roka_accounts.session WHERE digest = $1 AND looks_until > $2",
        &[&session, &db.now()],
    )
    .await
    .map(Json)
}

pub(crate) async fn end(tx: Tx) -> Result<()> {
    if tx.caller().acting.is_none() || tx.caller().is_seated() {
        return Err(refuse("not_looking"));
    }
    tx.execute(
        "UPDATE roka_accounts.session SET looks_as = NULL, looks_until = NULL WHERE digest = $1",
        &[&tx.caller().session],
    )
    .await?;
    if let Some(himself) = tx.caller().acting {
        judged_anew(&tx, himself);
    }
    tx.about("account", tx.account()?);
    Ok(())
}
