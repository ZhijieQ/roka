//! Passkeys (WebAuthn): a key his device or his password manager holds, unlocked by his finger, face or PIN. It counts as a second
//! factor, shows anew that it is he, and signs him in without a password.

use std::sync::{Arc, Mutex, PoisonError};

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Caller, Context, Event, Id, Outcome, Reader, Record, Refusal, Result, Schema,
    Setting, SettingGroup, Tx, check, refuse,
};
use roka_web::{Created, Json, Path, Visit};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Accounts,
    factors::{may_add, only_this_session},
    message::{What, told, told_of},
    sessions::{self, Admitted, By, Opening, Showed, SignedIn, admitted},
    signing_in::himself,
    webauthn::{Answer, Key, Site, Wrong},
};

/// A passkey answers within so long: a minute more than the browser waits for it.
const ANSWERS_WITHIN: SignedDuration = SignedDuration::from_mins(6);

/// How many one account may have. All are named each time he shows anew that it is he, and a security key looks for its own among them
/// a few at a time; and what nobody needs, no one who got in should be able to leave behind in a heap. A telephone, a computer or two, a
/// keeper of passwords and two security keys are six.
pub const MOST: Setting<i64> = Setting::new(
    "accounts.most_passkeys",
    "Passkeys one account may have",
    || 10,
)
.least(1)
.most(100)
.for_all()
.in_group(SettingGroup::new("signing_in", "Signing in"));

/// Of one in doubt he is told once in so long, however often it is tried.
const TOLD_AGAIN_AFTER: SignedDuration = SignedDuration::from_hours(24);

fn site(accounts: &Accounts) -> Result<&Site> {
    accounts
        .passkeys
        .as_ref()
        .ok_or_else(|| Refusal::new(503, "passkeys_unavailable").into())
}

/// What a passkey was asked, held by whoever asked until it answers: sealed, so that nobody makes up another. Anybody may ask, and
/// nothing is kept of it here.
#[derive(Serialize, Deserialize)]
struct Ceremony {
    id: Uuid,
    account: Option<Id<Account>>,
    /// Where he is signed in, where he has to be: what was asked there is answered there.
    session: Option<Vec<u8>>,
    until: Timestamp,
    challenge: [u8; 32],
    /// What he calls the one he makes.
    name: String,
}

/// What it was asked for: the answer to one is none to another.
const REGISTER: &str = "passkey register";
const SIGN_IN: &str = "passkey sign in";
const CONFIRM: &str = "passkey confirm";

/// Asks it: `options` is what the browser is given, for this challenge.
fn asked(
    cx: &Context,
    what: &str,
    (caller, name): (Option<&Caller>, String),
    options: impl FnOnce(&[u8]) -> Value,
) -> Result<Json<Asked>> {
    let ceremony = Ceremony {
        id: Uuid::new_v4(),
        account: caller.and_then(|c| c.account),
        session: caller.and_then(|c| c.session.clone()),
        until: cx.now() + ANSWERS_WITHIN,
        challenge: rand::random(),
        name,
    };
    Ok(Json(Asked {
        options: options(&ceremony.challenge),
        ceremony: cx.keys.lend(what, &serde_json::to_vec(&ceremony)?)?,
    }))
}

/// What was asked, and that it is answered now: once.
async fn answered(tx: &Tx, what: &str, ceremony: &str) -> Result<Ceremony> {
    let not_asked = || refuse("passkey_not_asked");
    let held = tx.context().keys.back(what, ceremony);
    let held: Ceremony =
        serde_json::from_slice(&held.ok_or_else(not_asked)?).map_err(|_| not_asked())?;
    check(held.until > tx.now(), "passkey_not_asked")?;
    let first = tx
        .execute(
            "INSERT INTO roka_accounts.answered (id, until) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            &[&held.id, &held.until],
        )
        .await?;
    check(first == 1, "passkey_not_asked")?;
    Ok(held)
}

impl Ceremony {
    /// It was asked where this one is signed in, and nowhere else.
    fn of(&self, caller: &Caller) -> Result<()> {
        let here = self.account.is_some()
            && self.account == caller.account
            && self.session.is_some()
            && self.session == caller.session;
        check(here, "passkey_not_asked")
    }
}

/// Another one has room.
async fn room(tx: &Tx, have: usize) -> Result<()> {
    let most = usize::try_from(tx.setting(&MOST, None).await?)?;
    check(have < most, "too_many_passkeys")
}

#[derive(Record)]
struct Kept {
    id: Uuid,
    key_id: Vec<u8>,
    public: Vec<u8>,
    counter: i64,
    copies: bool,
    reached: Vec<String>,
}

