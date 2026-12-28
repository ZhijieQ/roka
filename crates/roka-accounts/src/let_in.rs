//! What a program holds that somebody let in (OAuth 2.1): an AI assistant that does things for him by the tools he gave it, or another
//! system he signed in to by his account here, which may ask who he is and nothing else. An access token is good for ten minutes, and
//! a token to renew it by once, and for thirty days unused. Renewed, both are new; the one renewed by shown again means somebody else
//! has it, and the whole of it ends. Ninety days after the person came in it ends whatever. In the one table of sessions, as every
//! way in is: what ends his sessions ends these.

use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Id, Reader, Record, Result, Tx};
use uuid::Uuid;

use crate::sessions::{By, FORMER, admitted, digest, end_session, random};

/// How long an access token lasts.
pub const ACCESS: SignedDuration = SignedDuration::from_mins(10);
/// How long the token to renew by lasts unused.
pub const RENEW: SignedDuration = SignedDuration::from_hours(30 * 24);
/// How long it lasts at most, renewed or not: then the person says yes, or signs in, anew.
pub const LONGEST: SignedDuration = SignedDuration::from_hours(90 * 24);

/// What the assistant is given.
#[derive(Clone, Debug)]
pub struct Given {
    pub session: Uuid,
    pub access: String,
    pub refresh: String,
}

/// Lets an assistant in for him, to the tools he chose; none where the session he said yes in is over by now.
pub async fn let_in_assistant(
    tx: &Tx,
    (account, said_in): (Id<Account>, Vec<u8>),
    client: Uuid,
    name: &str,
    tools: &[String],
) -> Result<Option<Given>> {
    if admitted(tx, account, By::Session(said_in)).await?.is_none() {
        return Ok(None);
    }
    let (id, access, refresh, now) = (tx.new_id::<Uuid>().uuid(), random(), random(), tx.now());
    let name: String = name.chars().take(100).collect();
    tx.execute(
        "INSERT INTO roka_accounts.session (id, digest, kind, account_id, name, agent, begun_at, seen_at, second, until, tools, client_id, refresh, refresh_until) VALUES ($1, $2, 'assistant', $3, $4, '', $5, $5, true, $6, $7, $8, $9, $10)",
        &[&id, &digest(&access), &account, &name, &now, &(now + ACCESS), &tools, &client, &digest(&refresh), &(now + RENEW)],
    )
    .await?;
    tx.about("session", id);
    Ok(Some(Given {
        session: id,
        access,
        refresh,
    }))
}

/// Somebody who signs in to another system.
#[derive(Clone, Debug)]
pub struct ToSystem<'a> {
    pub account: Id<Account>,
    /// The session he was sent there from, as it is kept.
    pub from: Vec<u8>,
    pub client: Uuid,
    /// What the system is called.
    pub name: &'a str,
    pub scopes: &'a [String],
    /// It may renew what it is given after he has gone.
    pub stays: bool,
    pub signed_in_at: Timestamp,
}

/// What the other system is given.
#[derive(Clone, Debug)]
pub struct GivenSystem {
    pub session: Uuid,
    pub access: String,
    pub refresh: Option<String>,
}

#[derive(Record)]
struct One {
    id: Uuid,
}

/// Signs him in there; none where the session he was sent from is over by now. Sent there from the same browser again it is the same
/// session, unless it may renew: the token of before is good a moment longer.
pub async fn let_in_system(tx: &Tx, to: &ToSystem<'_>) -> Result<Option<GivenSystem>> {
    if admitted(tx, to.account, By::Session(to.from.clone()))
        .await?
        .is_none()
    {
        return Ok(None);
    }
    let (access, now) = (random(), tx.now());
    let refresh = to.stays.then(random);
    let name: String = to.name.chars().take(100).collect();
    let from: One = tx
        .one(
            "SELECT id FROM roka_accounts.session WHERE digest = $1 FOR UPDATE",
            &[&to.from],
        )
        .await?;
    let again: Option<One> = if to.stays {
        None
    } else {
        tx.maybe(
            "UPDATE roka_accounts.session SET former = digest, former_until = least(until, $3), digest = $4, until = $5, refresh_until = $6, scopes = $7, asks_for = $7, signed_in_at = $8, name = $9, seen_at = $10
             WHERE parent_id = $1 AND client_id = $2 AND kind = 'system' AND refresh IS NULL RETURNING id",
            &[&from.id, &to.client, &(now + FORMER), &digest(&access), &(now + ACCESS), &(now + LONGEST), &to.scopes, &to.signed_in_at, &name, &now],
        )
        .await?
    };
    let id = match again {
        Some(again) => again.id,
        None => {
            let id = tx.new_id::<Uuid>().uuid();
            tx.execute(
                "INSERT INTO roka_accounts.session (id, digest, kind, account_id, name, agent, begun_at, seen_at, second, until, client_id, refresh, refresh_until, parent_id, scopes, asks_for, signed_in_at) VALUES ($1, $2, 'system', $3, $4, '', $5, $5, true, $6, $7, $8, $9, $10, $11, $11, $12)",
                &[&id, &digest(&access), &to.account, &name, &now, &(now + ACCESS), &to.client, &refresh.as_deref().map(digest), &(now + LONGEST), &from.id, &to.scopes, &to.signed_in_at],
            )
            .await?;
            id
        }
    };
    tx.about("session", id);
    Ok(Some(GivenSystem {
        session: id,
        access,
        refresh,
    }))
}

