//! Signing in by a code sent to a telephone number, where the deployment has it so. It is one thing shown, and the weakest: a text can
//! be read on the way, and whoever talks the telephone company into it has the number. So it is never the second factor, a session
//! begun by it alone has not shown that it is he (what asks for that asks for his password or a passkey), and nobody signs up by
//! it. Whoever asks for a code is told the same whether the number is somebody's or not.

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Caller, Context, Event, Id, Outcome, Record, Refusal, Result, Schema, Secret, Tx,
    check,
};
use roka_database::{Batch, Got, Mode, Tx as Db};
use roka_guard::{Place, Purpose as For};
use roka_tasks::{Enqueue, Job, Task};
use roka_web::{Json, Visit};
use roka_words::{Text, Words};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    Accounts,
    factors::{forget, only_this_session},
    message::{What, told},
    sessions::{self, By, Opening, Showed, SignedIn, admit},
    signing_in::{ACCOUNT_LOCK, Second, himself, second, until_old},
};

/// Gets a few words to a telephone number once the transaction is committed: a service for texts, which a system brings. They may hold
/// a code: they stand in no log, and are sealed until they go out.
pub trait Texts: Send + Sync {
    fn text(&self, tx: &Tx, number: &str, words: &Secret) -> Result<()>;
}

/// How far a deployment goes with it.
#[derive(Clone, Debug)]
pub struct Reach {
    /// How a number begins that is sent to: `+49`; `+` is any.
    pub to: Vec<String>,
    /// Codes a day, in all: what it may cost where somebody finds a way around the other limits.
    pub a_day: i64,
}

/// How long a code is good, from when it is sent, and how long it may take until it is.
const GOOD: SignedDuration = SignedDuration::from_mins(5);
/// Tries of one code. With [`MOST_CODES`] that makes thirty a day for a number, of a million.
const MOST_TRIES: i32 = 3;
/// So many a number gets in a day, or an account asks for; and one a minute.
pub(crate) const MOST_CODES: i64 = 10;
/// So many are asked for from one place in an hour.
const MOST_FROM: i64 = 50;

/// A code, together with the id it was asked for by.
const CODE: Place = Place {
    purpose: For::Field,
    table: "roka_accounts.text_code",
    id: "id",
    column: "code",
    marked: true,
};

const ITS_CODES: &str = "DELETE FROM roka_accounts.text_code WHERE account_id = $1 OR number = (SELECT value FROM roka_accounts.number WHERE account_id = $1)";
/// What goes when somebody lost his telephone. One he never showed to be his signs in nobody, and stays.
pub(crate) const OF_THE_NUMBER_SHOWN: [&str; 2] = [
    ITS_CODES,
    "DELETE FROM roka_accounts.number WHERE account_id = $1 AND since IS NOT NULL",
];
/// What goes when he closes his account, or takes the number off.
pub(crate) const OF_THE_NUMBER: [&str; 2] = [
    ITS_CODES,
    "DELETE FROM roka_accounts.number WHERE account_id = $1",
];

/// A number as it is kept, `+491511234567`: the blanks and signs people write in it do not count.
pub(crate) fn plain(number: &str) -> Option<String> {
    let number: String = number
        .chars()
        .filter(|c| !c.is_whitespace() && !"-()./".contains(*c))
        .collect();
    let digits = number.strip_prefix('+')?;
    let fits = (7..=15).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit());
    fits.then_some(number)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, roka_core::Choice)]
enum Purpose {
    SignIn,
    /// The number is to be his.
    Number,
}

#[derive(Record)]
struct Counted {
    /// When the last went there, and those that have to grow old before there is room again.
    last: Option<Timestamp>,
    fills: Option<Timestamp>,
    mine: Option<Timestamp>,
    there: Option<Timestamp>,
}

impl Accounts {
    fn reach(&self) -> Result<(&Reach, &Arc<dyn Texts>)> {
        let there = self.texts.as_ref().map(|(reach, texts)| (reach, texts));
        there.ok_or_else(|| Refusal::new(403, "text_sign_in_off").into())
    }

    /// A number as it is kept, if codes are sent to such a one.
    pub(crate) fn reached(&self, number: &str) -> Result<String> {
        let (reach, _) = self.reach()?;
        let number = plain(number).ok_or_else(|| roka_core::refuse("number_invalid"))?;
        check(
            reach.to.iter().any(|begins| number.starts_with(begins)),
            "number_not_reached",
        )?;
        Ok(number)
    }

