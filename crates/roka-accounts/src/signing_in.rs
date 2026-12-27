//! Signing in by a password, and showing anew that it is he. Whoever asks is never told whether there is such a login.

use std::{net::IpAddr, sync::Arc, time::Duration};

use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Caller, Context, Error, Event, Id, Outcome, Refusal, Result, Schema};
use roka_database::{Batch, Got, Mode, Param, Tx as Db};
use roka_guard::{Place, Purpose as For};
use roka_web::{Json, Visit};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::{
    Accounts,
    factor::{self, RECOVERY, SECRET},
    normal, password,
    sessions::{self, By, Opening, Showed, Shown, SignedIn, admit},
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
    marked: true,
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
pub(crate) enum Purpose<'a> {
    SignIn(&'a Opening),
    /// Somebody who is in as a person shows that he is this guest too: nothing begins here.
    Pair,
    /// The session goes on under a new number: one stolen before is no good after.
    Confirm {
        session: &'a [u8],
        secret: &'a str,
    },
}

impl Purpose<'_> {
    fn action(self) -> &'static str {
        match self {
            Self::SignIn(_) => "accounts.login",
            Self::Confirm { .. } => "accounts.confirm",
            Self::Pair => "accounts.pair",
        }
    }
}

/// What is known of a try once it has counted.
#[derive(Default)]
struct Tried {
    id: i64,
    /// How often it went wrong before: by this login, or by whichever of his, whatever is more.
    wrong: i64,
    account: Option<Id<Account>>,
    /// None where nobody may come in: there is no such login, it is shut, or he waits.
    hash: Option<String>,
    /// His password was tried too often, though not by this login: it is not looked at, and he hears what anybody hears who types a
    /// wrong one. That he waits would say that this login is his too.
    waits: bool,
    guest: bool,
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

pub(crate) async fn login(visit: Visit, Json(input): Json<Login>) -> Result<SignedIn> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let shown = Shown {
        password: &input.password,
        code: input.code.as_deref(),
    };
    let opening = Opening::of(visit.caller(), input.device.clone());
    let (cx, caller, purpose) = (visit.context(), visit.caller(), Purpose::SignIn(&opening));
    accounts
        .attempt(cx, caller, &input.login, shown, purpose)
        .await?;
    Ok(opening.done())
}

#[derive(Deserialize, Schema)]
pub(crate) struct Confirm {
    password: String,
    code: Option<String>,
}

/// Lets somebody who is signed in show by his password that it is he, for this session. A wrong one counts with the others, so
/// whoever sits down at his desk cannot try for ever; the session goes on all the same.
pub(crate) async fn confirm(visit: Visit, Json(input): Json<Confirm>) -> Result<SignedIn> {
    let (cx, caller) = (visit.context(), visit.caller());
    caller.is_here_himself()?;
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
    Ok(SignedIn::renewed(caller, secret))
}