impl Kept {
    fn key(self) -> Result<Key> {
        Ok(Key {
            id: self.key_id,
            public: self.public,
            counter: u32::try_from(self.counter)?,
            copies: self.copies,
            reached: self.reached,
        })
    }
}

async fn keys_of(tx: &Reader, account: Id<Account>) -> Result<Vec<Key>> {
    let all: Vec<Kept> = tx
        .all(
            "SELECT id, key_id, public, counter, copies, reached FROM roka_accounts.passkey WHERE account_id = $1 ORDER BY id",
            &[&account],
        )
        .await?;
    all.into_iter().map(Kept::key).collect()
}

#[derive(Serialize, Schema)]
#[schema(name = "PasskeyAsked")]
pub(crate) struct Asked {
    /// To give back with the answer, as it is; it says nothing to anybody.
    ceremony: String,
    /// For `navigator.credentials` in the page, as WebAuthn has it.
    options: Value,
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewPasskey {
    /// What he calls it: `laptop`.
    #[check(length = 1..=60)]
    name: String,
}

/// Asks his device to make a passkey; one he has already is not made twice.
pub(crate) async fn begin(tx: Tx, Json(input): Json<NewPasskey>) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = may_add(&tx).await?;
    let have = keys_of(&tx, me).await?;
    room(&tx, have.len()).await?;
    let login: String = tx
        .scalar("SELECT coalesce((SELECT value FROM roka_accounts.login WHERE account_id = $1 ORDER BY kind LIMIT 1), '')", &[&me])
        .await?;
    let site = site(&accounts)?;
    let him = (me.uuid(), login.as_str(), input.name.as_str());
    asked(
        tx.context(),
        REGISTER,
        (Some(tx.caller()), input.name.clone()),
        |challenge| site.asks_to_make(challenge, him, &have),
    )
}

#[derive(Deserialize, Schema)]
#[schema(name = "PasskeyAnswer")]
pub(crate) struct Answered {
    #[check(length = 1..=100_000)]
    ceremony: String,
    /// What `navigator.credentials` gave, as JSON.
    credential: Value,
    /// Signing in on a device, as he calls it: the answer has a token, and no cookie is set.
    #[check(length = 1..=100)]
    device: Option<String>,
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct PasskeySeen {
    id: Id<PasskeySeen>,
    name: String,
    created_at: jiff::Timestamp,
    used_at: Option<jiff::Timestamp>,
}

/// Keeps the passkey his device made. His other sessions are over, and he is told by mail.
pub(crate) async fn finish(tx: Tx, Json(input): Json<Answered>) -> Result<Created<PasskeySeen>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = may_add(&tx).await?;
    let asked = answered(&tx, REGISTER, &input.ceremony).await?;
    asked.of(tx.caller())?;
    room(&tx, keys_of(&tx, me).await?.len()).await?;
    let made = site(&accounts)?.made(&asked.challenge, input.credential);
    let key = made.map_err(|why| {
        tracing::info!(%why, "a passkey not taken");
        refuse("passkey_invalid")
    })?;
    let seen: Option<PasskeySeen> = tx
        .maybe(
            "INSERT INTO roka_accounts.passkey (id, account_id, name, key_id, public, counter, copies, reached, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (key_id) DO NOTHING RETURNING id, name, created_at, used_at",
            &[&tx.new_id::<PasskeySeen>(), &me, &asked.name, &key.id, &key.public, &i64::from(key.counter), &key.copies, &key.reached, &tx.now()],
        )
        .await?;
    let seen = seen.ok_or_else(|| refuse("passkey_there_already"))?;
    only_this_session(&tx)?;
    // He has shown it in this session.
    if let Some(session) = tx.caller().session.clone() {
        tx.execute(
            "UPDATE roka_accounts.session SET second = true WHERE digest = $1",
            &[&session],
        )
        .await?;
    }
    told(&tx, me, What::PasskeyAdded).await?;
    tx.about("account", me);
    Ok(Created(seen))
}

pub(crate) async fn list(db: Reader) -> Result<Json<Vec<PasskeySeen>>> {
    db.all("SELECT id, name, created_at, used_at FROM roka_accounts.passkey WHERE account_id = $1 ORDER BY id", &[&db.account()?])
        .await
        .map(Json)
}