    /// Asks for a code for a number, and gives the id it is shown with. All the same whether it is somebody's: that is looked at
    /// by the task that sends it.
    async fn ask_for(&self, tx: &Tx, purpose: Purpose, number: &str) -> Result<Asked> {
        let number = self.reached(number)?;
        let (now, me) = (tx.now(), tx.caller().account);
        let me = me.filter(|_| purpose == Purpose::Number);
        let source = me.is_none().then(|| tx.caller().origin.network());
        tx.one_at_a_time(&format!("texts to {number}")).await?;
        let (minute, hour, day) = (
            SignedDuration::from_mins(1),
            SignedDuration::from_hours(1),
            SignedDuration::from_hours(24),
        );
        let lately: Counted = tx
            .one(
                "SELECT (SELECT max(at) FROM roka_accounts.text_code WHERE number = $1 AND at > $2) AS last, (SELECT at FROM roka_accounts.text_code WHERE number = $1 AND at > $3 ORDER BY at DESC OFFSET $7 LIMIT 1) AS fills, (SELECT at FROM roka_accounts.text_code WHERE account_id = $4 AND purpose = 'number' AND at > $3 ORDER BY at DESC OFFSET $7 LIMIT 1) AS mine, (SELECT at FROM roka_accounts.text_code WHERE source = $5 AND at > $6 ORDER BY at DESC OFFSET $8 LIMIT 1) AS there",
                &[
                    &number,
                    &(now - minute),
                    &(now - day),
                    &me,
                    &source,
                    &(now - hour),
                    &(MOST_CODES - 1),
                    &(MOST_FROM - 1),
                ],
            )
            .await?;
        let waits = [
            (lately.fills, day),
            (lately.mine, day),
            (lately.there, hour),
            (lately.last, minute),
        ];
        let waits = waits
            .into_iter()
            .filter_map(|(at, window)| Some(until_old(at?, window, now)));
        if let Some(wait) = waits.max() {
            return Err(Refusal::new(429, "too_many_attempts").again_in(wait).into());
        }
        let id = tx.new_id::<Asked>();
        tx.execute(
            "INSERT INTO roka_accounts.text_code (id, purpose, number, account_id, source, at, until) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[&id, &purpose, &number, &me, &source, &now, &(now + GOOD)],
        )
        .await?;
        let caller = tx.caller();
        let languages = caller.language.iter().chain(&caller.origin.languages);
        tx.enqueue(SendCode {
            id: id.uuid(),
            languages: languages.cloned().collect(),
        })?;
        Ok(Asked { id })
    }

    /// Words with a code in them; the last line lets a browser fill it in on the pages of this system alone.
    fn say(&self, words: &Words, language: &str, key: &str, code: Option<&str>) -> String {
        let with = json!({"code": code});
        let said = Text::words(key, with).say(words, language);
        let host = self.settings.public_url.split_once("://");
        let host = host.and_then(|(_, rest)| rest.split(['/', ':']).next());
        match (code, host) {
            (Some(code), Some(host)) => format!("{said}\n\n@{host} #{code}"),
            _ => said,
        }
    }
}

#[derive(Deserialize, Schema)]
#[schema(name = "NumberInput")]
pub(crate) struct Number {
    /// As it is dialled from abroad: +49 151 1234567.
    #[check(length = 1..=40)]
    pub number: String,
}

/// What a code is shown with.
#[derive(Serialize, Schema)]
#[schema(name = "CodeSent")]
pub(crate) struct Asked {
    id: Id<Asked>,
}

/// Sends a code to a number, if it is that of an account.
pub(crate) async fn begin(tx: Tx, Json(input): Json<Number>) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let asked = accounts.ask_for(&tx, Purpose::SignIn, &input.number);
    asked.await.map(Json)
}

/// Makes the code and sends it. That a number is nobody's is known only here.
#[derive(Serialize, Deserialize)]
pub(crate) struct SendCode {
    id: Uuid,
    /// The languages of whoever asked, best first.
    languages: Vec<String>,
}

#[derive(Record)]
struct Waiting {
    purpose: Purpose,
    number: String,
    account_id: Option<Id<Account>>,
}

#[derive(Record)]
struct Whose {
    id: Id<Account>,
    language: Option<String>,
}

impl Task for SendCode {
    const NAME: &'static str = "accounts.text_code";

    async fn run(self, job: Job) -> Result<()> {
        let Self { id, languages } = &self;
        job.transaction(|tx| async move { send_code(&tx, *id, languages).await })
            .await
    }
}

