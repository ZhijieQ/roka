use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Context, Id, Record, Refusal, Result, Tx, clear_out, rights_of};
use roka_database::{Batch, Got, Param, Tx as Db};
use roka_web::{COOKIE, Output, Reply, Visit};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::{Accounts, signing_in::ACCOUNT_LOCK};

/// How old `seen_at` may get before it is written again: most requests only read.
const GLANCE: SignedDuration = SignedDuration::from_mins(1);
/// So long after a session was renewed its former number is good for looking: what the pages asked just before, and one whose answer
/// with the new number got lost.
pub(crate) const FORMER: SignedDuration = SignedDuration::from_secs(30);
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
    /// Of a program, or of a script of his own: the key.
    pub key: Option<Uuid>,
    /// It is a program that comes, and no person.
    pub program: bool,
    /// What a key is limited to.
    pub only: Option<Vec<String>>,
    /// Whose it is, where `account` is not his own: he looks as that one and changes nothing, or sits in his seat.
    pub looker: Option<Id<Account>>,
    /// In whose seat he sits, also where he is asked for himself.
    pub seat: Option<Id<Account>>,
    /// He came in by his password alone where a second factor is wanted: he may only set one up.
    pub wants_second: bool,
    /// The language he chose for what the program says to him.
    pub language: Option<String>,
    /// Of an assistant: the tools he gave it, and nothing else it reaches.
    pub tools: Option<Vec<String>>,
    /// It is the account of a guest.
    pub guest: bool,
    /// When it is over by the clock, or he looks as another no more, unless he comes again before that.
    pub until: Timestamp,
    seen: Option<Timestamp>,
}

/// The first column of a row of [`Accounts::ask`] that is not of the session.
pub const BEHIND: usize = 13;