impl Accounts {
    /// One try of a password. Every one counts before the password is worked out, so tries sent at once count too; one that goes well
    /// counts no more. They count for the account, by whichever of its logins, so that its password is looked at only so often; and
    /// for the login as it was typed, which alone says when to wait, whether anybody has it or not. Each is in the audit, but for
    /// those that are told to wait.
    ///
    /// Gives whose it is, and the hash the password was checked by.
    pub(crate) async fn attempt(
        &self,
        cx: &Context,
        caller: &Caller,
        login: &str,
        shown: Shown<'_>,
        purpose: Purpose<'_>,
    ) -> Result<(Id<Account>, String)> {
        // No login is so long, but the tries count all the same; nor can the database hold what nobody can have.
        let login: String = normal(login).chars().take(LONGEST_LOGIN).collect();
        // One after the other for the same login, so that it is known how often it went wrong. Several instances side by side do not
        // wait for each other: there a try that is still being worked out counts as a wrong one.
        let _turn = self.turns.wait(&login).await;
        let (now, mark) = (cx.now(), cx.keys.mark(&MARK, &login));
        let source = match purpose {
            Purpose::SignIn(_) | Purpose::Pair => Some(caller.origin.network()),
            Purpose::Confirm { .. } => None,
        };
        let mut tried = count(cx, &login, &mark, source, now).await?;
        // Only a guest is tied: whoever types the login of somebody else hears what anybody hears who types a wrong password.
        let no_guest = matches!(purpose, Purpose::Pair) && !tried.guest;
        if no_guest {
            tried.hash = None;
        }
        let known = tried.hash.is_some();
        // Nobody has it, it is shut, or he waits: it takes as long.
        let hash = tried.hash.clone().unwrap_or_else(|| self.nobody.clone());
        let right = password::matches(shown.password.to_owned(), hash.clone()).await?;
        let who = match purpose {
            Purpose::SignIn(_) | Purpose::Confirm { .. } => Caller {
                account: tried.account,
                ..caller.clone()
            },
            Purpose::Pair => caller.clone(),
        };
        let mut why = "login_failed";
        if right
            && known
            && let Some(account) = tried.account
        {
            match let_in(cx, &who, (account, &hash), &tried, purpose, shown.code, now).await? {
                Came::In => {
                    // Whoever is tied is checked by it once more.
                    if !matches!(purpose, Purpose::Pair) {
                        self.work_out_anew(cx, account, shown.password, &hash).await;
                    }
                    return Ok((account, hash));
                }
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
        if !known && !tried.waits && tried.account.is_some() {
            codes.push(
                if no_guest {
                    "not_a_guest"
                } else {
                    "account_shut"
                }
                .to_owned(),
            );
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

impl Accounts {
    /// Keeps a password as hard to work out as new ones are, where it was kept by another cost: only now is it known. He is in all the
    /// same where that cannot be done.
    async fn work_out_anew(&self, cx: &Context, account: Id<Account>, password: &str, was: &str) {
        if !password::of_another_cost(was) {
            return;
        }
        let done = async {
            let hash = password::cost(None).hash(password.to_owned()).await?;
            let db = cx.write.get().await?;
            let sql =
                "UPDATE roka_accounts.account SET password = $3 WHERE id = $1 AND password = $2";
            db.execute(sql, &[&account, &was, &hash]).await?;
            Ok::<(), Error>(())
        };
        if let Err(error) = done.await {
            tracing::warn!(%error, "a password stays as it was kept before");
        }
    }
}

/// Counts a try, or refuses it where one has to wait.
async fn count(
    cx: &Context,
    login: &str,
    mark: &[u8],
    source: Option<IpAddr>,
    now: Timestamp,
) -> Result<Tried> {
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let mut ask = Batch::default();
    // Those of one account one after the other, by whichever of its logins they come.
    ask.read(
        "login",
        "SELECT pg_advisory_xact_lock(hashtextextended('login ' || coalesce((SELECT account_id::text FROM roka_accounts.login WHERE value = $2), encode($1, 'hex')), 0))",
        vec![Box::new(mark.to_vec()), Box::new(login.to_owned())],
    );
    ask.read(
        "login",
        "SELECT (SELECT count(*) FROM roka_accounts.attempt WHERE login = $1 AND at > $2), (SELECT at FROM roka_accounts.attempt WHERE login = $1 AND at > $2 ORDER BY at DESC OFFSET $4 LIMIT 1), (SELECT at FROM roka_accounts.attempt WHERE source = $3 AND at > $2 ORDER BY at DESC OFFSET $5 LIMIT 1), (SELECT count(*) FROM roka_accounts.attempt WHERE account_id = his.id AND at > $2), (SELECT at FROM roka_accounts.attempt WHERE account_id = his.id AND at > $2 ORDER BY at DESC OFFSET $4 LIMIT 1) FROM (SELECT (SELECT account_id FROM roka_accounts.login WHERE value = $6) AS id) his",
        vec![
            Box::new(mark.to_vec()),
            Box::new(now - WINDOW),
            Box::new(source),
            Box::new(MOST_WRONG - 1),
            Box::new(MOST_WRONG_FROM - 1),
            Box::new(login.to_owned()),
        ],
    );
    ask.read(
        "login",
        "SELECT a.id, CASE WHEN a.state = 'active' THEN a.password END, a.kind = 'guest' FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE l.value = $1",
        vec![Box::new(login.to_owned())],
    );
    let mut got = tx.send(ask).await?.into_iter().skip(1).map(Got::rows);
    let mut tried = Tried::default();
    // The one that has to grow old before there is room again: by this login, by where it comes from, and by his account.
    let mut fills: [Option<Timestamp>; 3] = [None; 3];
    if let Some(row) = got.next().and_then(|rows| rows.into_iter().next()) {
        tried.wrong = row.try_get::<_, i64>(0)?.max(row.try_get(3)?);
        fills = [row.try_get(1)?, row.try_get(2)?, row.try_get(4)?];
    }
    // Who is in already knows his own account; who signs in is not told.
    if source.is_some() {
        tried.waits = fills[2].take().is_some();
    }
    if let Some(fills) = fills.into_iter().flatten().max() {
        let wait = until_old(fills, WINDOW, now);
        return Err(Refusal::new(429, "too_many_attempts").again_in(wait).into());
    }
    if let Some(row) = got.next().and_then(|rows| rows.into_iter().next()) {
        (tried.account, tried.hash) = (row.try_get(0)?, row.try_get(1)?);
        tried.guest = row.try_get(2)?;
    }
    // What is not looked at is no try of his password: it makes him wait no longer.
    let counts = tried.account.filter(|_| !tried.waits);
    if tried.waits {
        tried.hash = None;
    }
    let mut count = Batch::default();
    count.read(
        "login",
        "INSERT INTO roka_accounts.attempt (login, account_id, at) VALUES ($1, $2, $3) RETURNING id",
        vec![Box::new(mark.to_vec()), Box::new(counts), Box::new(now)],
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

/// How long until something of `at` no longer counts among those of the last while.
pub(crate) fn until_old(at: Timestamp, window: SignedDuration, now: Timestamp) -> Duration {
    Duration::try_from((at + window).duration_since(now)).unwrap_or_default()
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
    let Some(admitted) = admit(&tx, account, By::Password(hash.to_owned())).await? else {
        return Ok(Came::Not);
    };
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
        Purpose::SignIn(opening) => {
            let showed = Showed {
                second: shown_second,
                himself: true,
            };
            sessions::begin(&mut last, opening, admitted, now, showed);
        }
        Purpose::Confirm { session, secret } => {
            sessions::renew(&mut last, session, secret, account, now, shown_second);
        }
        Purpose::Pair => {}
    }
    forget(&mut last);
    // Whoever ties the two says so once it is done.
    if !matches!(purpose, Purpose::Pair) {
        Event::new(purpose.action(), Outcome::Done).write(&mut last, who, now);
    }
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

/// The same for who changes how he himself signs in, and that he is still in: since he was let in at the door, whoever changed the
/// password, or got back into the account by a link, may have put him out.
pub(crate) async fn himself(tx: &roka_core::Tx) -> Result<Id<Account>, Error> {
    let me = tx.account()?;
    alone(tx, me).await?;
    let still: bool = tx
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_accounts.session WHERE digest = $1 AND account_id = $2)",
            &[&tx.caller().session, &me],
        )
        .await?;
    if still {
        Ok(me)
    } else {
        Err(Refusal::not_signed_in().into())
    }
}
