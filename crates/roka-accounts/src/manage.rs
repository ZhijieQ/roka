//! What somebody does with his own account, and what those do who may manage all.

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use roka_core::{
    Account, Action, ByZone, Caller, CallersOf, Choice, Context, Cut, Id, PartAsked, Reader,
    Record, Refusal, Result, ResultExt, RowsOf, Schema, Tx, Verified, Zone, check,
};
use roka_guard::{Place, Purpose as For};
use roka_tasks::Enqueue;
use roka_web::{Created, Json, Path, Query, Visit};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    Accounts, Departure, Leaves, MANAGE_ACCOUNTS, Returns, beside,
    factors::{forget, forget_every_way},
    keys::Kind,
    links::{Purpose, names_of, set_password, void, void_now},
    message::{Message, What, told},
    normal, password, sessions,
    signing_in::{MARK, MOST_WRONG, WINDOW, alone, himself},
    texts::{MOST_CODES, OF_THE_NUMBER},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum State {
    Active,
    Disabled,
    Closed,
}

/// An account, as whoever manages accounts sees it.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct AccountSeen {
    id: Id<Account>,
    pub kind: Kind,
    pub state: State,
    pub username: Option<String>,
    pub email: Option<String>,
    pub email_verified: bool,
    /// His telephone number, where the system sends codes to one.
    pub number: Option<String>,
    /// He has shown that the number is his; before that it signs him in nowhere.
    pub number_verified: bool,
    has_password: bool,
    /// A passkey, or the code of his telephone.
    has_second_factor: bool,
    /// The code of his telephone.
    has_code: bool,
    /// He is tied to a login elsewhere.
    has_login_elsewhere: bool,
    /// The language he chose for what the program says to him; none: the one his requests ask for.
    language: Option<String>,
    /// Mail to his address comes back, and none is sent there.
    email_bounced: bool,
    /// After many wrong passwords or codes he has to wait before he may try again; who manages accounts can end that (`unlock`), and
    /// only he is told.
    #[serde(skip_serializing_if = "Option::is_none")]
    waits: Option<bool>,
    /// He came with the data a system for trying is filled with: nobody signs in as him, and who may sits in his seat.
    pub made_up: bool,
    created_at: Timestamp,
}

const SEEN: &str = "SELECT a.id, a.kind, a.state, (SELECT value FROM roka_accounts.login WHERE account_id = a.id AND kind = 'username') AS username, e.value AS email, e.verified_at IS NOT NULL AS email_verified, (SELECT value FROM roka_accounts.number WHERE account_id = a.id) AS number, EXISTS (SELECT FROM roka_accounts.number WHERE account_id = a.id AND since IS NOT NULL) AS number_verified, a.password IS NOT NULL AS has_password, (EXISTS (SELECT FROM roka_accounts.factor WHERE account_id = a.id AND since IS NOT NULL) OR EXISTS (SELECT FROM roka_accounts.passkey WHERE account_id = a.id)) AS has_second_factor, EXISTS (SELECT FROM roka_accounts.factor WHERE account_id = a.id AND since IS NOT NULL) AS has_code, EXISTS (SELECT FROM roka_accounts.identity WHERE account_id = a.id) AS has_login_elsewhere, a.language, e.bounced_at IS NOT NULL AS email_bounced, NULL::boolean AS waits, a.made_up, a.created_at FROM roka_accounts.account a LEFT JOIN roka_accounts.login e ON e.account_id = a.id AND e.kind = 'email'";

/// His own account, as he sees it.
#[derive(Serialize)]
pub(crate) struct Me {
    #[serde(flatten)]
    account: AccountSeen,
    sight: String,
}

impl Schema for Me {
    fn schema() -> serde_json::Value {
        let mut schema = AccountSeen::schema();
        schema["title"] = "Me".into();
        schema["properties"]["sight"] = json!({"type": "string", "description": "Another than before: what the caller may see has become another, and whatever he keeps of what he fetched is to be fetched anew. The same as in GET /api/changes, which tells of it."});
        if let Some(needed) = schema["required"].as_array_mut() {
            needed.push("sight".into());
        }
        schema
    }
}