impl Accounts {
    /// Asks who a session is of; [`Accounts::found`] reads the answer. `bearer`: it was shown in `Authorization`, and is of a
    /// device or a program; otherwise it is the cookie of a browser. `also` are more columns of the same row, which may name the
    /// account as `s.account_id` and the moment as `$3`; they stand from [`BEHIND`] on: what he holds, in one statement with who he is.
    /// `himself`: he is asked for who he is, in whose seat ever he sits. `former`: by the number a session had until just now, which is not looked for with the other: hardly anybody comes with it.
    pub fn ask(
        &self,
        into: &mut Batch,
        (secret, bearer): (&str, bool),
        (former, himself): (bool, bool),
        now: Timestamp,
        also: &str,
    ) {
        let Self { settings, .. } = self;
        let by = if former {
            "s.former = $1 AND s.former_until > $3"
        } else {
            "s.digest = $1"
        };
        let kinds: Vec<&str> = if bearer {
            vec!["device", "program", "own", "assistant"]
        } else {
            vec!["browser"]
        };
        let also = if also.is_empty() {
            String::new()
        } else {
            format!(", {also}")
        };
        let sits = if himself { "false" } else { "seat IS NOT NULL" };
        into.read(
            "session",
            format!("SELECT s.id, s.account_id, s.confirmed_at, s.seen_at, s.kind, s.permissions, NOT s.second, a.language, s.tools, s.looker, a.kind = 'guest', s.seat, least(CASE WHEN s.kind IN ('program', 'own', 'assistant') THEN s.until ELSE least(s.seen_at + ($3::timestamptz - $4::timestamptz), s.begun_at + ($3::timestamptz - $5::timestamptz)) END, CASE WHEN s.looks_until > $3 THEN s.looks_until END){also} FROM (SELECT o.*, CASE WHEN looks_until > $3 THEN looks_as WHEN {sits} THEN seat ELSE whose END AS account_id, CASE WHEN looks_until > $3 OR {sits} THEN whose END AS looker FROM (SELECT id, digest, former, former_until, kind, account_id AS whose, permissions, begun_at, seen_at, confirmed_at, second, until, tools, looks_as, looks_until, (SELECT m.id FROM roka_accounts.account m WHERE m.id = seat AND m.made_up AND m.state = 'active') AS seat FROM roka_accounts.session) o) s JOIN roka_accounts.account a ON a.id = s.account_id WHERE {by} AND s.kind = ANY ($2) AND a.state = 'active' AND CASE WHEN s.kind IN ('program', 'own', 'assistant') THEN s.until > $3 ELSE s.seen_at > $4 AND s.begun_at > $5 END"),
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
        let kind: &str = row.try_get(4)?;
        let program = kind == "program";
        let key = program || kind == "own";
        let looker: Option<Id<Account>> = row.try_get(9)?;
        let guest: bool = row.try_get(10)?;
        let (account, seat): (Id<Account>, Option<Id<Account>>) =
            (row.try_get(1)?, row.try_get(11)?);
        Ok(Session {
            id,
            account,
            confirmed: row
                .try_get::<_, Option<Timestamp>>(2)?
                .filter(|_| looker.is_none() || seat == Some(account)),
            seen: row.try_get(3)?,
            key: key.then_some(id),
            program,
            only: row.try_get(5)?,
            // It stands before what is real, of which a guest reaches nothing; one he set up himself is asked for all the same.
            wants_second: !key && !guest && self.settings.second_factor && row.try_get(6)?,
            language: row.try_get(7)?,
            tools: row.try_get(8)?,
            looker,
            seat,
            guest,
            until: row.try_get(12)?,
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
            "UPDATE roka_accounts.session SET seen_at = $2 WHERE digest = (SELECT digest FROM roka_accounts.session WHERE digest = $1 AND seen_at < $3 FOR UPDATE SKIP LOCKED)",
            vec![
                Box::new(digest(secret)),
                Box::new(now),
                Box::new(now - GLANCE),
            ],
        );
        let db = cx.write.get().await?;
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
pub(crate) struct Opening {
    secret: String,
    /// The device, as he calls it (`Ann's telephone`); none: a browser.
    device: Option<String>,
    /// What it began in, as it said.
    agent: String,
}

impl Opening {
    pub(crate) fn of(caller: &roka_core::Caller, device: Option<String>) -> Self {
        Self {
            secret: random(),
            device,
            agent: caller.origin.agent.chars().take(300).collect(),
        }
    }

    /// What goes back to the one who signed in, once it is committed.
    pub(crate) fn done(self) -> SignedIn {
        SignedIn {
            bearer: self.device.is_some(),
            secret: self.secret,
        }
    }

    pub(crate) fn cookie(&self) -> String {
        cookie(Some(&self.secret))
    }
}

/// What goes back to one who signed in, or showed anew that it is he: a cookie to a browser (204), the token to a device (200).
pub(crate) struct SignedIn {
    secret: String,
    bearer: bool,
}

impl SignedIn {
    /// What he came with, under its new number.
    pub(crate) fn renewed(caller: &roka_core::Caller, secret: String) -> Self {
        Self {
            secret,
            bearer: caller.bearer,
        }
    }
}

impl Output for SignedIn {
    const STATUS: u16 = 200;
    const MAYBE: bool = true;
    fn schema() -> Option<Value> {
        Some(<Token as roka_core::Schema>::schema())
    }
    fn reply(self) -> Result<Reply> {
        if self.bearer {
            return Reply::json(200, &Token { token: self.secret });
        }
        Ok(Reply::empty().with_cookie(cookie(Some(&self.secret))))
    }
}

/// The token of a device: `Authorization: Bearer …`, until it is unused for long, old, or revoked.
#[derive(serde::Serialize, roka_core::Schema)]
pub(crate) struct Token {
    token: String,
}

/// What somebody came in by.
pub(crate) enum By {
    /// The password this hash was made of.
    Password(String),
    /// A code sent to this number.
    Number(String),
    /// A link sent to this address.
    Address(String),
    #[cfg(feature = "passkeys")]
    Passkey(Uuid),
    Elsewhere {
        issuer: String,
        subject: String,
    },
    /// The account was made for him in this transaction.
    New,
    /// What he said yes to in this session, which is still there.
    Session(Vec<u8>),
}

/// Somebody who may come in: only [`admit`] and [`admitted`] say so, and no session begins without it.
pub(crate) struct Admitted {
    account: Id<Account>,
}

/// Held together with who else is signing in, and alone by who changes how he does ([`crate::signing_in::alone`]).
const TOGETHER: &str = "SELECT pg_advisory_xact_lock_shared($1, hashtext($2::uuid::text))";

impl By {
    /// Whether the account is open and this still one of his ways in; nobody comes in as one who is made up.
    fn still(self, account: Id<Account>) -> (&'static str, Vec<Param>) {
        let account: Param = Box::new(account);
        match self {
            Self::Password(hash) => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active' AND NOT made_up AND password = $2)",
                vec![account, Box::new(hash)],
            ),
            Self::Number(number) => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account a JOIN roka_accounts.number n ON n.account_id = a.id WHERE a.id = $1 AND a.state = 'active' AND NOT a.made_up AND n.value = $2 AND n.since IS NOT NULL)",
                vec![account, Box::new(number)],
            ),
            Self::Address(address) => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account a JOIN roka_accounts.login l ON l.account_id = a.id WHERE a.id = $1 AND a.state = 'active' AND NOT a.made_up AND l.kind = 'email' AND l.verified_at IS NOT NULL AND l.value = $2)",
                vec![account, Box::new(address)],
            ),
            #[cfg(feature = "passkeys")]
            Self::Passkey(id) => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account a JOIN roka_accounts.passkey p ON p.account_id = a.id WHERE a.id = $1 AND a.state = 'active' AND NOT a.made_up AND p.id = $2)",
                vec![account, Box::new(id)],
            ),
            Self::Elsewhere { issuer, subject } => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account a JOIN roka_accounts.identity i ON i.account_id = a.id WHERE a.id = $1 AND a.state = 'active' AND NOT a.made_up AND i.issuer = $2 AND i.subject = $3)",
                vec![account, Box::new(issuer), Box::new(subject)],
            ),
            Self::New => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active' AND NOT made_up)",
                vec![account],
            ),
            Self::Session(digest) => (
                "SELECT EXISTS (SELECT FROM roka_accounts.account a JOIN roka_accounts.session s ON s.account_id = a.id WHERE a.id = $1 AND a.state = 'active' AND NOT a.made_up AND s.digest = $2)",
                vec![account, Box::new(digest)],
            ),
        }
    }
}

