//! The people a seed makes and does things as: only where the program itself fills a new database in development.

use roka_core::{Account, Action, Caller, Context, Id, Result};

use crate::{links::set_password, password, sessions};

/// What their sessions are known by, to be taken away again.
const AGENT: &str = "seed";

/// Lets somebody a seed made sign in with this password, his address counting as shown to be his.
#[doc(hidden)]
pub async fn seeded(cx: &Context, account: Id<Account>, with: &str) -> Result<()> {
    let hash = password::cost(None).hash(with.to_owned()).await?;
    let (caller, action) = (
        Caller::system("command seed"),
        Action::new("accounts.seeded"),
    );
    cx.transaction(&caller, &action, |tx| {
        let hash = hash.clone();
        async move {
            let sql = "UPDATE roka_accounts.login SET verified_at = $2 WHERE account_id = $1 AND verified_at IS NULL";
            tx.execute(sql, &[&account, &tx.now()]).await?;
            set_password(&tx, account, &hash, None).await
        }
    })
    .await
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