pub(crate) async fn me(db: Reader) -> Result<Json<Me>> {
    let mut account: AccountSeen = db
        .one(&format!("{SEEN} WHERE a.id = $1"), &[&db.account()?])
        .await?;
    let accounts: Arc<Accounts> = db.shared()?;
    account.has_second_factor =
        account.has_code || (account.has_second_factor && accounts.by_passkey());
    let sight = db.caller().sight(db.context());
    Ok(Json(Me { account, sight }))
}

/// By which clock he is told moments.
#[derive(Serialize, Schema)]
pub(crate) struct HisZone {
    /// `Europe/Berlin`.
    time_zone: String,
    by: ByZone,
}

pub(crate) async fn zone(db: Reader) -> Result<Json<HisZone>> {
    let Zone { zone, by } = db.zone_here().await?;
    Ok(Json(HisZone {
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
        by,
    }))
}

#[derive(Deserialize, Schema)]
pub(crate) struct InZone {
    /// The one his browser is in: `Europe/Berlin`.
    #[check(length = 1..=64)]
    time_zone: String,
}

/// The zone letters and notices tell him moments in, where the system knows of no place he belongs to.
pub(crate) async fn in_zone(tx: Tx, Json(input): Json<InZone>) -> Result<()> {
    check(TimeZone::get(&input.time_zone).is_ok(), "zone_unknown")?;
    tx.execute(
        "UPDATE roka_accounts.account SET time_zone = $2 WHERE id = $1",
        &[&tx.account()?, &input.time_zone],
    )
    .await?;
    Ok(())
}

/// The zone the browser of an account last said it is in.
pub const ZONE_OF_BROWSER: &str = "SELECT time_zone FROM roka_accounts.account WHERE id = $1";

#[derive(Deserialize, Schema)]
#[schema(name = "LanguageInput")]
pub(crate) struct Language {
    /// One there are words in (`zh`, `en`); none: the one his requests ask for.
    #[check(length = 1..=35)]
    language: Option<String>,
}

