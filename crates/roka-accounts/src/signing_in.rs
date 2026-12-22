//! Signing in by a password, and showing anew that it is he. Whoever asks is never told whether there is such a login.

use std::{net::IpAddr, sync::Arc};

use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Caller, Context, Error, Event, Id, Outcome, Refusal, Result, Schema};
use roka_database::{Batch, Got, Mode, Param, Tx as Db};
use roka_guard::{Place, Purpose as For};
use roka_web::{Json, Reply, Visit};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::{
    Accounts,
    factor::{self, RECOVERY, SECRET},
    normal, password,
    sessions::{self, Opening, Shown},
};

pub(crate) const WINDOW: SignedDuration = SignedDuration::from_mins(15);
pub(crate) const MOST_WRONG: i64 = 10;
/// From one place, whoever they say they are: an office has one address for all of them.
const MOST_WRONG_FROM: i64 = 100;
const LONGEST_LOGIN: usize = 254;

/// The lock of an account (a pair of keys, apart from the single ones of the migrations): signing in holds it shared while it
/// makes the session, a new password or an account that is closed takes it alone.
pub(crate) const ACCOUNT_LOCK: i32 = 7202;

/// A login as it is marked among the attempts: people type their password there, so it is not kept as it is.
pub(crate) const MARK: Place = Place {
    purpose: For::Field,
    table: "roka_accounts.attempt",
    id: "id",
    column: "login",
    find: true,
};

/// How a try came out.
enum Came {
    In,
    /// The account is gone, or has another password by now.
    Not,
    /// The password was right, and a code is wanted.
    CodeMissing,
    /// The password was right, and the code was not.
    CodeWrong,
}

/// What a try of a password is for.
#[derive(Clone, Copy)]
enum Purpose<'a> {
    SignIn {
        secret: &'a str,
        opening: &'a Opening,
    },
    /// The session goes on under a new number: one stolen before is no good after.
    Confirm { session: &'a [u8], secret: &'a str },
}

impl Purpose<'_> {
    fn action(self) -> &'static str {
        match self {
            Self::SignIn { .. } => "accounts.login",
            Self::Confirm { .. } => "accounts.confirm",
        }
    }
}

/// What is known of a try once it has counted.
#[derive(Default)]
struct Tried {
    id: i64,
    wrong: i64,
    account: Option<Id<Account>>,
    hash: Option<String>,
}

#[derive(Deserialize, Schema)]
pub(crate) struct Login {
    /// The username, or the address of the mail.
    login: String,
    password: String,
    /// Asked for with `code_required`: of the telephone, or one that was written down.
    code: Option<String>,
    /// Signing in on a device, as he calls it (`Ann's telephone`): the answer has a token for `Authorization: Bearer …`, and no
    /// cookie is set.
    #[check(length = 1..=100)]
    device: Option<String>,
}

pub(crate) async fn login(visit: Visit, Json(input): Json<Login>) -> Result<Reply> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let secret = sessions::random();
    let shown = Shown {
        password: &input.password,
        code: input.code.as_deref(),
    };
    let opening = Opening::of(visit.caller(), input.device.clone());
    let purpose = Purpose::SignIn {
        secret: &secret,
        opening: &opening,
    };
    accounts
        .attempt(
            visit.context(),
            visit.caller(),
            &input.login,
            shown,
            purpose,
        )
        .await?;
    opening.reply(&secret)
}

#[derive(Deserialize, Schema)]
pub(crate) struct Confirm {
    password: String,
    code: Option<String>,
}

