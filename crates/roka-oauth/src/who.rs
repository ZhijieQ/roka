//! Who may sign in to which system, and what that system is told of him.

use std::collections::HashSet;

use roka_core::{Account, Due, Id, Known, Reader, Record, Result, Tx, WhoTheyAre};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::clients::ClientRow;

pub(crate) const OPENID: &str = "openid";
pub(crate) const PROFILE: &str = "profile";
pub(crate) const EMAIL: &str = "email";
/// It may renew what it was given after he has gone.
pub(crate) const STAYS: &str = "offline_access";
pub(crate) const SCOPES: [&str; 4] = [OPENID, PROFILE, EMAIL, STAYS];

/// So many are judged in one go.
const TOGETHER: usize = 1000;

#[derive(Record)]
struct One {
    account_id: Id<Account>,
}

/// Those of these people who may sign in to this system now.
pub(crate) async fn may_in(
    db: &Reader,
    client: &ClientRow,
    these: &[Id<Account>],
) -> Result<HashSet<Id<Account>>> {
    if client.is_off() {
        return Ok(HashSet::new());
    }
    if client.everybody {
        return Ok(these.iter().copied().collect());
    }
    let mut may: HashSet<_> = these
        .iter()
        .filter(|one| client.account_ids.contains(one))
        .copied()
        .collect();
    if !client.roles.is_empty() {
        // What he has by standing in for another is not his own.
        let sql = "SELECT DISTINCT h.account_id FROM roka_permissions.held($1) h WHERE h.as_id IS NULL AND h.role = ANY ($2) AND h.account_id = ANY ($3)";
        let these = these.to_vec();
        let held: Vec<One> = db.all(sql, &[&db.now(), &client.roles, &these]).await?;
        may.extend(held.into_iter().map(|one| one.account_id));
    }
    let left: Vec<_> = these
        .iter()
        .filter(|one| !may.contains(one))
        .copied()
        .collect();
    if !client.group_ids.is_empty() && !left.is_empty() {
        let known = db.ask_maybe(WhoTheyAre { accounts: left }).await?;
        let within = |one: &Known| {
            let mut all = one.groups.iter();
            all.any(|group| client.group_ids.contains(&group.id))
        };
        let known = known.unwrap_or_default();
        may.extend(
            known
                .iter()
                .filter(|(_, one)| within(one))
                .map(|(id, _)| *id),
        );
    }
    Ok(may)
}

pub(crate) async fn may_he(db: &Reader, client: &ClientRow, he: Id<Account>) -> Result<bool> {
    Ok(may_in(db, client, &[he]).await?.contains(&he))
}

/// Ends what those have in this system who may not sign in to it any more.
pub(crate) async fn judge(tx: &Tx, client: &ClientRow) -> Result<()> {
    if client.everybody && !client.is_off() {
        return Ok(());
    }
    let sql = "SELECT DISTINCT account_id FROM roka_accounts.session WHERE client_id = $1 AND kind = 'system'";
    let all: Vec<One> = tx.all(sql, &[&client.id]).await?;
    let all: Vec<_> = all.into_iter().map(|one| one.account_id).collect();
    for some in all.chunks(TOGETHER) {
        let may = may_in(tx, client, some).await?;
        let out: Vec<_> = some.iter().filter(|one| !may.contains(one)).collect();
        if !out.is_empty() {
            let sql = "DELETE FROM roka_accounts.session WHERE client_id = $1 AND account_id = ANY ($2) AND kind = 'system'";
            tx.execute(sql, &[&client.id, &out]).await?;
            tx.about("system", client.id);
            tx.note_one_of("out", out.len());
        }
    }
    Ok(())
}

/// Those who are not to be there any more: what he may changed, and nobody tells of that here.
pub(crate) async fn judge_all(due: Due) -> Result<()> {
    let systems = {
        let db = due.read().await?;
        ClientRow::systems(&db).await?
    };
    for system in systems.iter().filter(|one| !one.everybody) {
        due.transaction(|tx| async move { judge(&tx, system).await })
            .await?;
    }
    Ok(())
}