/// The language the program speaks to him in: letters, notices.
pub(crate) async fn choose_language(tx: Tx, Json(input): Json<Language>) -> Result<()> {
    let words: Arc<roka_words::Words> = tx.shared()?;
    if let Some(language) = &input.language {
        check(
            roka_core::is_language(language) && words.knows(language),
            "language_unknown",
        )?;
    }
    tx.execute(
        "UPDATE roka_accounts.account SET language = $2 WHERE id = $1",
        &[&tx.account()?, &input.language],
    )
    .await?;
    Ok(())
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewPassword {
    password: String,
}

/// His other sessions are over, and he is told by mail.
pub(crate) async fn change_password(visit: Visit, Json(input): Json<NewPassword>) -> Result<()> {
    let account = visit.caller().account()?;
    password::fit(&input.password, &names_of(&visit, account).await?)?;
    let hash = &password::cost(None).hash(input.password).await?;
    visit
        .transaction(|tx| async move {
            himself(&tx).await?;
            set_password(&tx, account, hash, tx.caller().session.clone()).await?;
            tx.about("account", account);
            told(&tx, account, What::PasswordChanged).await
        })
        .await
}

/// Closes his own account for good: nobody signs in by it any more, and how he did is forgotten. What the system knows of him
/// besides it takes away itself ([`Leaves`]).
pub(crate) async fn close(tx: Tx) -> Result<()> {
    let account = himself(&tx).await?;
    closing(&tx, account).await
}

/// Closes an account for good: what the system knows of him goes, by whoever hears [`Leaves`] and after the commit.
pub(crate) async fn closing(tx: &Tx, account: Id<Account>) -> Result<()> {
    alone(tx, account).await?;
    check(
        beside::standing(tx, account).await?.is_some(),
        "account_unknown",
    )?;
    tx.deletes_for_good();
    tx.tell(Leaves {
        account,
        how: Departure::Closed,
    })
    .await?;
    // For good: whoever asks what he could do on some day after it is told nothing.
    shut_from_now(tx, account).await?;
    tx.execute(
        "UPDATE roka_accounts.account SET state = 'closed', password = NULL WHERE id = $1",
        &[&account],
    )
    .await?;
    let username: Option<String> = tx
        .scalar(
            "SELECT (SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'username')",
            &[&account],
        )
        .await?;
    if let Some(username) = username {
        let mark = tx.context().keys.mark(&RETIRED, &username);
        tx.execute(
            "INSERT INTO roka_accounts.retired (mark, at) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            &[&mark, &tx.now()],
        )
        .await?;
    }
    // Where his letters went goes with the links, and the links with him.
    for sql in [
        "DELETE FROM roka_accounts.login WHERE account_id = $1",
        "DELETE FROM roka_accounts.session WHERE account_id = $1",
        "DELETE FROM roka_accounts.link WHERE account_id = $1",
        "DELETE FROM roka_accounts.kept WHERE account_id = $1",
    ] {
        tx.execute(sql, &[&account]).await?;
    }
    forget_every_way(tx, account).await?;
    forget(tx, account, &OF_THE_NUMBER).await?;
    sessions::end(tx, account, None);
    // Where he came from and with what is no more in the audit, this too; what he did stays, by his number.
    tx.enqueue(Forget { account })?;
    tx.about("account", account);
    Ok(())
}

/// Usernames of closed accounts, marked.
const RETIRED: Place = Place {
    purpose: For::Field,
    table: "roka_accounts.retired",
    id: "mark",
    column: "mark",
    marked: true,
};

#[derive(Deserialize, Schema)]
pub(crate) struct WhichAccounts {
    /// Only these.
    id: Option<Vec<Id<Account>>>,
    /// Only those of people, or of programs.
    kind: Option<Kind>,
    /// How a username, an address or a telephone number begins.
    search: Option<String>,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    around: Option<String>,
}

/// The newest first.
pub(crate) async fn accounts(
    db: Reader,
    Query(which): Query<WhichAccounts>,
) -> Result<Json<Cut<AccountSeen>>> {
    db.require_everywhere(MANAGE_ACCOUNTS)?;
    let (ids, kind) = (which.id, which.kind);
    let begins = which.search.map(|begins| normal(&begins));
    let part = PartAsked {
        limit: which.limit,
        cursor: which.cursor,
        around: which.around,
    };
    let sql = format!(
        "{SEEN} WHERE ($1::text IS NULL OR a.id IN (SELECT account_id FROM roka_accounts.login WHERE starts_with(value, $1) UNION ALL SELECT account_id FROM roka_accounts.number WHERE starts_with(value, $1))) AND ($2::uuid[] IS NULL OR a.id = ANY($2)) AND ($3::text IS NULL OR a.kind = $3)",
    );
    let rows = RowsOf {
        list: &format!("accounts {begins:?} {ids:?} {kind:?}"),
        kind: "",
        of: None,
        sql: &sql,
        with: &[&begins, &ids, &kind],
    };
    let mut part = db
        .part_of(rows, &part, |one: &AccountSeen| one.id.uuid())
        .await?;
    who_waits(&db, &mut part.data).await?;
    Ok(Json(part))
}

/// One of them, as the list shows it.
pub(crate) async fn account(
    db: Reader,
    Path(account): Path<Id<Account>>,
) -> Result<Json<AccountSeen>> {
    db.require_everywhere(MANAGE_ACCOUNTS)?;
    let mut one = [db
        .one(&format!("{SEEN} WHERE a.id = $1"), &[&account])
        .await?];
    who_waits(&db, &mut one).await?;
    let [account] = one;
    Ok(Json(account))
}

/// Marks those who have to wait before they may try again: by the account, or by one of their logins, which is among the tries by its
/// mark alone.
async fn who_waits(db: &Reader, all: &mut [AccountSeen]) -> Result<()> {
    let keys = &db.context().keys;
    let marks_of = |a: &AccountSeen| -> Vec<Vec<u8>> {
        let logins = [&a.username, &a.email].into_iter().flatten();
        logins.flat_map(|login| keys.marks(&MARK, login)).collect()
    };
    let marks: Vec<Vec<u8>> = all.iter().flat_map(marks_of).collect();
    let numbers: Vec<&str> = all.iter().filter_map(|a| a.number.as_deref()).collect();
    let waiting: Vec<Vec<u8>> = db
        .scalar(
            "SELECT coalesce(array_agg(login), '{}') FROM (SELECT login FROM roka_accounts.attempt WHERE login = ANY ($1) AND at > $2 GROUP BY login HAVING count(*) >= $3) w",
            &[&marks, &(db.now() - WINDOW), &MOST_WRONG],
        )
        .await?;
    let accounts: Vec<Id<Account>> = all.iter().map(|a| a.id).collect();
    let tried: Vec<Id<Account>> = db
        .scalar(
            "SELECT coalesce(array_agg(account_id), '{}') FROM (SELECT account_id FROM roka_accounts.attempt WHERE account_id = ANY ($1) AND at > $2 GROUP BY account_id HAVING count(*) >= $3) w",
            &[&accounts, &(db.now() - WINDOW), &MOST_WRONG],
        )
        .await?;
    let texted: Vec<String> = db
        .scalar(
            "SELECT coalesce(array_agg(number), '{}') FROM (SELECT number FROM roka_accounts.text_code WHERE number = ANY ($1) AND at > $2 GROUP BY number HAVING count(*) >= $3) w",
            &[&numbers, &(db.now() - SignedDuration::from_hours(24)), &MOST_CODES],
        )
        .await?;
    let waits: Vec<bool> = all
        .iter()
        .map(|a| {
            tried.contains(&a.id)
                || marks_of(a).iter().any(|mark| waiting.contains(mark))
                || a.number.as_ref().is_some_and(|n| texted.contains(n))
        })
        .collect();
    for (account, waits) in all.iter_mut().zip(waits) {
        account.waits = Some(waits);
    }
    Ok(())
}

#[derive(Deserialize, Schema)]
pub struct NewAccount {
    pub kind: Kind,
    /// Without an @.
    #[check(length = 1..=100)]
    pub username: Option<String>,
    #[check(format = "email")]
    pub email: Option<String>,
    /// Of a guest, who gets no letter and no link: whoever adds him says it, and hands it to him. In a system for trying it may be said
    /// for a person too.
    pub password: Option<String>,
}

#[derive(Serialize, Schema)]
#[schema(name = "AccountAdded")]
pub(crate) struct Added {
    account: AccountSeen,
    /// Where he sets his password, to be given to him: shown this once. Left out where it went to his address, and for a program.
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
}

/// A username as it is kept, if it can be somebody's: one of an account that was closed is nobody's any more.
pub(crate) async fn username_of(tx: &Tx, username: &str) -> Result<String> {
    let username = normal(username);
    check(
        !username.is_empty() && !username.contains('@') && !username.contains(char::is_whitespace),
        "username_invalid",
    )
    .at_field("username")?;
    let marks = tx.context().keys.marks(&RETIRED, &username);
    let retired: bool = tx
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_accounts.retired WHERE mark = ANY ($1))",
            &[&marks],
        )
        .await?;
    check(!retired, "login_taken").at_field("username")?;
    Ok(username)
}