async fn send_code(tx: &Tx, id: Uuid, languages: &[String]) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let Ok((reach, texts)) = accounts.reach() else {
        return Ok(()); // switched off meanwhile
    };
    let now = tx.now();
    // One that waited too long is not sent any more: he has asked for another.
    let waiting: Option<Waiting> = tx
        .maybe(
            "SELECT purpose, number, account_id FROM roka_accounts.text_code WHERE id = $1 AND sent_at IS NULL AND until > $2 FOR UPDATE",
            &[&id, &now],
        )
        .await?;
    let Some(waiting) = waiting else {
        return Ok(());
    };
    let whose: Option<Whose> = tx
        .maybe(
            "SELECT a.id, a.language FROM roka_accounts.account a WHERE a.state = 'active' AND a.id = coalesce($1, (SELECT account_id FROM roka_accounts.number WHERE value = $2 AND since IS NOT NULL))",
            &[&waiting.account_id, &waiting.number],
        )
        .await?;
    let Some(whose) = whose else {
        return Ok(());
    };
    // One after the other, so that they are counted right.
    tx.one_at_a_time("texts of a day").await?;
    let sent: i64 = tx
        .scalar(
            "SELECT count(*) FROM roka_accounts.text_code WHERE sent_at > $1",
            &[&(now - SignedDuration::from_hours(24))],
        )
        .await?;
    if sent >= reach.a_day {
        tracing::error!(
            sent,
            "no more codes are sent today: APP_TEXTS_A_DAY is reached"
        );
        return Ok(());
    }
    let code = format!("{:06}", rand::random_range(0..1_000_000_u32));
    let mark = tx.context().keys.mark(&CODE, &format!("{id} {code}"));
    tx.execute(
        "UPDATE roka_accounts.text_code SET code = $2, account_id = $3, sent_at = $4, until = $5 WHERE id = $1",
        &[&id, &mark, &whose.id, &now, &(now + GOOD)],
    )
    .await?;
    let words: Arc<Words> = tx.shared()?;
    let wanted = whose.language.iter().chain(languages);
    let language = words.pick(wanted.map(String::as_str));
    let key = match waiting.purpose {
        Purpose::SignIn => "roka.text.sign_in_code",
        Purpose::Number => "roka.text.number_code",
    };
    let said = accounts.say(&words, language, key, Some(&code));
    texts.text(tx, &waiting.number, &tx.context().secret(&said)?)
}

/// A code somebody shows, found and held until the transaction is over.
struct Shown {
    account: Option<Id<Account>>,
    number: String,
    right: bool,
}

/// Looks at a code without using it; none where there is none to be shown any more.
async fn look(
    cx: &Context,
    tx: &Db,
    purpose: Purpose,
    id: Uuid,
    code: &str,
    now: Timestamp,
) -> Result<Option<Shown>> {
    let mut ask = Batch::default();
    // Whoever changes how he signs in meanwhile is waited for, before anything is held.
    ask.read(
        "a texted code",
        "SELECT pg_advisory_xact_lock_shared($1, hashtext((SELECT account_id::text FROM roka_accounts.text_code WHERE id = $2)))",
        vec![Box::new(ACCOUNT_LOCK), Box::new(id)],
    );
    ask.read(
        "a texted code",
        "SELECT account_id, number, code FROM roka_accounts.text_code WHERE id = $1 AND purpose = $2 AND until > $3 AND tries < $4 FOR UPDATE",
        vec![
            Box::new(id),
            Box::new(purpose.as_str()),
            Box::new(now),
            Box::new(MOST_TRIES),
        ],
    );
    let rows = tx.send(ask).await?.pop().map(Got::rows).unwrap_or_default();
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let kept: Option<Vec<u8>> = row.try_get(2)?;
    let marks = cx.keys.marks(&CODE, &format!("{id} {}", code.trim()));
    Ok(Some(Shown {
        account: row.try_get(0)?,
        number: row.try_get(1)?,
        right: kept.is_some_and(|kept| marks.contains(&kept)),
    }))
}

/// It was wrong: that counts.
async fn missed(tx: Db, id: Uuid) -> Result<()> {
    let mut last = Batch::default();
    last.change(
        "a texted code",
        None,
        "UPDATE roka_accounts.text_code SET tries = tries + 1 WHERE id = $1",
        vec![Box::new(id)],
    );
    tx.commit(last).await?;
    Ok(())
}