/// What the page says that the system will know.
pub(crate) fn tells(client: &ClientRow, scopes: &[String]) -> Vec<String> {
    let has = |scope: &str| scopes.iter().any(|one| one == scope);
    let all = [
        ("number", true),
        ("name", has(PROFILE)),
        ("email", has(EMAIL)),
        ("groups", has(PROFILE) && client.tells_groups),
        ("roles", has(PROFILE) && client.tells_roles),
        ("stays", has(STAYS)),
    ];
    let told = all.iter().filter(|(_, told)| *told);
    told.map(|(what, _)| (*what).to_owned()).collect()
}

#[derive(Record)]
struct Text {
    value: String,
}

#[derive(Record)]
struct SaidYes {
    agreed: Vec<String>,
}

/// What the system is told of him now, by the names the standard has for it; where he is asked, no more than he said yes to.
pub(crate) async fn told(
    db: &Reader,
    client: &ClientRow,
    he: Id<Account>,
    scopes: &[String],
) -> Result<Map<String, Value>> {
    let mut tells = tells(client, scopes);
    if client.asks {
        let sql =
            "SELECT agreed FROM roka_oauth.signed_in WHERE account_id = $1 AND client_id = $2";
        let yes: Option<SaidYes> = db.maybe(sql, &[&he, &client.id]).await?;
        let yes = yes.map(|one| one.agreed).unwrap_or_default();
        tells.retain(|one| yes.contains(one));
    }
    let has = |what: &str| tells.iter().any(|one| one == what);
    let mut said = Map::new();
    said.insert("sub".to_owned(), json!(he));
    if has("name") || has("groups") {
        let known = db.ask_maybe(WhoTheyAre { accounts: vec![he] }).await?;
        let known = known
            .and_then(|mut all| all.remove(&he))
            .unwrap_or_default();
        if let Some(name) = known.name.filter(|_| has("name")) {
            said.insert("name".to_owned(), name.into());
        }
        if has("groups") {
            let (ids, names): (Vec<_>, Vec<_>) = known
                .groups
                .into_iter()
                .map(|one| (one.id, one.name))
                .unzip();
            said.insert("groups".to_owned(), names.into());
            said.insert("group_ids".to_owned(), json!(ids));
        }
    }
    if has("email") {
        let sql = "SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'email' AND verified_at IS NOT NULL";
        if let Some(address) = db.maybe::<Text>(sql, &[&he]).await? {
            said.insert("email".to_owned(), address.value.into());
            said.insert("email_verified".to_owned(), true.into());
        }
    }
    if has("roles") {
        let sql = "SELECT DISTINCT h.role AS value FROM roka_permissions.held($2) h WHERE h.as_id IS NULL AND h.account_id = $1 ORDER BY 1";
        let roles: Vec<Text> = db.all(sql, &[&he, &db.now()]).await?;
        let roles: Vec<_> = roles.into_iter().map(|role| role.value).collect();
        said.insert("roles".to_owned(), roles.into());
    }
    Ok(said)
}

/// He was signed in to it, and what it was told: for him to see. `agreed`: he said yes to that now.
pub(crate) async fn keep(
    tx: &Tx,
    client: Uuid,
    he: Id<Account>,
    tells: &[String],
    agreed: bool,
) -> Result<()> {
    tx.execute(
        "INSERT INTO roka_oauth.signed_in AS s (account_id, client_id, tells, agreed, first_at, last_at) VALUES ($1, $2, $3, CASE WHEN $4 THEN $3 ELSE '{}'::text[] END, $5, $5)
         ON CONFLICT (account_id, client_id) DO UPDATE SET tells = excluded.tells, agreed = CASE WHEN $4 THEN ARRAY(SELECT DISTINCT unnest(s.agreed || excluded.agreed)) ELSE s.agreed END, last_at = excluded.last_at",
        &[&he, &client, &tells, &agreed, &tx.now()],
    )
    .await?;
    Ok(())
}

/// Whether he said yes to all of this before.
pub(crate) async fn agreed(
    db: &Reader,
    client: Uuid,
    he: Id<Account>,
    tells: &[String],
) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT FROM roka_oauth.signed_in WHERE account_id = $1 AND client_id = $2 AND agreed @> $3)";
    db.scalar(sql, &[&he, &client, &tells]).await
}