/// Puts an account there, without a password.
async fn insert(tx: &Tx, new: &NewAccount, verified: bool) -> Result<Id<Account>> {
    let account = tx.new_id::<Account>();
    let email = new.email.as_deref().map(normal);
    // Either will do, so it is said at both.
    check(new.username.is_some() || email.is_some(), "login_missing")
        .at_field("username")
        .at_field("email")?;
    tx.execute(
        "INSERT INTO roka_accounts.account (id, kind, state, created_at) VALUES ($1, $2, 'active', $3)",
        &[&account, &new.kind, &tx.now()],
    )
    .await?;
    if let Some(username) = &new.username {
        let username = username_of(tx, username).await?;
        tx.execute(
            "INSERT INTO roka_accounts.login (value, kind, account_id) VALUES ($1, 'username', $2)",
            &[&username, &account],
        )
        .await
        .if_exists("login_taken")
        .at_field("username")?;
    }
    if let Some(email) = email {
        tx.execute(
            "INSERT INTO roka_accounts.login (value, kind, account_id, verified_at) VALUES ($1, 'email', $2, $3)",
            &[&email, &account, &verified.then(|| tx.now())],
        )
        .await
        .if_exists("login_taken")
        .at_field("email")?;
        if verified {
            tx.tell(Verified {
                account,
                address: email,
            })
            .await?;
        }
    }
    Ok(account)
}

