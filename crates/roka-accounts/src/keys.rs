//! The keys of programs: sessions of a program, which an administrator gives out; an account of a program signs in by nothing else.
//! And those a person gives out himself for a script of his own: it does what he may, or a part of it, and nothing that asks that it is
//! he. Setting a password, or being shut out, ends them with his sessions.

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, CallersOf, Choice, Fault, Id, Pass, PassKind, Passes, Reader, Record, Refusal, Result,
    Schema, Tx, Vouched, check, refuse,
};
use roka_web::{Created, Json, Path};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    Accounts, MANAGE_ACCOUNTS,
    message::{What, told},
    sessions,
    signing_in::himself,
};

/// What is to be seen of a key: not the key.
#[derive(Clone, Debug, Serialize, Schema, Record)]
#[schema(name = "AccessKey")]
pub(crate) struct Key {
    id: Id<Key>,
    account_id: Id<Account>,
    name: String,
    /// No more than these of what the account holds; null: all of it.
    permissions: Option<Vec<String>>,
    until: Timestamp,
    created_at: Timestamp,
    used_at: Option<Timestamp>,
    /// Who gave it out. None: the system.
    created_by: Option<Id<Account>>,
    /// Who said later, as the account got more than he held who gave it out, that it stays.
    vouched_by: Option<Id<Account>>,
}

const COLUMNS: &str = "id, account_id, name, permissions, until, begun_at AS created_at, CASE WHEN seen_at > begun_at THEN seen_at END AS used_at, created_by, vouched_by";

pub(crate) async fn keys(db: Reader, Path(account): Path<Id<Account>>) -> Result<Json<Vec<Key>>> {
    db.require_everywhere(MANAGE_ACCOUNTS)?;
    let sql = format!(
        "SELECT {COLUMNS} FROM roka_accounts.session WHERE account_id = $1 AND kind IN ('program', 'own') ORDER BY id"
    );
    db.all(&sql, &[&account]).await.map(Json)
}

/// A key of a program that ends soon.
#[derive(Clone, Debug, Record)]
pub struct Ending {
    pub id: Uuid,
    /// What it was called, and as whom the program comes.
    pub name: String,
    pub login: String,
    pub begun_at: Timestamp,
    pub until: Timestamp,
}

/// So long ago last used, a key is not missed.
const UNUSED: SignedDuration = SignedDuration::from_hours(30 * 24);

/// The keys of programs that end by then and are used, but for those whose program goes by a later one already.
#[doc(hidden)]
pub async fn credentials_that_end(db: &Reader, by: Timestamp) -> Result<Vec<Ending>> {
    let sql = "SELECT s.id, coalesce(s.name, '') AS name, coalesce((SELECT l.value FROM roka_accounts.login l WHERE l.account_id = s.account_id ORDER BY l.kind LIMIT 1), '') AS login, s.begun_at, s.until FROM roka_accounts.session s
      WHERE s.kind = 'program' AND s.until > $1 AND s.until <= $2 AND s.seen_at > $3
        AND NOT EXISTS (SELECT FROM roka_accounts.session n WHERE n.account_id = s.account_id AND n.kind = 'program' AND n.until > s.until AND n.seen_at > greatest(s.seen_at, n.begun_at))
      ORDER BY s.until, s.id";
    db.all(sql, &[&db.now(), &by, &(db.now() - UNUSED)]).await
}

#[derive(Deserialize, Schema)]
#[schema(name = "NewAccessKey")]
pub(crate) struct NewKey {
    /// What it is for: `gateway in the cellar`.
    #[check(length = 1..=100)]
    name: String,
    #[check(items = 1..=100)]
    permissions: Option<Vec<String>>,
    /// At most two years from now, and one for a key of one's own.
    until: Timestamp,
}

#[derive(Serialize, Schema)]
#[schema(name = "GivenAccessKey")]
pub(crate) struct GivenKey {
    /// Shown this once: `Authorization: Bearer …`.
    secret: String,
    key: Key,
}

const LONGEST: SignedDuration = SignedDuration::from_hours(2 * 366 * 24);