/// No code he asked for to sign in, or for his number, is good any more.
pub(crate) fn used(into: &mut Batch, account: Id<Account>, now: Timestamp) {
    into.change(
        "a texted code",
        None,
        "UPDATE roka_accounts.text_code SET until = $2 WHERE account_id = $1 AND until > $2",
        vec![Box::new(account), Box::new(now)],
    );
}

fn wrong() -> Refusal {
    Refusal::new(401, "code_wrong")
}

#[derive(Deserialize, Schema)]
#[schema(name = "TextLogin")]
pub(crate) struct Login {
    /// What asking for the code gave.
    id: Uuid,
    /// The code that was sent.
    #[check(length = 1..=20)]
    sent: String,
    /// Asked for with `code_required`: of the telephone's authenticator, or one that was written down.
    code: Option<String>,
    /// Signing in on a device, as he calls it: the answer has a token, and no cookie is set.
    #[check(length = 1..=100)]
    device: Option<String>,
}

/// Lets in whoever shows the code; who has a second factor shows it too. A wrong one of either counts, and is the same as one that is
/// used up, old, or was never sent.
pub(crate) async fn login(visit: Visit, Json(input): Json<Login>) -> Result<SignedIn> {
    let (cx, caller) = (visit.context(), visit.caller());
    let accounts: Arc<Accounts> = cx.shared()?;
    accounts.reach()?;
    let now = cx.now();
    let proves = cx.proves().await?;
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let shown = look(cx, &tx, Purpose::SignIn, input.id, &input.sent, now).await?;
    let who = Caller {
        account: shown.as_ref().and_then(|s| s.account),
        ..caller.clone()
    };
    let refused = async || {
        let mut event = Event::new("accounts.text_login", Outcome::Refused);
        event.codes = vec!["code_wrong".to_owned()];
        cx.record(&who, event).await;
        Err(wrong().into())
    };
    let Some(shown) = shown else {
        drop(tx);
        return refused().await;
    };
    let Some(account) = shown.account.filter(|_| shown.right) else {
        missed(tx, input.id).await?;
        return refused().await;
    };
    // The account may be shut since, or the number another's.
    let Some(admitted) = admit(&tx, account, By::Number(shown.number)).await? else {
        drop(tx);
        return refused().await;
    };
    let mut last = Batch::default();
    let both = match second(cx, &tx, account, input.code.as_deref(), now).await? {
        Second::None => false,
        Second::Used(used) => {
            last = used;
            true
        }
        // What was sent stays good until it is used with it.
        Second::Missing => return Err(Refusal::new(401, "code_required").into()),
        Second::Wrong => {
            missed(tx, input.id).await?;
            return refused().await;
        }
    };
    let opening = Opening::of(caller, input.device);
    let showed = Showed {
        second: both,
        himself: both,
    };
    sessions::begin(&mut last, &opening, admitted, now, showed);
    used(&mut last, account, now);
    Event::new("accounts.text_login", Outcome::Done).write(&mut last, &who, now, &proves);
    tx.commit(last).await?;
    Ok(opening.done())
}

/// Sends a code to the number that is to be his.
pub(crate) async fn change(tx: Tx, Json(input): Json<Number>) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let asked = accounts.ask_for(&tx, Purpose::Number, &input.number);
    asked.await.map(Json)
}

#[derive(Deserialize, Schema)]
#[schema(name = "NumberCode")]
pub(crate) struct Verify {
    /// What asking for the code gave.
    id: Uuid,
    /// The code that was sent.
    #[check(length = 1..=20)]
    sent: String,
}

#[derive(Record)]
struct Value {
    value: String,
}

#[derive(Record)]
struct Had {
    value: String,
    /// He has shown that it is his.
    verified: bool,
}

/// He reads what is sent there: from now on the number is his, and that of nobody else. His other sessions are over; he is told by
/// mail, and by a text to the number before.
pub(crate) async fn verify(visit: Visit, Json(input): Json<Verify>) -> Result<()> {
    let (cx, me) = (visit.context(), visit.caller().account()?);
    let accounts: Arc<Accounts> = cx.shared()?;
    accounts.reach()?;
    // Counted whatever comes after: what is refused leaves nothing else.
    let now = cx.now();
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let shown = look(cx, &tx, Purpose::Number, input.id, &input.sent, now).await?;
    let shown = shown.filter(|s| s.account == Some(me));
    let Some(shown) = shown else {
        return Err(roka_core::refuse("code_wrong"));
    };
    if !shown.right {
        missed(tx, input.id).await?;
        return Err(roka_core::refuse("code_wrong"));
    }
    let mut last = Batch::default();
    used(&mut last, me, now);
    tx.commit(last).await?;
    visit
        .transaction(|tx| {
            let number = shown.number.clone();
            async move { is_his(&tx, me, &number).await }
        })
        .await
}

