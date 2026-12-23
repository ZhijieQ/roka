//! The credentials of an AI assistant somebody let in (OAuth 2.1): an access token good for ten minutes, and a token to renew it
//! by, good once and for thirty days unused. Renewed, both are new; the one renewed by shown again means somebody else has it, and
//! the whole of it ends. Ninety days after the person said yes it ends whatever. In the one table of sessions, as every way in
//! is: what ends his sessions ends these.

use jiff::SignedDuration;
use roka_core::{Account, Id, Record, Result, Tx};
use uuid::Uuid;

use crate::sessions::{By, admitted, digest, random};

/// How long an access token lasts.
pub const ACCESS: SignedDuration = SignedDuration::from_mins(10);
/// How long the token to renew by lasts unused.
pub const RENEW: SignedDuration = SignedDuration::from_hours(30 * 24);
/// How long an assistant is let in for at most, renewed or not: then the person says yes anew.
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

#[derive(Record)]
struct Renewed {
    id: Uuid,
}

/// New tokens for the token to renew by, where it is good and of this client; none where it is not. One shown again that was
/// renewed already ends it all.
pub async fn renew_assistant(tx: &Tx, refresh: &str, client: Uuid) -> Result<Option<Given>> {
    let (access, next, now) = (random(), random(), tx.now());
    let renewed: Option<Renewed> = tx
        .maybe(
            "UPDATE roka_accounts.session s SET digest = $3, refresh = $4, until = least($5, s.begun_at + make_interval(secs => $8)), refresh_until = least($6, s.begun_at + make_interval(secs => $8)), seen_at = $2
             FROM roka_accounts.account a
             WHERE s.refresh = $1 AND s.client_id = $7 AND s.kind = 'assistant' AND s.refresh_until > $2 AND s.begun_at + make_interval(secs => $8) > $2 AND a.id = s.account_id AND a.state = 'active'
             RETURNING s.id",
            &[&digest(refresh), &now, &digest(&access), &digest(&next), &(now + ACCESS), &(now + RENEW), &client, &(LONGEST.as_secs() as f64)],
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
            let ended = tx
                .execute(
                    "DELETE FROM roka_accounts.session WHERE id = (SELECT session_id FROM roka_accounts.renewed WHERE digest = $1)",
                    &[&digest(refresh)],
                )
                .await?;
            if ended > 0 {
                tx.note("ended", "a token shown again");
            }
            Ok(None)
        }
    }
}
