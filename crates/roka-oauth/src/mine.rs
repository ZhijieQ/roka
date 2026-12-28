//! For him to see: which systems have his account, and to take it back.

use jiff::Timestamp;
use roka_core::{Account, Departure, Id, Leaves, Reader, Record, Refusal, Result, Schema, Tx};
use roka_web::{Json, Path};
use serde::Serialize;
use serde_json::{Value, json};

use crate::clients::Client;

#[derive(Serialize, Schema, Record)]
pub(crate) struct MySystem {
    id: Id<Client>,
    name: String,
    /// `data:image/png;base64,…`
    picture: Option<String>,
    /// What it is told of him: `number`, `name`, `email`, `groups`, `roles`; `stays`: it may ask after he has gone.
    tells: Vec<String>,
    first_at: Timestamp,
    last_at: Timestamp,
    /// He is signed in to it now.
    signed_in: bool,
}

async fn of(db: &Reader, account: Id<Account>) -> Result<Vec<MySystem>> {
    db.all(
        "SELECT c.id, c.name, c.picture, s.first_at, s.last_at, EXISTS (SELECT FROM roka_accounts.session n WHERE n.client_id = c.id AND n.account_id = $1 AND n.kind = 'system' AND n.refresh_until > $2) AS signed_in,
           ARRAY(SELECT o.what FROM unnest(ARRAY['number', 'name', 'email', 'groups', 'roles', 'stays']) WITH ORDINALITY o(what, n)
             WHERE CASE o.what WHEN 'groups' THEN c.tells_groups AND 'name' = ANY (s.tells) WHEN 'roles' THEN c.tells_roles AND 'name' = ANY (s.tells) ELSE o.what = ANY (s.tells) END
               AND (o.what = 'number' OR NOT c.asks OR o.what = ANY (s.agreed)) ORDER BY o.n) AS tells
         FROM roka_oauth.signed_in s JOIN roka_oauth.client c ON c.id = s.client_id WHERE s.account_id = $1 ORDER BY s.last_at DESC, c.id",
        &[&account, &db.now()],
    )
    .await
}

pub(crate) async fn all(db: Reader) -> Result<Json<Vec<MySystem>>> {
    let me = db.account()?;
    Ok(Json(of(&db, me).await?))
}

/// He is signed out of it, and it is told; what he said yes to is forgotten.
pub(crate) async fn take_back(tx: Tx, Path(id): Path<Id<Client>>) -> Result<()> {
    let me = tx.account()?;
    let sql = "DELETE FROM roka_oauth.signed_in WHERE account_id = $1 AND client_id = $2";
    if tx.execute(sql, &[&me, &id]).await? == 0 {
        return Err(Refusal::not_found().into());
    }
    for sql in [
        "DELETE FROM roka_oauth.code WHERE account_id = $1 AND client_id = $2",
        "DELETE FROM roka_accounts.session WHERE account_id = $1 AND client_id = $2 AND kind = 'system'",
    ] {
        tx.execute(sql, &[&me, &id]).await?;
    }
    tx.about("system", id);
    Ok(())
}

/// His account is closed: nothing says any more where he was.
pub(crate) async fn leaves(tx: &Tx, left: &Leaves) -> Result<()> {
    if left.how == Departure::Closed {
        let sql = "DELETE FROM roka_oauth.signed_in WHERE account_id = $1";
        tx.execute(sql, &[&left.account]).await?;
    }
    Ok(())
}

/// What is known of him here, for what he may take away with him.
pub(crate) async fn known(db: Reader, account: Id<Account>) -> Result<Value> {
    let all = of(&db, account).await?;
    let all = all.iter().map(|one| {
        json!({"system": one.name, "tells": one.tells, "first_at": one.first_at, "last_at": one.last_at})
    });
    Ok(all.collect())
}