/// Lets somebody who is signed in show by his password that it is he, for this session. A wrong one counts with the others, so
/// whoever sits down at his desk cannot try for ever; the session goes on all the same.
pub(crate) async fn confirm(visit: Visit, Json(input): Json<Confirm>) -> Result<Reply> {
    let (cx, caller) = (visit.context(), visit.caller());
    let accounts: Arc<Accounts> = cx.shared()?;
    let session = caller
        .session
        .as_deref()
        .ok_or_else(Refusal::not_signed_in)?;
    let login: String = visit
        .reader()
        .await?
        .scalar(
            "SELECT value FROM roka_accounts.login WHERE account_id = $1 ORDER BY kind LIMIT 1",
            &[&caller.account()?],
        )
        .await?;
    let shown = Shown {
        password: &input.password,
        code: input.code.as_deref(),
    };
    let secret = sessions::random();
    accounts
        .attempt(
            cx,
            caller,
            &login,
            shown,
            Purpose::Confirm {
                session,
                secret: &secret,
            },
        )
        .await?;
    sessions::renewed(caller, &secret)
}

impl Accounts {
    /// One try of a password. Every one counts before the password is worked out, so tries sent at once count too; one that goes well
    /// counts no more. Each is in the audit, but for those that come while he has to wait.
    async fn attempt(
        &self,
        cx: &Context,
        caller: &Caller,
        login: &str,
        shown: Shown<'_>,
        purpose: Purpose<'_>,
    ) -> Result<()> {
        // No login is so long, but the tries count all the same; nor can the database hold what nobody can have.
        let login: String = normal(login).chars().take(LONGEST_LOGIN).collect();
        // One after the other for the same login, so that it is known how often it went wrong. Several instances side by side do not
        // wait for each other: there a try that is still being worked out counts as a wrong one.
        let _turn = self.turns.wait(&login).await;
        let (now, mark) = (cx.now(), cx.keys.mark(&MARK, &login));
        let source = match purpose {
            Purpose::SignIn { .. } => Some(caller.origin.network()),
            Purpose::Confirm { .. } => None,
        };
        let tried = count(cx, &login, &mark, source, now).await?;
        let known = tried.hash.is_some();
        // Nobody has it, or it is shut: it takes as long.
        let hash = tried.hash.clone().unwrap_or_else(|| self.nobody.clone());
        let right = password::matches(shown.password.to_owned(), hash.clone()).await?;
        let who = Caller {
            account: tried.account,
            ..caller.clone()
        };
        let mut why = "login_failed";
        if right
            && known
            && let Some(account) = tried.account
        {
            match let_in(cx, &who, (account, &hash), &tried, purpose, shown.code, now).await? {
                Came::In => return Ok(()),
                Came::CodeMissing => return Err(Refusal::new(401, "code_required").into()),
                Came::CodeWrong => why = "code_wrong",
                Came::Not => {}
            }
        }
        let from_there = match source {
            Some(source) => wrong_from(cx, tried.id, source, now).await?,
            None => false,
        };
        let mut codes = vec![why.to_owned()];
        if tried.wrong + 1 >= MOST_WRONG || from_there {
            codes.push("too_many_attempts".to_owned()); // from now on he waits
        }
        if !known && tried.account.is_some() {
            codes.push("account_shut".to_owned());
        }
        let mut event = Event::new(purpose.action(), Outcome::Refused);
        event.codes = codes;
        if tried.account.is_none() {
            let first = login.chars().next().filter(|_| login.chars().count() > 1);
            let first = first.map(String::from).unwrap_or_default();
            let mark = hex::encode(mark.get(..8).unwrap_or_default());
            event.detail = Some(json!({"login": format!("{first}••••"), "mark": mark}));
        }
        cx.record(&who, event).await;
        Err(Refusal::new(401, why).into())
    }
}