/// New tokens for the token to renew by, where it is good and of this client; none where it is not. One shown again that was
/// renewed already ends it all.
pub async fn renew(tx: &Tx, refresh: &str, client: Uuid) -> Result<Option<Given>> {
    let (access, next, now) = (random(), random(), tx.now());
    let renewed: Option<One> = tx
        .maybe(
            "UPDATE roka_accounts.session s SET digest = $3, refresh = $4, until = least($5, s.begun_at + make_interval(secs => $8)), refresh_until = CASE WHEN s.kind = 'system' THEN s.refresh_until ELSE least($6, s.begun_at + make_interval(secs => $8)) END, seen_at = $2
             FROM roka_accounts.account a
             WHERE s.refresh = $1 AND s.client_id = $7 AND s.kind IN ('assistant', 'system') AND s.refresh_until > $2 AND s.seen_at > $9 AND s.begun_at + make_interval(secs => $8) > $2 AND a.id = s.account_id AND a.state = 'active'
             RETURNING s.id",
            &[&digest(refresh), &now, &digest(&access), &digest(&next), &(now + ACCESS), &(now + RENEW), &client, &(LONGEST.as_secs() as f64), &(now - RENEW)],
        )
        .await?;
    match renewed {
        Some(renewed) => {
            tx.execute(
                "INSERT INTO roka_accounts.renewed (digest, session_id) VALUES ($1, $2)",
                &[&digest(refresh), &renewed.id],
            )
            .await?;
            Ok(Some(Given {
                session: renewed.id,
                access,
                refresh: next,
            }))
        }
        None => {
            // Renewed by already, however long ago: whoever shows it now has what he should not.
            let of = "SELECT (SELECT session_id FROM roka_accounts.renewed WHERE digest = $1)";
            let of: Option<Uuid> = tx.scalar(of, &[&digest(refresh)]).await?;
            if let Some(of) = of
                && end_session(tx, of).await?
            {
                tx.note("ended", "a token shown again");
            }
            Ok(None)
        }
    }
}

#[derive(Record)]
struct When {
    at: Timestamp,
}

/// When he last showed in this session that it is he: as he signed in, or since.
pub async fn signed_in_at(db: &Reader, session: &[u8]) -> Result<Option<Timestamp>> {
    let sql = "SELECT greatest(begun_at, confirmed_at) AS at FROM roka_accounts.session WHERE digest = $1";
    Ok(db
        .maybe::<When>(sql, &[&session])
        .await?
        .map(|when| when.at))
}

/// Somebody who is signed in to another system.
#[derive(Clone, Debug, Record)]
pub struct InSystem {
    pub id: Uuid,
    pub account_id: Id<Account>,
    pub client_id: Uuid,
    pub parent_id: Option<Uuid>,
    /// All he let the system be told, and what the token of now is for.
    pub scopes: Vec<String>,
    pub asks_for: Vec<String>,
    pub signed_in_at: Timestamp,
}

const IN_SYSTEM: &str = "SELECT s.id, s.account_id, s.client_id, s.parent_id, s.scopes, s.asks_for, s.signed_in_at FROM roka_accounts.session s JOIN roka_accounts.account a ON a.id = s.account_id AND a.state = 'active' WHERE s.kind = 'system'";

/// Whose the access token is that a system shows, as long as it is good.
pub async fn in_system_by(db: &Reader, access: &str) -> Result<Option<InSystem>> {
    let digest = digest(access);
    let one: Option<InSystem> = db
        .maybe(
            &format!("{IN_SYSTEM} AND s.digest = $1 AND s.until > $2"),
            &[&digest, &db.now()],
        )
        .await?;
    if one.is_some() {
        return Ok(one);
    }
    db.maybe(
        &format!("{IN_SYSTEM} AND s.former = $1 AND s.former_until > $2"),
        &[&digest, &db.now()],
    )
    .await
}

/// The same by the number of the session.
pub async fn in_system(db: &Reader, session: Uuid) -> Result<Option<InSystem>> {
    db.maybe(&format!("{IN_SYSTEM} AND s.id = $1"), &[&session])
        .await
}

/// The token of now is for these alone.
pub async fn asks_for(tx: &Tx, session: Uuid, scopes: &[String]) -> Result<()> {
    tx.execute(
        "UPDATE roka_accounts.session SET asks_for = $2 WHERE id = $1",
        &[&session, &scopes],
    )
    .await?;
    Ok(())
}
