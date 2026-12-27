//! Whoever manages accounts puts right what somebody signs in by: a username, an address or a telephone number that was typed wrong, or that
//! is another now. What is new is the account's at once, but opens nothing before he has shown that it is his: until then nobody
//! gets back in by the address or signs in by the number. He is told by whom, and so is the address or the number before.

use std::sync::Arc;

use roka_core::{Account, Happening, Id, Result, ResultExt, Schema, Tx, check};
use roka_web::{Json, Path};
use serde::Deserialize;

use crate::{
    Accounts, Kind, MANAGE_ACCOUNTS, State, beside,
    links::{Address, Given, Purpose, came_in_before, void_now},
    manage::{AccountSeen, not_above, standing, username_of, welcome},
    message::{Message, What},
    normal, sessions,
    signing_in::alone,
    texts::{self, Number},
};

/// Somebody else changed what he signs in by.
#[derive(Clone, Copy, Debug)]
pub struct SetRight {
    pub account: Id<Account>,
    pub by: Id<Account>,
    pub what: LoginKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginKind {
    Username,
    Email,
    Number,
}

impl Happening for SetRight {
    const NAME: &'static str = "accounts.set_right";
}

/// One whose logins may be put right by who asks: whoever would get into it by the new one holds no more than he does.
/// `of`: whose it can be.
async fn opened(tx: &Tx, account: Id<Account>, of: &[Kind]) -> Result<AccountSeen> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    alone(tx, account).await?;
    let Json(seen) = standing(tx, account).await?;
    not_above(tx, account).await?;
    check(
        seen.state == State::Active && of.contains(&seen.kind) && !seen.made_up,
        "account_shut",
    )?;
    tx.about("account", account);
    Ok(seen)
}

/// Tells him, but for what he did himself.
async fn tell(tx: &Tx, account: Id<Account>, what: LoginKind) -> Result<()> {
    match tx.caller().account.filter(|by| *by != account) {
        Some(by) => tx.tell(SetRight { account, by, what }).await,
        None => Ok(()),
    }
}

#[derive(Deserialize, Schema)]
#[schema(name = "UsernameInput")]
pub(crate) struct Username {
    /// Without an @.
    #[check(length = 1..=100)]
    username: String,
}

/// The one before is free again: it was a mistake, and may be another's name.
pub(crate) async fn username(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<Username>,
) -> Result<Json<AccountSeen>> {
    let seen = opened(&tx, account, &[Kind::Person, Kind::Guest]).await?;
    let username = username_of(&tx, &input.username).await?;
    if seen.username.as_ref() == Some(&username) {
        return Ok(Json(seen));
    }
    tx.execute(
        "INSERT INTO roka_accounts.login (value, kind, account_id) VALUES ($1, 'username', $2) ON CONFLICT (account_id, kind) DO UPDATE SET value = $1",
        &[&username, &account],
    )
    .await
    .if_exists("login_taken")
    .at_field("username")?;
    // A guest is told of nothing: whoever changed it tells him.
    if seen.kind == Kind::Person {
        tell(&tx, account, LoginKind::Username).await?;
    }
    standing(&tx, account).await
}

/// A letter goes to the new address: with a link to show that it is his, or, where he never came in yet, to set his password by. The same
/// address again sends another, as long as he has not shown it.
pub(crate) async fn email(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<Address>,
) -> Result<Json<AccountSeen>> {
    let seen = opened(&tx, account, &[Kind::Person]).await?;
    let accounts: Arc<Accounts> = tx.shared()?;
    let address = normal(&input.email);
    let same = seen.email.as_ref() == Some(&address);
    if same && seen.email_verified {
        return Ok(Json(seen));
    }
    // What went to the wrong address opens nothing any more.
    void_now(&tx, account).await?;
    if !same {
        tx.execute(
            "INSERT INTO roka_accounts.login (value, kind, account_id) VALUES ($1, 'email', $2) ON CONFLICT (account_id, kind) DO UPDATE SET value = $1, verified_at = NULL, bounced_at = NULL, bounces = 0, bounce_at = NULL",
            &[&address, &account],
        )
        .await
        .if_exists("login_taken")
        .at_field("email")?;
    }
    if came_in_before(&tx, account).await? {
        let link = accounts
            .link(
                &tx,
                Purpose::Email,
                Some(&address),
                Some(account),
                true,
                Given::Person,
            )
            .await?
            .or_too_soon()?;
        accounts.tell(&tx, What::AddressGiven, &address, link.as_deref())?;
    } else {
        welcome(&tx, account, seen.username, Some(address)).await?;
    }
    if !same {
        if let Some(before) = seen.email.filter(|_| seen.email_verified) {
            let by = match tx.caller().account.filter(|by| *by != account) {
                Some(by) => beside::logins(&tx, by).await?.called(),
                None => None,
            };
            let message = Message {
                by,
                ..Message::new(&tx, What::EmailChanged, &before, None)?
            };
            accounts.send(&tx, message)?;
        }
        tell(&tx, account, LoginKind::Email).await?;
    }
    standing(&tx, account).await
}

/// He shows that it is his where he gives a number himself. Whoever came in by the one before is out.
pub(crate) async fn number(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<Number>,
) -> Result<Json<AccountSeen>> {
    let seen = opened(&tx, account, &[Kind::Person]).await?;
    let accounts: Arc<Accounts> = tx.shared()?;
    let number = accounts.reached(&input.number)?;
    if seen.number.as_ref() == Some(&number) {
        return Ok(Json(seen));
    }
    tx.execute(
        "INSERT INTO roka_accounts.number (account_id, value) VALUES ($1, $2) ON CONFLICT (account_id) DO UPDATE SET value = $2, since = NULL",
        &[&account, &number],
    )
    .await
    .if_exists("login_taken")
    .at_field("number")?;
    if let Some(before) = seen.number.filter(|_| seen.number_verified) {
        let (caller, now) = (tx.caller(), tx.now());
        let keep = caller.session.clone();
        let keep = keep.filter(|_| caller.account == Some(account));
        tx.with_commit(|last| {
            texts::used(last, account, now);
            sessions::end(last, account, keep);
        });
        texts::goodbye(&tx, &before)?;
    }
    tell(&tx, account, LoginKind::Number).await?;
    standing(&tx, account).await
}
