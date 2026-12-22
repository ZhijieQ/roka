use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Context, Event, Id, Outcome, Refusal, Result};
use roka_database::{Batch, Param};
use roka_web::{COOKIE, Reply, Visit};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::Accounts;

/// How old `seen_at` may get before it is written again: most requests only read.
const GLANCE: SignedDuration = SignedDuration::from_mins(1);
/// How a key begins: whoever looks for secrets that were let out finds it.
const KEY: &str = "rk_";

/// What is kept of a secret that was given out: who reads the table cannot use it.
pub fn digest(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}
pub(crate) fn random() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}
pub(crate) fn new_key() -> String {
    format!("{KEY}{}", random())
}

/// What somebody shows that it is he.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    pub password: &'a str,
    /// Of his telephone, or one he has written down; only asked of who has a second factor.
    pub code: Option<&'a str>,
}

/// Who a session is of: of a browser, a device or a program.
#[derive(Clone, Debug)]
pub struct Session {
    pub id: Uuid,
    pub account: Id<Account>,
    pub confirmed: Option<Timestamp>,
    /// Of a program: its key.
    pub key: Option<Uuid>,
    /// What a key is limited to.
    pub only: Option<Vec<String>>,
    /// He came in by his password alone where a second factor is wanted: he may only set one up.
    pub wants_second: bool,
    /// The language he chose for what the program says to him.
    pub language: Option<String>,
    /// Of an assistant: the tools he gave it, and nothing else it reaches.
    pub tools: Option<Vec<String>>,
    seen: Option<Timestamp>,
}

impl Accounts {
    /// Asks who a session is of; [`Accounts::found`] reads the answer. `bearer`: it was shown in `Authorization`, and is of a
    /// device or a program; otherwise it is the cookie of a browser. `also` are more columns of the same row, which may name the
    /// account as `s.account_id` and the moment as `$3`; they stand behind the ninth: what he holds, in one statement with who he is.
    pub fn ask(&self, into: &mut Batch, secret: &str, bearer: bool, now: Timestamp, also: &str) {
        let Self { settings, .. } = self;
        let kinds: Vec<&str> = if bearer {
            vec!["device", "program", "assistant"]
        } else {
            vec!["browser"]
        };
        let also = if also.is_empty() {
            String::new()
        } else {
            format!(", {also}")
        };
        into.read(
            "session",
            format!("SELECT s.id, s.account_id, s.confirmed_at, s.seen_at, s.kind, s.permissions, NOT s.second, a.language, s.tools{also} FROM roka_accounts.session s JOIN roka_accounts.account a ON a.id = s.account_id WHERE s.digest = $1 AND s.kind = ANY ($2) AND a.state = 'active' AND CASE WHEN s.kind IN ('program', 'assistant') THEN s.until > $3 ELSE s.seen_at > $4 AND s.begun_at > $5 END"),
            vec![
                Box::new(digest(secret)),
                Box::new(kinds),
                Box::new(now),
                Box::new(now - settings.session_idle),
                Box::new(now - settings.session_longest),
            ],
        );
    }

    /// 401 where it is nobody's, or is over.
    pub fn found(&self, row: Option<&tokio_postgres::Row>) -> Result<Session> {
        let row = row.ok_or_else(Refusal::not_signed_in)?;
        let id: Uuid = row.try_get(0)?;
        let program = row.try_get::<_, &str>(4)? == "program";
        Ok(Session {
            id,
            account: row.try_get(1)?,
            confirmed: row.try_get(2)?,
            seen: row.try_get(3)?,
            key: program.then_some(id),
            only: row.try_get(5)?,
            wants_second: !program && self.settings.second_factor && row.try_get(6)?,
            language: row.try_get(7)?,
            tools: row.try_get(8)?,
        })
    }

    /// Writes down that he is there, now and then.
    pub async fn seen(&self, cx: &Context, session: &Session, secret: &str) -> Result<()> {
        let now = cx.now();
        if session
            .seen
            .is_some_and(|seen| now.duration_since(seen) <= GLANCE)
        {
            return Ok(());
        }
        let mut batch = Batch::default();
        batch.change(
            "session",
            None,
            "UPDATE roka_accounts.session SET seen_at = $2 WHERE digest = $1",
            vec![Box::new(digest(secret)), Box::new(now)],
        );
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        batch.alone(&db).await?;
        Ok(())
    }
}

/// The cookie of a session; none takes it away.
pub(crate) fn cookie(secret: Option<&str>) -> String {
    let rest = "Path=/; HttpOnly; Secure; SameSite=Lax";
    match secret {
        Some(secret) => format!("{COOKIE}={secret}; {rest}"),
        None => format!("{COOKIE}=; {rest}; Max-Age=0"),
    }
}

/// Where a session begins: in a browser, which keeps it in a cookie, or on a device, which is given it to show in `Authorization`.
#[derive(Clone, Debug)]
pub struct Opening {
    /// The device, as he calls it (`Ann's telephone`); none: a browser.
    pub device: Option<String>,
    /// What it began in, as it said.
    pub agent: String,
}

impl Opening {
    pub(crate) fn of(caller: &roka_core::Caller, device: Option<String>) -> Self {
        Self {
            device,
            agent: caller.origin.agent.chars().take(300).collect(),
        }
    }