pub(crate) async fn add(tx: Tx, Json(input): Json<NewAccount>) -> Result<Created<Added>> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let (account, link) = adding(&tx, &input).await?;
    let Json(account) = standing(&tx, account).await?;
    Ok(Created(Added { account, link }))
}

/// Adds an account. That of a person has no password: he sets his by the link that goes to his address, or that is given back; in a
/// system for trying he may be handed one, as a guest is, who has a username and that password and nothing else he signs in by.
pub(crate) async fn adding(tx: &Tx, new: &NewAccount) -> Result<(Id<Account>, Option<String>)> {
    let guest = new.kind == Kind::Guest;
    check(!guest || new.username.is_some(), "login_missing").at_field("username")?;
    check(!guest || new.email.is_none(), "guest_by_username").at_field("email")?;
    let may_be_said = guest || new.kind == Kind::Person && tx.context().system.is_develop();
    let fits = match new.password {
        Some(_) => may_be_said,
        None => !guest,
    };
    check(fits, "password_of_guest").at_field("password")?;
    let account = insert(tx, new, false).await?;
    tx.about("account", account);
    let link = match new.kind {
        Kind::Program => None,
        _ if let Some(password) = &new.password => {
            hand_password(tx, account, password.clone()).await?;
            None
        }
        Kind::Guest => None,
        Kind::Person => {
            let username = new.username.as_deref().map(normal);
            welcome(tx, account, username, new.email.as_deref().map(normal)).await?
        }
    };
    Ok((account, link))
}

/// The password somebody is handed by whoever looks after his account. He is not made to choose another, and may at any time.
async fn hand_password(tx: &Tx, account: Id<Account>, password: String) -> Result<()> {
    let beside::Logins {
        username, email, ..
    } = beside::logins(tx, account).await?;
    let logins: Vec<String> = username.into_iter().chain(email).collect();
    password::fit(&password, &logins).at_field("password")?;
    let hash = password::cost(None).hash(password).await?;
    set_password(tx, account, &hash, None).await
}

#[derive(Deserialize, Schema)]
#[schema(name = "GivenPassword")]
pub(crate) struct GivenPassword {
    password: String,
}

/// Another password for a guest who does not know his any more, handed to him by whoever manages accounts, for no letter reaches him;
/// in a system for trying for a person too. Whoever is in by the one before is out.
pub(crate) async fn give_password(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<GivenPassword>,
) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let seen: AccountSeen = tx
        .maybe(&format!("{SEEN} WHERE a.id = $1"), &[&account])
        .await?
        .ok_or_else(Refusal::not_found)?;
    let person = seen.kind == Kind::Person && tx.context().system.is_develop();
    check(person || seen.kind == Kind::Guest, "not_a_guest")?;
    check(seen.state == State::Active && !seen.made_up, "account_shut")?;
    // Whoever knows it holds what the account holds: not more than who gives it.
    not_above(&tx, account).await?;
    hand_password(&tx, account, input.password).await?;
    tx.about("account", account);
    Ok(())
}