pub(crate) async fn add_key(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<NewKey>,
) -> Result<Created<GivenKey>> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    fits(&tx, &input, LONGEST)?;
    let callers = tx.shared::<CallersOf>()?;
    let kind: Option<AccountKind> = tx
        .maybe(
            "SELECT kind FROM roka_accounts.account WHERE id = $1 AND state = 'active'",
            &[&account],
        )
        .await?;
    let kind = kind.ok_or_else(Refusal::not_found)?.kind;
    if kind != Kind::Program {
        return Err(refuse("not_a_program"));
    }
    // Whoever has the key holds what the program holds, or a part of it: not more than who gives it. A part is judged by the whole,
    // for what is in it is looked up each time it comes, and may be more tomorrow.
    callers.may_make_pass(&tx, account, MANAGE_ACCOUNTS).await?;
    insert(&tx, "program", account, &input).await
}

#[derive(Record)]
struct There {
    id: Uuid,
    account_id: Id<Account>,
    name: String,
    by: Option<Id<Account>>,
    permissions: Option<Vec<String>>,
}

/// The keys of programs that let somebody in now, for whoever asks in whose hands they are.
pub(crate) async fn given(tx: Tx, asked: Arc<Passes>) -> Result<()> {
    let sql = "SELECT id, account_id, coalesce(name, '') AS name, coalesce(vouched_by, created_by) AS by, permissions FROM roka_accounts.session WHERE kind = 'program' AND until > $1 AND ($2::uuid IS NULL OR account_id = $2) ORDER BY id";
    let all: Vec<There> = tx.all(sql, &[&tx.now(), &asked.of]).await?;
    asked.found(all.into_iter().map(|key| Pass {
        kind: PassKind::Key,
        id: key.id,
        account_id: key.account_id,
        name: key.name,
        by: key.by,
        only: key.permissions,
    }));
    Ok(())
}

/// Somebody else stands for these now.
pub(crate) async fn vouched(tx: Tx, it: Arc<Vouched>) -> Result<()> {
    let sql =
        "UPDATE roka_accounts.session SET vouched_by = $2 WHERE id = ANY ($1) AND kind = 'program'";
    tx.execute(sql, &[&it.ids, &it.by]).await?;
    Ok(())
}

/// What is asked for is known, and ends in time.
fn fits(tx: &Tx, input: &NewKey, longest: SignedDuration) -> Result<()> {
    let callers = tx.shared::<CallersOf>()?;
    let unknown: Vec<Fault> = (0..)
        .zip(input.permissions.iter().flatten())
        .filter(|(_, name)| !callers.0.knows(name))
        .map(|(nth, _): (usize, _)| Fault::new(format!("permissions.{nth}"), "unknown"))
        .collect();
    if !unknown.is_empty() {
        return Err(Refusal::invalid(unknown).into());
    }
    check(input.until > tx.now(), "until_has_passed")?;
    check(input.until <= tx.now() + longest, "until_too_late")
}

async fn insert(
    tx: &Tx,
    kind: &str,
    account: Id<Account>,
    input: &NewKey,
) -> Result<Created<GivenKey>> {
    let secret = sessions::new_key();
    let key: Key = tx
        .one(
            &format!("INSERT INTO roka_accounts.session (id, digest, kind, account_id, name, permissions, until, begun_at, seen_at, created_by) VALUES ($1, $2, $9, $3, $4, $5, $6, $7, $7, $8) RETURNING {COLUMNS}"),
            &[
                &tx.new_id::<Key>(),
                &sessions::digest(&secret),
                &account,
                &input.name,
                &input.permissions,
                &input.until,
                &tx.now(),
                &tx.caller().account,
                &kind,
            ],
        )
        .await?;
    tx.about("account", account);
    tx.note("key", serde_json::to_value(&key)?);
    Ok(Created(GivenKey { secret, key }))
}

/// How long one of his own lasts at most.
const HIS_LONGEST: SignedDuration = SignedDuration::from_hours(366 * 24);
/// So many somebody has at once.
const MOST_OF_HIS: i64 = 20;

fn given_out(db: &Reader) -> Result<()> {
    if db.shared::<Accounts>()?.settings().own_keys {
        return Ok(());
    }
    Err(Refusal::new(403, "own_keys_off").into())
}