/// He does without this one from now on. Where a second factor is wanted, not without the last he has. His other sessions are over,
/// and he is told by mail.
pub(crate) async fn remove(tx: Tx, Path(id): Path<Id<PasskeySeen>>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let me = himself(&tx).await?;
    let gone = tx
        .execute(
            "DELETE FROM roka_accounts.passkey WHERE id = $1 AND account_id = $2",
            &[&id, &me],
        )
        .await?;
    if gone == 0 {
        return Err(Refusal::not_found().into());
    }
    accounts.gets_in(&tx, me).await?;
    if accounts.settings().second_factor {
        crate::factors::one_left(&tx, me, true).await?;
    }
    only_this_session(&tx)?;
    told(&tx, me, What::PasskeyRemoved).await?;
    tx.about("account", me);
    Ok(())
}

/// Asks any passkey of this site to sign: he chooses which on his device, and so who he is.
pub(crate) async fn sign_in_begin(visit: Visit) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let site = site(&accounts)?;
    let nobody = (None, String::new());
    asked(visit.context(), SIGN_IN, nobody, |challenge| {
        site.asks_to_sign(challenge, &[])
    })
}

fn wrong() -> roka_core::Error {
    Refusal::new(401, "login_failed").into()
}

/// Whom an answer is by.
enum Found {
    /// There is no such passkey, or it is not of this account: nothing is written down of it, or anybody could have it written.
    None,
    /// It is his, and his account is shut.
    Shut(Uuid),
    His(Admitted, Uuid, Key),
}