/// Waits for whoever is changing how he signs in or shuts him out, keeps them waiting until the transaction is over, and only then
/// looks whether what he came by still lets him in. Whoever changes it afterwards finds the session, and ends it. Nothing of the
/// account is to be held yet: who changes it holds this first, too.
pub(crate) async fn admit(tx: &Db, account: Id<Account>, by: By) -> Result<Option<Admitted>> {
    let mut ask = Batch::default();
    let lock: Vec<Param> = vec![Box::new(ACCOUNT_LOCK), Box::new(account)];
    ask.read("who comes in", TOGETHER, lock);
    let (sql, with) = by.still(account);
    ask.read("who comes in", sql, with);
    let rows = tx.send(ask).await?.pop().map(Got::rows).unwrap_or_default();
    let still = rows.first().map_or(Ok(false), |row| row.try_get(0))?;
    Ok(still.then_some(Admitted { account }))
}

/// The same in a transaction of a route.
pub(crate) async fn admitted(tx: &Tx, account: Id<Account>, by: By) -> Result<Option<Admitted>> {
    tx.execute(TOGETHER, &[&ACCOUNT_LOCK, &account]).await?;
    let (sql, with) = by.still(account);
    let with: Vec<&(dyn ToSql + Sync)> = with.iter().map(|one| &**one as _).collect();
    let still: bool = tx.scalar(sql, &with).await?;
    Ok(still.then_some(Admitted { account }))
}