    /// What goes back to the one who signed in: a cookie, or the token in the answer.
    pub(crate) fn reply(&self, secret: &str) -> Result<Reply> {
        Ok(match self.device {
            None => Reply::empty().with_cookie(cookie(Some(secret))),
            Some(_) => Reply::json(
                200,
                &Token {
                    token: secret.to_owned(),
                },
            )?,
        })
    }
}

/// What goes back to one who showed anew that it is he: what he came with, under its new number.
pub(crate) fn renewed(caller: &roka_core::Caller, secret: &str) -> Result<Reply> {
    Ok(if caller.bearer {
        Reply::json(
            200,
            &Token {
                token: secret.to_owned(),
            },
        )?
    } else {
        Reply::empty().with_cookie(cookie(Some(secret)))
    })
}

/// The token of a device: `Authorization: Bearer …`, until it is unused for long, old, or revoked.
#[derive(serde::Serialize, roka_core::Schema)]
pub(crate) struct Token {
    pub token: String,
}

/// Begins a session, with the commit of what else is done; `second`: he showed a second factor too.
pub(crate) fn begin(
    into: &mut Batch,
    secret: &str,
    account: Id<Account>,
    now: Timestamp,
    second: bool,
    opening: &Opening,
) {
    let kind = if opening.device.is_some() {
        "device"
    } else {
        "browser"
    };
    into.change(
        "session",
        Some(1),
        "INSERT INTO roka_accounts.session (id, digest, kind, account_id, name, agent, begun_at, seen_at, confirmed_at, second) VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $7, $8)",
        vec![
            Box::new(roka_values::made(now)),
            Box::new(digest(secret)),
            Box::new(kind),
            Box::new(account),
            Box::new(opening.device.clone()),
            Box::new(opening.agent.clone()),
            Box::new(now),
            Box::new(second),
        ],
    );
}

/// What the session was begun by is not enough to say that it is he: what asks for that asks him for more.
pub(crate) fn not_confirmed(into: &mut Batch, secret: &str) {
    into.change(
        "session",
        Some(1),
        "UPDATE roka_accounts.session SET confirmed_at = NULL WHERE digest = $1",
        vec![Box::new(digest(secret))],
    );
}

/// He showed anew that it is he: the session goes on under a new number, and counts as shown now; `second`: by a second factor.
pub(crate) fn renew(
    into: &mut Batch,
    session: &[u8],
    secret: &str,
    account: Id<Account>,
    now: Timestamp,
    second: bool,
) {
    into.change(
        "session",
        Some(1),
        "UPDATE roka_accounts.session SET digest = $3, confirmed_at = $4, second = second OR $5 WHERE digest = $1 AND account_id = $2",
        vec![Box::new(session.to_vec()), Box::new(account), Box::new(digest(secret)), Box::new(now), Box::new(second)],
    );
}

/// Ends the sessions of a person, but for the one given: those of his browsers and his devices.
pub(crate) fn end(into: &mut Batch, account: Id<Account>, but: Option<Vec<u8>>) {
    let with: Vec<Param> = vec![Box::new(account), Box::new(but)];
    into.change(
        "sessions",
        None,
        "DELETE FROM roka_accounts.session WHERE account_id = $1 AND kind <> 'program' AND digest IS DISTINCT FROM $2",
        with,
    );
}

/// Who is not signed in is signed out already.
pub(crate) async fn logout(visit: Visit) -> Result<Reply> {
    let caller = visit.caller();
    if let Some(session) = &caller.session {
        let (cx, mut batch) = (visit.context(), Batch::default());
        batch.change(
            "session",
            None,
            "DELETE FROM roka_accounts.session WHERE digest = $1 AND kind <> 'program'",
            vec![Box::new(session.clone())],
        );
        Event::new("accounts.logout", Outcome::Done).write(&mut batch, caller, cx.now());
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        batch.alone(&db).await?;
    }
    Ok(Reply::empty().with_cookie(cookie(None)))
}

impl Accounts {
    /// Throws away what is over: sessions, attempts, links.
    pub async fn prune(&self, cx: &Context) -> Result<()> {
        let (now, mut batch) = (cx.now(), Batch::default());
        let Self { settings, .. } = self;
        batch.change(
            "prune",
            None,
            "DELETE FROM roka_accounts.session WHERE CASE kind WHEN 'program' THEN until < $3 WHEN 'assistant' THEN refresh_until < $3 ELSE seen_at < $1 OR begun_at < $2 END",
            vec![
                Box::new(now - settings.session_idle),
                Box::new(now - settings.session_longest),
                Box::new(now),
            ],
        );
        let day = now - SignedDuration::from_hours(24);
        for sql in [
            "DELETE FROM roka_accounts.attempt WHERE at < $1",
            "DELETE FROM roka_accounts.link WHERE until < $1 AND at < $1",
            "DELETE FROM roka_accounts.ceremony WHERE until < $1",
            "DELETE FROM roka_accounts.text_code WHERE at < $1",
        ] {
            batch.change("prune", None, sql, vec![Box::new(day)]);
        }
        let db = cx.write.get().await.map_err(roka_database::Error::from)?;
        batch.alone(&db).await?;
        Ok(())
    }
}