/// Lets somebody set his password by a link: it goes to his address, with what he signs in by, or, where he has none, is given back.
pub(crate) async fn welcome(
    tx: &Tx,
    account: Id<Account>,
    username: Option<String>,
    address: Option<String>,
) -> Result<Option<String>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let link = accounts
        .link(
            tx,
            Purpose::Welcome,
            address.as_deref(),
            Some(account),
            true,
            crate::links::Given::Person,
        )
        .await?
        .or_too_soon()?;
    let Some(link) = link else { return Ok(None) };
    match address {
        None => Ok(Some(link)),
        Some(address) => {
            let message = Message {
                login: username.or_else(|| Some(address.clone())),
                ..Message::new(tx, What::Welcome, &address, Some(&link))?
            };
            accounts.send(tx, message)?;
            Ok(None)
        }
    }
}

#[derive(Serialize, Schema)]
pub(crate) struct GivenLink {
    /// Shown this once; left out where it went to his address.
    link: Option<String>,
}

#[derive(Deserialize, Schema)]
pub(crate) struct GiveLink {
    /// To be handed to him by whoever gives it, for he does not get into his mailbox any more: the link is in the answer, and no letter
    /// goes there until he has shown anew that it is his. Otherwise it goes to his address, where he has one.
    in_hand: Option<bool>,
}

/// For who cannot get in any more, once it is sure that it is he: he sets a new password, and his second factor is gone.
pub(crate) async fn give_link(
    tx: Tx,
    Path(account): Path<Id<Account>>,
    Json(input): Json<GiveLink>,
) -> Result<Json<GivenLink>> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let seen: AccountSeen = tx
        .one(&format!("{SEEN} WHERE a.id = $1"), &[&account])
        .await?;
    check(
        seen.state == State::Active && seen.kind == Kind::Person && !seen.made_up,
        "account_shut",
    )?;
    // Whoever gets in by the link holds what the account holds: not more than who gives it.
    not_above(&tx, account).await?;
    tx.about("account", account);
    // Whoever reads his mail may have asked for a link before.
    void_now(&tx, account).await?;
    let in_hand = input.in_hand == Some(true);
    if in_hand {
        tx.execute(
            "UPDATE roka_accounts.login SET verified_at = NULL WHERE account_id = $1 AND kind = 'email'",
            &[&account],
        )
        .await?;
        tx.note("in_hand", true);
    }
    let address = seen.email.filter(|_| !in_hand);
    let link = welcome(&tx, account, seen.username, address).await?;
    Ok(Json(GivenLink { link }))
}

/// Written down before its state is another: one that is shut already stays shut since when it was.
async fn shut_from_now(tx: &Tx, account: Id<Account>) -> Result<()> {
    let sql = "INSERT INTO roka_accounts.shut (account_id, begun_at) SELECT id, $2 FROM roka_accounts.account WHERE id = $1 AND state = 'active' ON CONFLICT (account_id, begun_at) DO UPDATE SET ended_at = NULL";
    tx.execute(sql, &[&account, &tx.now()]).await?;
    Ok(())
}

/// Shuts somebody out at once, whatever he holds in his hands: whoever hears [`Leaves`] is asked first.
pub(crate) async fn shutting(tx: &Tx, account: Id<Account>) -> Result<()> {
    alone(tx, account).await?;
    tx.tell(Leaves {
        account,
        how: Departure::Disabled,
    })
    .await?;
    void(tx, account);
    sessions::end(tx, account, None);
    tx.with_commit(|last| sessions::unseen(last, account));
    shut_from_now(tx, account).await?;
    let changed = tx
        .execute(
            "UPDATE roka_accounts.account SET state = 'disabled' WHERE id = $1 AND state = 'active'",
            &[&account],
        )
        .await?;
    tx.about("account", account);
    if changed == 0 {
        // Shut already, or closed: either way nobody comes in by it.
        let there: bool = tx
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1)",
                &[&account],
            )
            .await?;
        if !there {
            return Err(Refusal::not_found().into());
        }
    }
    Ok(())
}

/// Who manages accounts does nothing to one that holds more than he does.
pub(crate) async fn not_above(tx: &Tx, account: Id<Account>) -> Result<()> {
    let callers = tx.shared::<CallersOf>()?;
    callers
        .no_more_than_caller(tx, account, MANAGE_ACCOUNTS)
        .await
}