/// What he showed as he came.
#[derive(Clone, Copy)]
pub(crate) struct Showed {
    /// A second factor too, or somebody else vouched for him.
    pub second: bool,
    /// That it is he: a code sent to a number alone is not enough for that, and what asks for it asks him for more.
    pub himself: bool,
}

/// Begins a session, with the commit of what else is done.
pub(crate) fn begin(
    into: &mut Batch,
    opening: &Opening,
    who: Admitted,
    now: Timestamp,
    showed: Showed,
) {
    let kind = if opening.device.is_some() {
        "device"
    } else {
        "browser"
    };
    into.change(
        "session",
        Some(1),
        "INSERT INTO roka_accounts.session (id, digest, kind, account_id, name, agent, begun_at, seen_at, confirmed_at, second) VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9)",
        vec![
            Box::new(roka_values::made(now)),
            Box::new(digest(&opening.secret)),
            Box::new(kind),
            Box::new(who.account),
            Box::new(opening.device.clone()),
            Box::new(opening.agent.clone()),
            Box::new(now),
            Box::new(showed.himself.then_some(now)),
            Box::new(showed.second),
        ],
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
        "UPDATE roka_accounts.session SET digest = $3, former = digest, former_until = $6, confirmed_at = $4, shown_anew_at = $4, second = second OR $5 WHERE digest = $1 AND account_id = $2",
        vec![Box::new(session.to_vec()), Box::new(account), Box::new(digest(secret)), Box::new(now), Box::new(second), Box::new(now + FORMER)],
    );
}

/// So long what somebody showed anew is good for one thing that asks for it alone.
const FOR_THIS: SignedDuration = SignedDuration::from_mins(2);

/// He showed for this that it is he, and for nothing else: whoever comes to the same session at once waits, and finds it used.
pub(crate) async fn shown_for_this(tx: &Tx) -> Result<()> {
    // Asked again within one transaction it is the same thing.
    if tx.caller().is_system() || tx.is_confirmed_for_this() {
        return Ok(());
    }
    // Who came by a key, or looks as another, has shown nothing.
    tx.confirmed()?;
    let sql = "WITH used AS (UPDATE roka_accounts.session SET shown_anew_at = NULL WHERE digest = $1 AND shown_anew_at > $2 RETURNING old.shown_anew_at) SELECT (SELECT shown_anew_at FROM used)";
    let since = tx.now() - FOR_THIS;
    let shown: Option<Timestamp> = tx.scalar(sql, &[&tx.caller().session, &since]).await?;
    tx.confirmed_for(shown.ok_or_else(Refusal::confirmation_required)?);
    Ok(())
}

/// Has whatever is open in a session of this account judged anew at once, in every instance: said by all that ends a session, shuts an
/// account, or has a session look as another.
pub(crate) fn judged_anew(tx: &Tx, account: Id<Account>) {
    tx.changed(rights_of(account));
}

/// Ends the sessions of a person, but for the one given: those of his browsers and his devices, and the keys he gave out himself.
pub(crate) fn end(tx: &Tx, account: Id<Account>, but: Option<Vec<u8>>) {
    let with: Vec<Param> = vec![Box::new(account), Box::new(but)];
    tx.with_commit(|last| last.change(
        "sessions",
        None,
        "DELETE FROM roka_accounts.session WHERE account_id = $1 AND kind <> 'program' AND digest IS DISTINCT FROM $2",
        with,
    ));
    judged_anew(tx, account);
}

#[derive(Record)]
struct Whose {
    id: Uuid,
    account_id: Id<Account>,
}

/// Those of the systems he signed in to from a session that is ended: they end with it, but for those he let stay on, which are of no
/// session then.
const ENDS_WITH_IT: [&str; 2] = [
    "DELETE FROM roka_accounts.session WHERE parent_id = $1 AND refresh IS NULL",
    "UPDATE roka_accounts.session SET parent_id = NULL WHERE parent_id = $1",
];