/// The keys he gave out himself.
pub(crate) async fn mine(db: Reader) -> Result<Json<Vec<Key>>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM roka_accounts.session WHERE account_id = $1 AND kind = 'own' ORDER BY id"
    );
    db.all(&sql, &[&db.account()?]).await.map(Json)
}

/// A key for a script of his own. It never does more than he may at that moment, and he is told of it by mail: whoever sat at his
/// desk could have made it.
pub(crate) async fn add_mine(tx: Tx, Json(input): Json<NewKey>) -> Result<Created<GivenKey>> {
    given_out(&tx)?;
    fits(&tx, &input, HIS_LONGEST)?;
    let me = himself(&tx).await?;
    let there: i64 = tx
        .scalar(
            "SELECT count(*) FROM roka_accounts.session WHERE account_id = $1 AND kind = 'own' AND until > $2",
            &[&me, &tx.now()],
        )
        .await?;
    check(there < MOST_OF_HIS, "too_many_keys")?;
    let given = insert(&tx, "own", me, &input).await?;
    told(&tx, me, What::KeyAdded).await?;
    Ok(given)
}

pub(crate) async fn revoke_mine(tx: Tx, Path(id): Path<Id<Key>>) -> Result<()> {
    let me = tx.account()?;
    let sql = format!(
        "DELETE FROM roka_accounts.session WHERE id = $1 AND account_id = $2 AND kind = 'own' RETURNING {COLUMNS}"
    );
    let key: Key = tx.one(&sql, &[&id, &me]).await?;
    sessions::judged_anew(&tx, me);
    tx.about("account", me);
    tx.note("key", serde_json::to_value(&key)?);
    Ok(())
}

#[derive(Record)]
struct AccountKind {
    kind: Kind,
}

/// Who an account is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum Kind {
    Person,
    /// Somebody who is let in at a few addresses only ([`roka_web::Route::for_guests`]): he holds nothing, is given nothing, and is no
    /// person to whatever looks for people.
    Guest,
    Program,
}

pub(crate) async fn revoke_key(tx: Tx, Path(id): Path<Id<Key>>) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let sql = format!(
        "DELETE FROM roka_accounts.session WHERE id = $1 AND kind IN ('program', 'own') RETURNING {COLUMNS}"
    );
    let key: Key = tx.one(&sql, &[&id]).await?;
    sessions::judged_anew(&tx, key.account_id);
    tx.about("account", key.account_id);
    tx.note("key", serde_json::to_value(&key)?);
    Ok(())
}

/// A browser or a device he is signed in on.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Signed {
    id: Id<Signed>,
    kind: String,
    /// Of a device, as he called it.
    name: Option<String>,
    /// What it began in.
    agent: String,
    begun_at: Timestamp,
    seen_at: Timestamp,
    /// The one this is asked from.
    this: bool,
}

/// Where he is signed in: each browser and device.
pub(crate) async fn sessions_of_mine(db: Reader) -> Result<Json<Vec<Signed>>> {
    let this = db.caller().session.clone();
    db.all(
        "SELECT id, kind, name, agent, begun_at, seen_at, digest IS NOT DISTINCT FROM $2 AS this FROM roka_accounts.session WHERE account_id = $1 AND kind NOT IN ('program', 'own', 'system') ORDER BY seen_at DESC",
        &[&db.account()?, &this],
    )
    .await
    .map(Json)
}

/// Signs him out of all of them but the one this is asked from: he does not know which was lost, or who is in.
pub(crate) async fn end_others(tx: Tx) -> Result<()> {
    crate::factors::only_this_session(&tx)?;
    tx.about("account", tx.account()?);
    Ok(())
}

/// Signs him out of one of them: a device that was lost, a browser left open somewhere.
pub(crate) async fn end_mine(tx: Tx, Path(id): Path<Id<Signed>>) -> Result<()> {
    let me = tx.account()?;
    if sessions::end_his(&tx, id.uuid(), me).await? {
        return Ok(());
    }
    Err(Refusal::not_found().into())
}
