//! For what works beside the program on its database: the modules of a system, its tools, its backups. They ask here and do not
//! read the tables, which may change from one version to the next.

use std::collections::HashMap;

use jiff::Timestamp;
use roka_core::{Account, Action, Caller, Context, Id, Reader, Record, Result};

use crate::{Kind, Manage, State, normal};

#[derive(Record)]
struct Standing {
    kind: Kind,
    state: State,
}

/// What an account is, and how it stands; none where there is none.
pub async fn standing(db: &Reader, account: Id<Account>) -> Result<Option<(Kind, State)>> {
    let found: Option<Standing> = db
        .maybe(
            "SELECT kind, state FROM roka_accounts.account WHERE id = $1",
            &[&account],
        )
        .await?;
    Ok(found.map(|s| (s.kind, s.state)))
}

/// What somebody signs in by, for who looks after him.
#[derive(Record)]
pub struct Logins {
    pub username: Option<String>,
    pub email: Option<String>,
    /// He has shown that the address is his.
    pub email_verified: bool,
}

impl Logins {
    /// What others know him by.
    pub fn called(self) -> Option<String> {
        self.username.or(self.email)
    }
}

pub async fn logins(db: &Reader, account: Id<Account>) -> Result<Logins> {
    db.one(
        "SELECT (SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'username') AS username, (SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'email') AS email, EXISTS (SELECT FROM roka_accounts.login WHERE account_id = $1 AND kind = 'email' AND verified_at IS NOT NULL) AS email_verified",
        &[&account],
    )
    .await
}

#[derive(Record)]
struct Mail {
    account_id: Id<Account>,
    value: String,
}

pub async fn mails_of(
    db: &Reader,
    accounts: &[Id<Account>],
) -> Result<HashMap<Id<Account>, String>> {
    let sql = "SELECT account_id, value FROM roka_accounts.login WHERE account_id = ANY ($1) AND kind = 'email'";
    let all: Vec<Mail> = db.all(sql, &[&accounts]).await?;
    Ok(all
        .into_iter()
        .map(|one| (one.account_id, one.value))
        .collect())
}

#[derive(Record)]
struct Whose {
    account_id: Id<Account>,
}

/// The account a login is of, as people type it.
pub async fn by_login(db: &Reader, login: &str) -> Result<Option<Id<Account>>> {
    let found: Option<Whose> = db
        .maybe(
            "SELECT account_id FROM roka_accounts.login WHERE value = $1",
            &[&normal(login)],
        )
        .await?;
    Ok(found.map(|w| w.account_id))
}

/// Whether anybody has an account in this database: it is lived in. A database without the tables yet is not.
pub async fn lived_in(db: &tokio_postgres::Client) -> anyhow::Result<bool> {
    let there = "SELECT to_regclass('roka_accounts.account') IS NOT NULL";
    if !db.query_one(there, &[]).await?.try_get::<_, bool>(0)? {
        return Ok(false);
    }
    let any = "SELECT EXISTS (SELECT 1 FROM roka_accounts.account)";
    Ok(db.query_one(any, &[]).await?.try_get(0)?)
}

/// Ends every session of every browser and device: after a backup is put back, everybody signs in anew. Programs keep their keys.
pub async fn end_all_sessions(db: &tokio_postgres::Client) -> anyhow::Result<u64> {
    let sql = "DELETE FROM roka_accounts.session WHERE kind <> 'program'";
    Ok(db.execute(sql, &[]).await?)
}

#[derive(Record)]
struct Closed {
    account_id: Id<Account>,
}

/// Whose account was closed since then, by the program's clock: for whoever keeps that beside the database, to close them again
/// in one put back from before.
pub async fn closed_since(db: &Reader, since: Timestamp) -> Result<Vec<Id<Account>>> {
    let all: Vec<Closed> = db
        .all(
            "SELECT account_id FROM roka.removal WHERE what = 'account' AND at >= $1 AND account_id IS NOT NULL GROUP BY account_id ORDER BY min(at)",
            &[&since],
        )
        .await?;
    Ok(all.into_iter().map(|c| c.account_id).collect())
}

/// Closes once more an account that was closed after the database was as it is now: what is known of him goes again. False where
/// it is closed already, or not there.
pub async fn close_again(cx: &Context, account: Id<Account>) -> Result<bool> {
    let (caller, action) = (
        Caller::system("accounts.close_again"),
        Action::new("accounts.close_again"),
    );
    cx.transaction(&caller, &action, |tx| async move {
        let open = standing(&tx, account)
            .await?
            .is_some_and(|(_, state)| state != State::Closed);
        if open {
            tx.close_account(account).await?;
        }
        Ok(open)
    })
    .await
}