async fn count(
    cx: &Context,
    login: &str,
    mark: &[u8],
    source: Option<IpAddr>,
    now: Timestamp,
) -> Result<Tried> {
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let mut ask = Batch::default();
    ask.read(
        "login",
        "SELECT pg_advisory_xact_lock(hashtextextended('login ' || encode($1, 'hex'), 0))",
        vec![Box::new(mark.to_vec())],
    );
    ask.read(
        "login",
        "SELECT (SELECT count(*) FROM roka_accounts.attempt WHERE login = $1 AND at > $2), (SELECT count(*) FROM roka_accounts.attempt WHERE source = $3 AND at > $2)",
        vec![Box::new(mark.to_vec()), Box::new(now - WINDOW), Box::new(source)],
    );
    ask.read(
        "login",
        "SELECT a.id, CASE WHEN a.state = 'active' THEN a.password END FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE l.value = $1",
        vec![Box::new(login.to_owned())],
    );
    let mut got = tx.send(ask).await?.into_iter().skip(1).map(Got::rows);
    let (mut tried, mut from) = (Tried::default(), 0_i64);
    if let Some(row) = got.next().and_then(|rows| rows.into_iter().next()) {
        (tried.wrong, from) = (row.try_get(0)?, row.try_get(1)?);
    }
    if tried.wrong >= MOST_WRONG || from >= MOST_WRONG_FROM {
        let wait = std::time::Duration::try_from(WINDOW).unwrap_or_default();
        return Err(Refusal::new(429, "too_many_attempts").again_in(wait).into());
    }
    if let Some(row) = got.next().and_then(|rows| rows.into_iter().next()) {
        (tried.account, tried.hash) = (row.try_get(0)?, row.try_get(1)?);
    }
    let mut count = Batch::default();
    count.read(
        "login",
        "INSERT INTO roka_accounts.attempt (login, at) VALUES ($1, $2) RETURNING id",
        vec![Box::new(mark.to_vec()), Box::new(now)],
    );
    let rows = tx
        .commit(count)
        .await?
        .pop()
        .map(Got::rows)
        .unwrap_or_default();
    tried.id = rows.first().map_or(Ok(0), |row| row.try_get(0))?;
    Ok(tried)
}

/// Counts a try that went wrong with those from where it came, and says whether from now on all from there wait. Only here, not
/// while it is worked out: in the morning a whole office signs in at once. One after the other, so that the one that fills it is
/// told.
async fn wrong_from(cx: &Context, id: i64, source: IpAddr, now: Timestamp) -> Result<bool> {
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let mut count = Batch::default();
    count.read(
        "wrong from there",
        "SELECT pg_advisory_xact_lock(hashtextextended('login from ' || host($1::inet), 0))",
        vec![Box::new(source)],
    );
    count.change(
        "wrong from there",
        Some(1),
        "UPDATE roka_accounts.attempt SET source = $2 WHERE id = $1",
        vec![Box::new(id), Box::new(source)],
    );
    count.read(
        "wrong from there",
        "SELECT count(*) FROM roka_accounts.attempt WHERE source = $1 AND at > $2",
        vec![Box::new(source), Box::new(now - WINDOW)],
    );
    let rows = tx
        .commit(count)
        .await?
        .pop()
        .map(Got::rows)
        .unwrap_or_default();
    let wrong: i64 = rows.first().map_or(Ok(0), |row| row.try_get(0))?;
    Ok(wrong == MOST_WRONG_FROM)
}