async fn is_his(tx: &Tx, me: Id<Account>, number: &str) -> Result<()> {
    himself(tx).await?;
    let before = number_of(tx, me).await?;
    // Whoever had it reads no more what is sent there. He is not named to the one who has it now. One who was only given it by
    // somebody else never came in by it, and is not told.
    let other: Option<Uuid> = tx
        .scalar(
            "WITH gone AS (DELETE FROM roka_accounts.number WHERE value = $1 AND account_id <> $2 RETURNING account_id, since) SELECT (SELECT account_id FROM gone WHERE since IS NOT NULL)",
            &[&number, &me],
        )
        .await?;
    if let Some(other) = other.map(Id::<Account>::new) {
        let now = tx.now();
        tx.with_commit(|last| used(last, other, now));
        told(tx, other, What::NumberRemoved).await?;
    }
    let set = tx
        .execute(
            "INSERT INTO roka_accounts.number (account_id, value, since) SELECT id, $2, $3 FROM roka_accounts.account WHERE id = $1 AND state = 'active' ON CONFLICT (account_id) DO UPDATE SET value = $2, since = $3",
            &[&me, &number, &tx.now()],
        )
        .await?;
    check(set == 1, "account_shut")?;
    tx.about("account", me);
    told(tx, me, What::NumberAdded).await?;
    if let Some(before) = before.filter(|before| before.verified && before.value != number) {
        goodbye(tx, &before.value)?;
    }
    only_this_session(tx)
}

/// He signs in by it no more. His other sessions are over; he is told by mail, and by a text to it.
pub(crate) async fn remove(tx: Tx) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = himself(&tx).await?;
    let number = number_of(&tx, me).await?;
    let number = number.ok_or_else(|| Refusal::new(404, "no_number"))?;
    forget(&tx, me, &OF_THE_NUMBER).await?;
    accounts.gets_in(&tx, me).await?;
    tx.about("account", me);
    // It signed nobody in.
    if !number.verified {
        return Ok(());
    }
    told(&tx, me, What::NumberRemoved).await?;
    goodbye(&tx, &number.value)?;
    only_this_session(&tx)
}

/// Tells a number that it signs nobody in here any more; where texts are switched off, there is no way to.
pub(crate) fn goodbye(tx: &Tx, number: &str) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let Ok((_, texts)) = accounts.reach() else {
        return Ok(());
    };
    let words: Arc<Words> = tx.shared()?;
    let caller = tx.caller();
    let languages = caller.language.iter().chain(&caller.origin.languages);
    let language = words.pick(languages.map(String::as_str));
    let said = accounts.say(&words, language, "roka.text.number_gone", None);
    texts.text(tx, number, &tx.context().secret(&said)?)
}

async fn number_of(db: &roka_core::Reader, account: Id<Account>) -> Result<Option<Had>> {
    db.maybe(
            "SELECT value, since IS NOT NULL AS verified FROM roka_accounts.number WHERE account_id = $1",
            &[&account],
        )
        .await
}

/// The number of an account, for a way out for notices that sends texts: none where it has none, or is shut.
pub async fn number_of_account(cx: &Context, account: Id<Account>) -> Result<Option<String>> {
    let by = Caller::system("texts");
    let db = roka_core::Reader::begin(cx, by, roka_core::Action::new("texts")).await?;
    let found: Option<Value> = db
        .maybe(
            "SELECT n.value FROM roka_accounts.number n JOIN roka_accounts.account a ON a.id = n.account_id WHERE a.id = $1 AND a.state = 'active' AND n.since IS NOT NULL",
            &[&account],
        )
        .await?;
    Ok(found.map(|n| n.value))
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn a_number_is_kept_one_way() {
        for (typed, kept) in [
            ("+49 (151) 123-45.67", Some("+491511234567")),
            ("+491511234567", Some("+491511234567")),
            ("0151 1234567", None),
            ("0049151 1234567", None),
            ("+0151 1234567", None),
            ("+49 151 CALLME", None),
            ("+123456", None),
            ("+1234567890123456", None),
            ("", None),
        ] {
            assert_eq!(plain(typed).as_deref(), kept, "{typed}");
        }
    }
}
