//! A guest and a person who are one: whoever signed in as the person goes on as the guest, and back, without signing in anew. The
//! session stays that of the person, who has shown all that is asked of him; one that the guest began never becomes the person's: that
//! one signs in as anybody does, second factor and all. So there is no way from the one that opens less to the one that opens more.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Choice, Error, Id, Reader, Record, Refusal, Result, ResultExt, Schema, Tx, check,
    refuse,
};
use roka_web::{Json, Path, Visit};
use serde::{Deserialize, Serialize};

use crate::{
    Accounts, Kind, MANAGE_ACCOUNTS, State, beside,
    manage::not_above,
    sessions::{By, Shown, admitted},
    signing_in::{Purpose, alone, himself},
};

/// One of the two.
#[derive(Serialize, Schema)]
#[schema(name = "OneOfPair")]
struct One {
    account_id: Id<Account>,
    /// What he signs in by there.
    login: Option<String>,
    /// Whether it lets him in now.
    active: bool,
}

/// The two accounts of one who has both.
#[derive(Serialize, Schema)]
pub(crate) struct Pair {
    guest: One,
    person: One,
    since: Timestamp,
    /// As which he signed in: as the person he goes on as either, as the guest he signs in anew to be the person.
    signed_in_as: Which,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum Which {
    Guest,
    Person,
}

#[derive(Clone, Copy, Record)]
struct Two {
    guest_id: Id<Account>,
    person_id: Id<Account>,
    since: Timestamp,
}

async fn of(db: &Reader, account: Id<Account>) -> Result<Option<Two>> {
    let sql = "SELECT guest_id, person_id, since FROM roka_accounts.pair WHERE guest_id = $1 OR person_id = $1";
    db.maybe(sql, &[&account]).await
}

async fn one(db: &Reader, account_id: Id<Account>) -> Result<One> {
    let standing = beside::standing(db, account_id).await?;
    Ok(One {
        account_id,
        login: beside::logins(db, account_id).await?.called(),
        active: standing.is_some_and(|(_, state)| state == State::Active),
    })
}

/// The pair he is one of, as either of them; none where he has one account only.
pub(crate) async fn mine(db: Reader) -> Result<Json<Option<Pair>>> {
    let Some(two) = of(&db, db.account()?).await? else {
        return Ok(Json(None));
    };
    let caller = db.caller();
    let signed_in_as = if caller.guest && !caller.switched {
        Which::Guest
    } else {
        Which::Person
    };
    Ok(Json(Some(Pair {
        guest: one(&db, two.guest_id).await?,
        person: one(&db, two.person_id).await?,
        since: two.since,
        signed_in_as,
    })))
}

#[derive(Deserialize, Schema)]
pub(crate) struct PairWith {
    /// What the guest signs in by.
    login: String,
    password: String,
    /// Asked for with `code_required`.
    code: Option<String>,
}

/// Whoever is in as a person, and has just shown it, ties the guest he is as well, by showing that he is that one too. It counts as a try
/// to sign in as the guest does: nobody learns by it what he could not learn at the door. What is wrong is what he typed, and not who he
/// is: a 422, where the door has a 401.
pub(crate) async fn tie(visit: Visit, Json(input): Json<PairWith>) -> Result<()> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let shown = Shown {
        password: &input.password,
        code: input.code.as_deref(),
    };
    let (cx, caller) = (visit.context(), visit.caller());
    let (guest, hash) = accounts
        .attempt(cx, caller, &input.login, shown, Purpose::Pair)
        .await
        .map_err(|e| match e {
            Error::Refused(no) if no.status == 401 => refuse(no.code.clone()),
            Error::Refused(_) | Error::Failed(_) => e,
        })?;
    visit
        .transaction(|tx| {
            let hash = hash.clone();
            async move {
                let me = himself(&tx).await?;
                // Whoever gave him another password meanwhile, or shut him out, was first.
                let still = admitted(&tx, guest, By::Password(hash)).await?;
                check(still.is_some(), "login_failed")?;
                tx.execute(
                    "INSERT INTO roka_accounts.pair (guest_id, person_id, since) VALUES ($1, $2, $3)",
                    &[&guest, &me, &tx.now()],
                )
                .await
                .if_exists("paired_already")?;
                // From before they were two again, if they were a pair once: nobody is the guest who did not say so.
                tx.execute(HIMSELF_AGAIN, &[&me]).await?;
                tx.about("account", guest);
                tx.note("pair_with", me.to_string());
                Ok(())
            }
        })
        .await
}