/// Shuts somebody out at once, whatever he holds in his hands.
pub(crate) async fn disable(tx: Tx, Path(account): Path<Id<Account>>) -> Result<Json<AccountSeen>> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    not_above(&tx, account).await?;
    shutting(&tx, account).await?;
    standing(&tx, account).await
}

/// Lets somebody in again who was shut out.
pub(crate) async fn enable(tx: Tx, Path(account): Path<Id<Account>>) -> Result<Json<AccountSeen>> {
    letting_in(&tx, account).await?;
    standing(&tx, account).await
}

pub(crate) async fn letting_in(tx: &Tx, account: Id<Account>) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    not_above(tx, account).await?;
    alone(tx, account).await?;
    let let_in =
        "UPDATE roka_accounts.account SET state = 'active' WHERE id = $1 AND state = 'disabled'";
    if tx.execute(let_in, &[&account]).await? > 0 {
        tx.tell(Returns { account }).await?;
    }
    let sql = "UPDATE roka_accounts.shut SET ended_at = $2 WHERE account_id = $1 AND ended_at IS NULL AND EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active')";
    tx.execute(sql, &[&account, &tx.now()]).await?;
    tx.about("account", account);
    Ok(())
}

/// How an account stands now; one that is closed, or none, is not there.
pub(crate) async fn standing(tx: &Tx, account: Id<Account>) -> Result<Json<AccountSeen>> {
    let sql = format!("{SEEN} WHERE a.id = $1 AND a.state <> 'closed'");
    let mut one = [tx.one(&sql, &[&account]).await?];
    who_waits(tx, &mut one).await?;
    let [account] = one;
    Ok(Json(account))
}

/// Makes an account with a password out of the command line, for the first who is to run the system. `then` gives him his role, in
/// the same transaction.
pub async fn first_administrator(
    cx: &Context,
    login: &str,
    password: &str,
    then: impl for<'a> Fn(&'a Tx, Id<Account>) -> futures_util::future::BoxFuture<'a, Result<()>> + Sync,
) -> Result<Id<Account>> {
    let login = normal(login);
    password::fit(password, std::slice::from_ref(&login))?;
    let hash = password::cost(None).hash(password.to_owned()).await?;
    let (caller, action) = (
        Caller::system("command admin"),
        Action::new("accounts.first_administrator"),
    );
    cx.transaction(&caller, &action, |tx| {
        let (hash, then) = (hash.clone(), &then);
        let by_address = login.contains('@');
        let new = NewAccount {
            kind: Kind::Person,
            username: (!by_address).then(|| login.clone()),
            email: by_address.then(|| login.clone()),
            password: None,
        };
        async move {
            let account = insert(&tx, &new, true).await?;
            set_password(&tx, account, &hash, None).await?;
            tx.about("account", account);
            then(&tx, account).await?;
            Ok(account)
        }
    })
    .await
}

/// Where an account gets its mail, and the language it chose: none where it has no address that takes mail.
pub async fn address_of_account(
    db: &Reader,
    account: Id<Account>,
) -> Result<Option<(String, Option<String>)>> {
    let sql = "SELECT l.value AS address, a.language FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE a.id = $1 AND l.kind = 'email' AND l.verified_at IS NOT NULL AND l.bounced_at IS NULL AND a.state = 'active'";
    let found: Option<Addressed> = db.maybe(sql, &[&account]).await?;
    Ok(found.map(|f| (f.address, f.language)))
}

#[derive(Record)]
struct Addressed {
    address: String,
    language: Option<String>,
}

#[derive(Record)]
struct Whose {
    id: Id<Account>,
    language: Option<String>,
}

/// Whose an address is, and the language he chose.
pub async fn account_at(
    db: &Reader,
    address: &str,
) -> Result<Option<(Id<Account>, Option<String>)>> {
    let sql = "SELECT a.id, a.language FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE l.value = $1 AND l.kind = 'email'";
    let found: Option<Whose> = db.maybe(sql, &[&normal(address)]).await?;
    Ok(found.map(|w| (w.id, w.language)))
}