async fn let_in(
    cx: &Context,
    who: &Caller,
    (account, hash): (Id<Account>, &str),
    tried: &Tried,
    purpose: Purpose<'_>,
    code: Option<&str>,
    now: Timestamp,
) -> Result<Came> {
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    // Whoever sets another password meanwhile is waited for, and then this one is no longer the one that was checked.
    let mut still = Batch::default();
    still.read(
        "login",
        "SELECT pg_advisory_xact_lock_shared($1, hashtext($2::uuid::text))",
        vec![Box::new(ACCOUNT_LOCK), Box::new(account)],
    );
    still.read(
        "login",
        "SELECT 1 FROM roka_accounts.account WHERE id = $1 AND password = $2 AND state = 'active'",
        vec![Box::new(account), Box::new(hash.to_owned())],
    );
    let there = tx
        .send(still)
        .await?
        .pop()
        .map(Got::rows)
        .unwrap_or_default();
    if there.is_empty() {
        return Ok(Came::Not);
    }
    let forget = |into: &mut Batch| {
        let with: Vec<Param> = vec![Box::new(tried.id)];
        into.change(
            "login",
            None,
            "DELETE FROM roka_accounts.attempt WHERE id = $1",
            with,
        );
    };
    let mut shown_second = false;
    let mut last = match second(cx, &tx, account, code, now).await? {
        Second::None => Batch::default(),
        Second::Used(used) => {
            shown_second = true;
            used
        }
        Second::Missing => {
            // The password was right: it is no wrong try.
            let mut last = Batch::default();
            forget(&mut last);
            tx.commit(last).await?;
            return Ok(Came::CodeMissing);
        }
        Second::Wrong => return Ok(Came::CodeWrong),
    };
    match purpose {
        Purpose::SignIn { secret, opening } => {
            sessions::begin(&mut last, secret, account, now, shown_second, opening);
        }
        Purpose::Confirm { session, secret } => {
            sessions::renew(&mut last, session, secret, account, now, shown_second);
        }
    }
    forget(&mut last);
    Event::new(purpose.action(), Outcome::Done).write(&mut last, who, now);
    tx.commit(last).await?;
    Ok(Came::In)
}

/// What becomes of the second factor in a try.
pub(crate) enum Second {
    /// He has none.
    None,
    /// It is right, and used once this is written.
    Used(Batch),
    Missing,
    Wrong,
}

/// Whether he has shown his second factor too, if he has one. Two at once with the same code go one after the other, and the
/// second finds it used.
pub(crate) async fn second(
    cx: &Context,
    tx: &Db,
    account: Id<Account>,
    code: Option<&str>,
    now: Timestamp,
) -> Result<Second> {
    let mut ask = Batch::default();
    ask.read(
        "second factor",
        "SELECT secret, step FROM roka_accounts.factor WHERE account_id = $1 AND since IS NOT NULL FOR UPDATE",
        vec![Box::new(account)],
    );
    let rows = tx.send(ask).await?.pop().map(Got::rows).unwrap_or_default();
    let Some(row) = rows.first() else {
        return Ok(Second::None);
    };
    let Some(code) = code.map(factor::plain).filter(|c| !c.is_empty()) else {
        return Ok(Second::Missing);
    };
    let mut used = Batch::default();
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        let (secret, last): (&[u8], i64) = (row.try_get(0)?, row.try_get(1)?);
        let secret = cx.keys.open(&SECRET, account.uuid(), secret)?;
        let step = factor::step_of(&secret, &code, now)?;
        let Some(step) = step.filter(|step| *step > last) else {
            return Ok(Second::Wrong);
        };
        used.change(
            "second factor",
            Some(1),
            "UPDATE roka_accounts.factor SET step = $2 WHERE account_id = $1",
            vec![Box::new(account), Box::new(step)],
        );
        return Ok(Second::Used(used));
    }
    let mut ask = Batch::default();
    ask.read(
        "recovery codes",
        "SELECT id, code FROM roka_accounts.recovery_code WHERE account_id = $1",
        vec![Box::new(account)],
    );
    let mut this = None;
    for row in tx.send(ask).await?.pop().map(Got::rows).unwrap_or_default() {
        let (id, sealed): (Uuid, &[u8]) = (row.try_get(0)?, row.try_get(1)?);
        if cx.keys.open(&RECOVERY, id, sealed)? == code.as_bytes() {
            this = Some(id);
        }
    }
    let Some(this) = this else {
        return Ok(Second::Wrong);
    };
    used.change(
        "a recovery code",
        Some(1),
        "DELETE FROM roka_accounts.recovery_code WHERE id = $1",
        vec![Box::new(this)],
    );
    Ok(Second::Used(used))
}

/// For who changes how somebody signs in: whoever is signing in just now is waited for.
pub(crate) async fn alone(tx: &roka_core::Tx, account: Id<Account>) -> Result<(), Error> {
    tx.execute(
        "SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))",
        &[&ACCOUNT_LOCK, &account],
    )
    .await
    .map(drop)
}