/// Ends this one, whatever it is of; false where it is over already.
pub async fn end_session(tx: &Tx, id: Uuid) -> Result<bool> {
    let sql = "DELETE FROM roka_accounts.session WHERE id = $1 RETURNING id, account_id";
    Ok(ended(tx, sql, &[&id]).await?.is_some())
}

/// The same of one of his own that is not a key: a browser, a device, an assistant, a system.
pub(crate) async fn end_his(tx: &Tx, id: Uuid, account: Id<Account>) -> Result<bool> {
    let sql = "DELETE FROM roka_accounts.session WHERE id = $1 AND account_id = $2 AND kind NOT IN ('program', 'own') RETURNING id, account_id";
    Ok(ended(tx, sql, &[&id, &account]).await?.is_some())
}

async fn ended(tx: &Tx, sql: &str, with: &[&(dyn ToSql + Sync)]) -> Result<Option<Whose>> {
    let ended: Option<Whose> = tx.maybe(sql, with).await?;
    if let Some(ended) = &ended {
        for sql in ENDS_WITH_IT {
            tx.execute(sql, &[&ended.id]).await?;
        }
        judged_anew(tx, ended.account_id);
    }
    Ok(ended)
}

/// Nobody looks as him any more, nor sits in his seat: his account is shut, and whoever did is himself again at once.
pub(crate) fn unseen(into: &mut Batch, account: Id<Account>) {
    into.change(
        "sessions",
        None,
        "UPDATE roka_accounts.session SET looks_as = NULL, looks_until = NULL WHERE looks_as = $1",
        vec![Box::new(account)],
    );
    into.change(
        "sessions",
        None,
        "UPDATE roka_accounts.session SET seat = NULL WHERE seat = $1",
        vec![Box::new(account)],
    );
}

/// He is signed out: his browser forgets the cookie.
pub(crate) struct SignedOut;

impl Output for SignedOut {
    const STATUS: u16 = 204;
    fn schema() -> Option<Value> {
        None
    }
    fn reply(self) -> Result<Reply> {
        Ok(Reply::empty().with_cookie(cookie(None)))
    }
}

/// Who is not signed in is signed out already.
pub(crate) async fn logout(visit: Visit) -> Result<SignedOut> {
    sign_out(&visit).await?;
    Ok(SignedOut)
}

/// Ends the session somebody comes with, and those of the systems he signed in to from it. What is answered has his browser forget the
/// cookie.
pub async fn sign_out(visit: &Visit) -> Result<String> {
    if let Some(session) = visit.caller().session.clone() {
        let session = &session;
        visit
            .transaction_as("accounts.logout", |tx| async move {
                let sql = "DELETE FROM roka_accounts.session WHERE digest = $1 AND kind <> 'program' RETURNING id, account_id";
                ended(&tx, sql, &[session]).await?;
                Ok(())
            })
            .await?;
    }
    Ok(cookie(None))
}

impl Accounts {
    /// Throws away what is over: sessions, attempts, links.
    pub async fn prune(&self, cx: &Context) -> Result<()> {
        let now = cx.now();
        let (idle, longest) = (
            now - self.settings.session_idle,
            now - self.settings.session_longest,
        );
        clear_out(
            cx,
            "roka_accounts.session",
            "CASE WHEN kind IN ('program', 'own') THEN until < $3 WHEN kind IN ('assistant', 'system') THEN refresh_until < $3 ELSE seen_at < $1 OR begun_at < $2 END",
            &[&idle, &longest, &now],
        )
        .await?;
        let day = now - SignedDuration::from_hours(24);
        for (table, over) in [
            ("roka_accounts.attempt", "at < $1"),
            ("roka_accounts.link", "until < $1 AND at < $1"),
            ("roka_accounts.answered", "until < $1"),
            ("roka_accounts.text_code", "at < $1"),
        ] {
            clear_out(cx, table, over, &[&day]).await?;
        }
        Ok(())
    }
}