/// The passkey this answer is by, held until the transaction is over, and that he may come in by it.
async fn by_key(tx: &Tx, account: Id<Account>, key_id: &[u8]) -> Result<Found> {
    let id: Option<Uuid> = tx
        .scalar(
            "SELECT (SELECT id FROM roka_accounts.passkey WHERE key_id = $1 AND account_id = $2)",
            &[&key_id, &account],
        )
        .await?;
    let Some(id) = id else {
        return Ok(Found::None);
    };
    let Some(who) = admitted(tx, account, By::Passkey(id)).await? else {
        return Ok(Found::Shut(id));
    };
    // Two answers by one key go one after the other: its counter only goes up.
    let kept: Kept = tx
        .one(
            "SELECT id, key_id, public, counter, copies, reached FROM roka_accounts.passkey WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?;
    Ok(Found::His(who, id, kept.key()?))
}

/// A try by a passkey that is there and that came to nothing: which it was, and why. The transaction it was made in leaves nothing, so
/// it is written down after it.
#[derive(Default)]
struct Failed(Mutex<Option<(Uuid, &'static str)>>);

impl Failed {
    fn at(&self, passkey: Uuid, why: &'static str) -> roka_core::Error {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((passkey, why));
        wrong()
    }

    /// Writes down that it was tried for his account, as a wrong password is. One that signed as only it can, and is not to be trusted
    /// all the same, he is told of himself.
    async fn written(self, visit: &Visit, action: &str, account: Id<Account>) {
        let failed = self.0.into_inner().unwrap_or_else(PoisonError::into_inner);
        let Some((passkey, why)) = failed else {
            return;
        };
        let cx = visit.context();
        let who = Caller {
            account: Some(account),
            ..visit.caller().clone()
        };
        let mut event = Event::new(action, Outcome::Refused);
        event.codes = vec!["login_failed".to_owned()];
        if why != "login_failed" {
            event.codes.push(why.to_owned());
        }
        event.detail = Some(json!({"passkey": passkey}));
        cx.record(&who, event).await;
        let what = match why {
            "passkey_copied" => What::PasskeyCopied,
            "passkey_changed" => What::PasskeyChanged,
            _ => return,
        };
        let system = Caller::system("a passkey in doubt");
        let action = Action::new("accounts.passkey_doubted");
        let told = cx.transaction(&system, &action, |tx| async move {
            doubted(&tx, account, passkey, what).await
        });
        if let Err(error) = told.await {
            tracing::error!(%error, %passkey, "he is not told that a passkey of his is in doubt");
        }
    }
}

async fn doubted(tx: &Tx, account: Id<Account>, passkey: Uuid, what: What) -> Result<()> {
    let name: Option<Called> = tx
        .maybe(
            "UPDATE roka_accounts.passkey SET doubted_at = $2 WHERE id = $1 AND (doubted_at IS NULL OR doubted_at <= $3) RETURNING name",
            &[&passkey, &tx.now(), &(tx.now() - TOLD_AGAIN_AFTER)],
        )
        .await?;
    if let Some(Called { name }) = name {
        told_of(tx, account, what, Some(name)).await?;
    }
    Ok(())
}

#[derive(Record)]
struct Called {
    name: String,
}

/// That it signed for this site what was asked of it now.
async fn signed(
    tx: &Tx,
    (site, asked): (&Site, &Ceremony),
    (id, key): (Uuid, &Key),
    answer: &Answer,
    failed: &Failed,
) -> Result<()> {
    let counter = site.signed(&asked.challenge, key, answer).map_err(|why| {
        let code = match &why {
            Wrong::Copied => "passkey_copied",
            Wrong::Changed => "passkey_changed",
            Wrong::Form
            | Wrong::Challenge
            | Wrong::Origin
            | Wrong::Unverified
            | Wrong::Key
            | Wrong::Signature => "login_failed",
        };
        tracing::info!(%why, passkey = %id, "a passkey that does not sign for this");
        failed.at(id, code)
    })?;
    tx.execute(
        "UPDATE roka_accounts.passkey SET counter = $2, used_at = $3 WHERE id = $1",
        &[&id, &i64::from(counter), &tx.now()],
    )
    .await?;
    Ok(())
}

fn not(why: Wrong) -> roka_core::Error {
    tracing::info!(%why, "what a passkey never answers");
    wrong()
}

/// Signs him in by the passkey he chose: it is a second factor as well.
pub(crate) async fn sign_in_finish(visit: Visit, Json(input): Json<Answered>) -> Result<SignedIn> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let site = site(&accounts)?;
    let answer = Answer::read(input.credential).map_err(not)?;
    let account = Id::<Account>::new(answer.account.ok_or_else(wrong)?);
    let (answer, ceremony) = (&answer, &input.ceremony);
    let opening = Opening::of(visit.caller(), input.device);
    let failed = Failed::default();
    let done = visit
        .transaction_as("accounts.passkey_login", |tx| {
            let (opening, failed) = (&opening, &failed);
            async move {
                let asked = answered(&tx, SIGN_IN, ceremony).await?;
                let (who, id, key) = match by_key(&tx, account, &answer.key).await? {
                    Found::None => return Err(wrong()),
                    Found::Shut(id) => return Err(failed.at(id, "account_shut")),
                    Found::His(who, id, key) => (who, id, key),
                };
                signed(&tx, (site, &asked), (id, &key), answer, failed).await?;
                let showed = Showed {
                    second: true,
                    himself: true,
                };
                tx.with_commit(|last| sessions::begin(last, opening, who, tx.now(), showed));
                tx.about("account", account);
                Ok(())
            }
        })
        .await;
    if done.is_err() {
        failed
            .written(&visit, "accounts.passkey_login", account)
            .await;
    }
    done?;
    Ok(opening.done())
}

/// Asks his passkeys to show anew that it is he: those he has, whether or not his device can tell which they are.
pub(crate) async fn confirm_begin(visit: Visit) -> Result<Json<Asked>> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    visit.caller().is_here_himself()?;
    let me = visit.caller().account()?;
    let keys = keys_of(&visit.reader().await?, me).await?;
    check(!keys.is_empty(), "no_passkey")?;
    let site = site(&accounts)?;
    asked(
        visit.context(),
        CONFIRM,
        (Some(visit.caller()), String::new()),
        |challenge| site.asks_to_sign(challenge, &keys),
    )
}

/// He has shown anew that it is he, by a passkey of his own: also the second factor of this session, which goes on under a new number.
pub(crate) async fn confirm_finish(visit: Visit, Json(input): Json<Answered>) -> Result<SignedIn> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let site = site(&accounts)?;
    let caller = visit.caller();
    caller.is_here_himself()?;
    let me = caller.account()?;
    let session = caller.session.as_deref();
    let session = session.ok_or_else(Refusal::not_signed_in)?;
    let secret = sessions::random();
    let answer = Answer::read(input.credential).map_err(not)?;
    let failed = Failed::default();
    let (answer, ceremony, new, fails) = (&answer, &input.ceremony, &secret, &failed);
    let done = visit
        .transaction(|tx| async move {
            let asked = answered(&tx, CONFIRM, ceremony).await?;
            asked.of(tx.caller())?;
            // One that is another's, or gone meanwhile.
            let his = answer.account.is_none_or(|whose| whose == me.uuid());
            let found = by_key(&tx, me, &answer.key).await?;
            let (Found::His(_, id, key), true) = (found, his) else {
                return Err(Refusal::new(403, "somebody_else").into());
            };
            signed(&tx, (site, &asked), (id, &key), answer, fails).await?;
            tx.with_commit(|last| sessions::renew(last, session, new, me, tx.now(), true));
            Ok(())
        })
        .await;
    if done.is_err() {
        failed.written(&visit, visit.action(), me).await;
    }
    done?;
    Ok(SignedIn::renewed(caller, secret))
}