/// Whoever went on as the guest is himself again: there is no such guest for him any more.
pub(crate) const HIMSELF_AGAIN: &str = "UPDATE roka_accounts.session SET as_guest = false WHERE as_guest AND account_id IN (SELECT person_id FROM roka_accounts.pair WHERE guest_id = $1 OR person_id = $1)";

/// The two are two again, whichever of them this is.
pub(crate) async fn untied(tx: &Tx, account: Id<Account>) -> Result<bool> {
    tx.execute(HIMSELF_AGAIN, &[&account]).await?;
    let sql = "DELETE FROM roka_accounts.pair WHERE guest_id = $1 OR person_id = $1";
    Ok(tx.execute(sql, &[&account]).await? > 0)
}

pub(crate) async fn untie_mine(tx: Tx) -> Result<()> {
    let me = himself(&tx).await?;
    let two = of(&tx, me).await?.ok_or_else(|| refuse("not_paired"))?;
    untied(&tx, me).await?;
    tx.about("account", two.guest_id);
    tx.note("pair_with", me.to_string());
    Ok(())
}

/// Whoever manages accounts does it for him.
pub(crate) async fn untie(tx: Tx, Path(account): Path<Id<Account>>) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let there = beside::standing(&tx, account).await?;
    there.ok_or_else(Refusal::not_found)?;
    let two = of(&tx, account)
        .await?
        .ok_or_else(|| refuse("not_paired"))?;
    alone(&tx, two.person_id).await?;
    not_above(&tx, two.person_id).await?;
    check(untied(&tx, two.person_id).await?, "not_paired")?;
    tx.about("account", two.guest_id);
    tx.note("pair_with", two.person_id.to_string());
    Ok(())
}

#[derive(Deserialize, Schema)]
pub(crate) struct Switch {
    to: Which,
}

/// He goes on as the other of the two, in the same session, where that is the person's.
pub(crate) async fn switch(tx: Tx, Json(input): Json<Switch>) -> Result<()> {
    let me = tx.account()?;
    let two = of(&tx, me).await?.ok_or_else(|| refuse("not_paired"))?;
    let other = match input.to {
        Which::Guest => two.guest_id,
        Which::Person => two.person_id,
    };
    if other == me {
        return Ok(());
    }
    // Whoever shuts it, or is about to, was first; and nobody does until this is done.
    let open = admitted(&tx, other, By::New).await?;
    check(open.is_some(), "pair_shut")?;
    let caller = tx.caller();
    check(!caller.guest || caller.switched, "sign_in_as_him")?;
    let set = tx
        .execute(
            "UPDATE roka_accounts.session SET as_guest = $2, looks_as = NULL, looks_until = NULL WHERE digest = $1 AND account_id = $3 AND kind IN ('browser', 'device') AND EXISTS (SELECT FROM roka_accounts.pair WHERE person_id = $3 AND guest_id = $4)",
            &[
                &caller.session,
                &(input.to == Which::Guest),
                &two.person_id,
                &two.guest_id,
            ],
        )
        .await?;
    // It was ended meanwhile, or the two are no pair any more; or he came with a key, which is always his own.
    if set != 1 {
        return Err(Refusal::not_signed_in().into());
    }
    tx.about("account", other);
    Ok(())
}

#[derive(Deserialize, Schema)]
#[schema(name = "GuestPassword")]
pub(crate) struct GuestPassword {
    password: String,
}

/// The password of a guest, where he does not know it any more: whoever manages accounts gives him another and hands it to him, for no
/// letter reaches him. Whoever is in as him by the one before is out; the person he is as well stays in.
pub(crate) async fn give_password(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<GuestPassword>,
) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let (kind, state) = beside::standing(&tx, account)
        .await?
        .ok_or_else(Refusal::not_found)?;
    check(kind == Kind::Guest, "not_a_guest")?;
    check(state == State::Active, "account_shut")?;
    crate::manage::give_password(&tx, account, input.password).await?;
    tx.about("account", account);
    Ok(())
}
