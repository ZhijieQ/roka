//! The people a system for trying is filled with: made up, and nobody signs in as one of them. Whoever may sits in his seat.

use roka_core::{Account, Context, Id, Result, ResultExt, Tx};

use crate::{normal, sessions};

/// What the sessions of a seed are known by, to be taken away again.
const AGENT: &str = "seed";

/// Somebody who is made up, under this number: where he is there already, he is again as at the beginning.
#[doc(hidden)]
pub async fn make_up(tx: &Tx, account: Id<Account>, username: &str) -> Result<()> {
    let sql = "INSERT INTO roka_accounts.account (id, kind, state, made_up, created_at) VALUES ($1, 'person', 'active', true, $2) ON CONFLICT (id) DO UPDATE SET state = 'active', language = NULL, time_zone = NULL WHERE account.made_up";
    if tx.execute(sql, &[&account, &tx.now()]).await? == 0 {
        return Err(
            anyhow::anyhow!("{username}: an account of somebody real has his number").into(),
        );
    }
    for sql in [
        "DELETE FROM roka_accounts.login WHERE account_id = $1",
        "UPDATE roka_accounts.shut SET ended_at = now() WHERE account_id = $1 AND ended_at IS NULL",
    ] {
        tx.execute(sql, &[&account]).await?;
    }
    let sql =
        "INSERT INTO roka_accounts.login (value, kind, account_id) VALUES ($1, 'username', $2)";
    tx.execute(sql, &[&normal(username), &account])
        .await
        .if_exists("login_taken")
        .map_err(|error| error.doing(|| format!("the account of {username}")))?;
    Ok(())
}

/// Somebody a seed had made by the interface is one who is made up from now on.
#[doc(hidden)]
pub async fn is_made_up(cx: &Context, account: Id<Account>) -> Result<()> {
    let db = cx.write.get().await?;
    let sql = "WITH gone AS (DELETE FROM roka_accounts.link WHERE account_id = $1) UPDATE roka_accounts.account SET made_up = true, password = NULL WHERE id = $1";
    db.execute(sql, &[&account]).await?;
    Ok(())
}

/// A session of his that began just now, the clock standing where it does; the one he had goes.
#[doc(hidden)]
pub async fn stand_in(cx: &Context, account: Id<Account>, had: Option<String>) -> Result<String> {
    let secret = sessions::random();
    let had = had.map(|had| sessions::digest(&had));
    let db = cx.write.get().await?;
    let sql = "WITH gone AS (DELETE FROM roka_accounts.session WHERE digest = $5) INSERT INTO roka_accounts.session (id, digest, kind, account_id, agent, begun_at, seen_at, confirmed_at, second) VALUES (gen_random_uuid(), $1, 'browser', $2, $3, $4, $4, $4, true)";
    db.execute(
        sql,
        &[
            &sessions::digest(&secret),
            &account,
            &AGENT,
            &cx.now(),
            &had,
        ],
    )
    .await?;
    Ok(secret)
}

/// None of these sessions is there any more.
#[doc(hidden)]
pub async fn stood_in(cx: &Context) -> Result<()> {
    let sql = "DELETE FROM roka_accounts.session WHERE agent = $1";
    cx.write.get().await?.execute(sql, &[&AGENT]).await?;
    Ok(())
}