/// How often mail has to come back for good before none goes to the address any more, and within what time: once may be the other
/// side's mistake.
const BOUNCES: i32 = 2;
const WITHIN: SignedDuration = SignedDuration::from_hours(90 * 24);

/// Mail to this address came back for good. After the second time none goes there any more, until it is verified anew (the account
/// gives it again) or who manages accounts says it takes mail. Says whose it is where it stopped taking mail now: to tell him.
pub async fn bounced(tx: &Tx, address: &str) -> Result<Option<Id<Account>>> {
    tx.scalar(
        "WITH was AS (SELECT value, CASE WHEN bounce_at > $4 THEN bounces ELSE 0 END + 1 AS n FROM roka_accounts.login WHERE value = $1 AND kind = 'email' FOR UPDATE), b AS (UPDATE roka_accounts.login l SET bounces = was.n, bounce_at = $2, bounced_at = CASE WHEN l.bounced_at IS NULL AND was.n >= $3 THEN $2 ELSE l.bounced_at END FROM was WHERE l.value = was.value RETURNING account_id, bounced_at = $2 AS now) SELECT (SELECT account_id FROM b WHERE now)",
        &[&normal(address), &tx.now(), &BOUNCES, &(tx.now() - WITHIN)],
    )
    .await
}

/// Who manages accounts says the address takes mail again: the other side mended what made it come back.
pub(crate) async fn email_takes(tx: Tx, Path(account): Path<Id<Account>>) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let n = tx
        .execute(
            "UPDATE roka_accounts.login SET bounces = 0, bounced_at = NULL WHERE account_id = $1 AND kind = 'email'",
            &[&account],
        )
        .await?;
    check(n == 1, "no_email")?;
    tx.about("account", account);
    Ok(())
}

/// Takes out of the audit where somebody who closed his account came from: once that is committed, so that it is gone from the line
/// that says he did.
#[derive(serde::Serialize, Deserialize)]
pub(crate) struct Forget {
    account: Id<Account>,
}

impl roka_tasks::Task for Forget {
    const NAME: &'static str = "accounts.forget";

    async fn run(self, job: roka_tasks::Job) -> Result<()> {
        let account = self.account;
        // Some at once, each its own transaction: one who did much is not forgotten in one statement.
        let mut after: uuid::Uuid = job.so_far()?.unwrap_or_default();
        for step in 1.. {
            let next: Option<uuid::Uuid> = job
                .transaction(|tx| async move {
                    tx.nothing_moves().await?;
                    tx.scalar(
                        "SELECT last FROM roka_accounts.forget($1, $2, $3, 1000)",
                        &[&account, &tx.now(), &after],
                    )
                    .await
                })
                .await?;
            let Some(next) = next else { break };
            after = next;
            job.step(step, step + 1, &after).await?;
        }
        Ok(())
    }
}

/// Lets one try again who waits after many wrong passwords, or his number after many codes: anybody who types his login can make
/// him wait, and an administrator who knows it was not he ends the wait.
pub(crate) async fn unlock(tx: Tx, Path(account): Path<Id<Account>>) -> Result<()> {
    tx.require_everywhere(MANAGE_ACCOUNTS)?;
    let there = beside::standing(&tx, account).await?;
    there.ok_or_else(Refusal::not_found)?;
    not_above(&tx, account).await?;
    let his = beside::logins(&tx, account).await?;
    let mut marks = Vec::new();
    for login in [&his.username, &his.email].into_iter().flatten() {
        marks.extend(tx.context().keys.marks(&MARK, &normal(login)));
    }
    tx.execute(
        "DELETE FROM roka_accounts.attempt WHERE account_id = $1 OR login = ANY ($2)",
        &[&account, &marks],
    )
    .await?;
    tx.execute(
        "DELETE FROM roka_accounts.text_code WHERE number = (SELECT value FROM roka_accounts.number WHERE account_id = $1)",
        &[&account],
    )
    .await?;
    tx.about("account", account);
    Ok(())
}
