//! Links that are good once: to sign up, to get back in, to change an address. They go to the address they are about, and whoever
//! asks for one is told the same whether there is an account or not: also that one went there just now, which is counted by the
//! address alone.

use std::{sync::Arc, time::Duration};

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Choice, Id, Record, Refusal, Result, ResultExt, Schema, Tx, Verified, check, refuse,
};
use roka_web::{Json, Reply, Visit};
use serde::{Deserialize, Serialize};

use crate::{
    Accounts, Registration,
    elsewhere::OF_ELSEWHERE,
    factors::{OF_PASSKEYS, OF_THE_TELEPHONE, forget},
    message::{Message, What, told},
    normal, password,
    sessions::{self, digest, random},
    signing_in::alone,
    texts::OF_THE_NUMBER,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum Purpose {
    Register,
    Invite,
    Recover,
    /// For an account somebody else has made, or whose password somebody else has taken away.
    Welcome,
    Email,
}

impl Purpose {
    fn lasts(self) -> SignedDuration {
        match self {
            Self::Register | Self::Recover | Self::Email => SignedDuration::from_hours(1),
            Self::Invite | Self::Welcome => SignedDuration::from_hours(7 * 24),
        }
    }
    /// The page of the system it leads to. What stands behind the `#` is sent to no server and stands in no log.
    fn page(self) -> &'static str {
        match self {
            Self::Register | Self::Invite => "/account/register",
            Self::Recover | Self::Welcome => "/account/recover",
            Self::Email => "/account/email",
        }
    }
}

/// So many letters an address gets in a day, however often somebody asks; and one a minute.
const MOST_LETTERS: i64 = 10;
/// So many from one place in an hour.
const MOST_FROM: i64 = 50;

/// A link as it was found.
#[derive(Clone, Debug, Record)]
struct Link {
    id: Id<Link>,
    purpose: Purpose,
    address: Option<String>,
    account_id: Option<Id<Account>>,
}

/// Who made a link: the code of the system as part of what it does, or a person (himself, or one who invites by hand). The
/// code takes back only what it made ([`uninvite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Given {
    System,
    Person,
}

impl Given {
    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Person => "person",
        }
    }
}

/// What became of a link that was asked for.
pub(crate) enum Made {
    Link(String),
    /// One that was given out before still opens: the code makes none beside it.
    Stands,
    /// One went to the address within the last minute.
    JustNow,
    /// The address got as many as it gets in a day.
    TooMany,
}

impl Made {
    /// Who asked is told where none was made, or he waits for a letter that does not come.
    pub(crate) fn or_too_soon(self) -> Result<Option<String>> {
        let (code, wait) = match self {
            Self::Link(link) => return Ok(Some(link)),
            Self::Stands => return Ok(None),
            Self::JustNow => ("letter_just_sent", Duration::from_mins(1)),
            Self::TooMany => ("too_many_attempts", Duration::from_hours(24)),
        };
        Err(Refusal::new(429, code).again_in(wait).into())
    }
}

impl Accounts {
    /// Makes a link and voids those before it. `opens` is false for one that only counts.
    pub(crate) async fn link(
        &self,
        tx: &Tx,
        purpose: Purpose,
        address: Option<&str>,
        account: Option<Id<Account>>,
        opens: bool,
        given: Given,
    ) -> Result<Made> {
        let now = tx.now();
        let source = tx
            .caller()
            .account
            .is_none()
            .then(|| tx.caller().origin.network());
        let whose = address.map(str::to_owned);
        let whose = whose.or_else(|| account.map(|a| a.to_string()));
        tx.one_at_a_time(&format!("links of {}", whose.unwrap_or_default()))
            .await?;
        let lately: (i64, i64, i64) = {
            let all: Vec<Counted> = tx
                .all(
                    "SELECT (SELECT count(*) FROM roka_accounts.link WHERE address = $1 AND at > $2) AS minute, (SELECT count(*) FROM roka_accounts.link WHERE address = $1 AND at > $3) AS day, (SELECT count(*) FROM roka_accounts.link WHERE source = $4 AND at > $5) AS there",
                    &[
                        &address,
                        &(now - SignedDuration::from_mins(1)),
                        &(now - SignedDuration::from_hours(24)),
                        &source,
                        &(now - SignedDuration::from_hours(1)),
                    ],
                )
                .await?;
            all.first()
                .map_or((0, 0, 0), |c| (c.minute, c.day, c.there))
        };
        if lately.2 >= MOST_FROM {
            let wait = Duration::from_hours(1);
            return Err(Refusal::new(429, "too_many_attempts").again_in(wait).into());
        }
        let too_soon = match lately {
            _ if address.is_none() => None,
            (_, day, _) if day >= MOST_LETTERS => Some(Made::TooMany),
            (minute, ..) if minute > 0 => Some(Made::JustNow),
            _ => None,
        };
        // What the code makes stands beside a person's: while a person's is live, the code makes none, and it never voids one. One of
        // its own that went just now is as good as another.
        if given == Given::System {
            let live: Option<String> = tx
                .scalar(
                    "SELECT min(given) FROM roka_accounts.link WHERE purpose = $1 AND (address = $2 OR account_id = $3) AND until > $4",
                    &[&purpose, &address, &account, &now],
                )
                .await?;
            if live.is_some_and(|by| by == Given::Person.as_str() || too_soon.is_some()) {
                return Ok(Made::Stands);
            }
        }
        if let Some(too_soon) = too_soon {
            return Ok(too_soon);
        }
        let secret = random();
        tx.execute(
            "UPDATE roka_accounts.link SET until = $4 WHERE purpose = $1 AND (address = $2 OR account_id = $3) AND until > $4",
            &[&purpose, &address, &account, &now],
        )
        .await?;
        tx.execute(
            "INSERT INTO roka_accounts.link (id, purpose, digest, address, account_id, source, at, until, given) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &tx.new_id::<Link>(),
                &purpose,
                &opens.then(|| digest(&secret)),
                &address,
                &account,
                &source,
                &now,
                &(now + purpose.lasts()),
                &given.as_str(),
            ],
        )
        .await?;
        let url = self.settings().public_url.trim_end_matches('/');
        Ok(Made::Link(format!("{url}{}#{secret}", purpose.page())))
    }
}

#[derive(Record)]
struct Counted {
    minute: i64,
    day: i64,
    there: i64,
}

const VOID: &str = "link_void";

/// Looks whether a link is good, without using it.
async fn look(visit: &Visit, secret: &str, purposes: &[Purpose]) -> Result<Link> {
    let found: Option<Link> = visit
        .reader()
        .await?
        .maybe(
            "SELECT id, purpose, address, account_id FROM roka_accounts.link WHERE digest = $1 AND until > $2",
            &[&digest(secret), &visit.context().now()],
        )
        .await?;
    found
        .filter(|link| purposes.contains(&link.purpose))
        .ok_or_else(|| refuse(VOID))
}

/// Uses a link up: of two who come with it at once, one finds it void.
async fn use_up(tx: &Tx, secret: &str, purposes: &[Purpose]) -> Result<Link> {
    let found: Option<Link> = tx
        .maybe(
            "UPDATE roka_accounts.link SET until = $2 WHERE digest = $1 AND until > $2 RETURNING id, purpose, address, account_id",
            &[&digest(secret), &tx.now()],
        )
        .await?;
    found
        .filter(|link| purposes.contains(&link.purpose))
        .ok_or_else(|| refuse(VOID))
}

/// Whether it is the login of another than `account`: his own given again is his to verify anew (after it bounced).
async fn is_anothers(tx: &Tx, login: &str, account: Id<Account>) -> Result<bool> {
    tx.scalar(
        "SELECT EXISTS (SELECT FROM roka_accounts.login WHERE value = $1 AND account_id <> $2)",
        &[&login, &account],
    )
    .await
}

pub(crate) async fn is_taken(tx: &Tx, login: &str) -> Result<bool> {
    tx.scalar(
        "SELECT EXISTS (SELECT FROM roka_accounts.login WHERE value = $1)",
        &[&login],
    )
    .await
}

#[derive(Deserialize, Schema)]
pub(crate) struct Address {
    #[check(format = "email")]
    email: String,
}

/// Sends a letter with a link to set a password; no account is there before it was opened.
pub(crate) async fn register(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    if accounts.settings().registration != Registration::Open {
        return Err(Refusal::new(403, "registration_closed").into());
    }
    sign_up(
        &tx,
        &accounts,
        &normal(&input.email),
        Purpose::Register,
        Given::Person,
        None,
    )
    .await
}

pub(crate) async fn invite(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    tx.require_everywhere(crate::INVITE)?;
    invited(&tx, &input.email, Given::Person, None).await
}

/// Invites somebody to sign up, as part of what the system does (a club's new member, a tenant named in a lease): the letter with the link
/// goes with the commit. What is no address is refused (`email_invalid`), as the routes refuse it. An address that has an
/// account already is refused (`address_taken`): that tells whoever may call it that the address has an account, so the route
/// that calls it owns who may (a permission) and how often (a limit of its own, as the routes of sign-up have); the deployment
/// has to let invited people in (APP_REGISTRATION not closed). An address gets one letter a minute and ten a day: past that it is
/// refused (429 `letter_just_sent`, `too_many_attempts`), unless an invitation that went before still opens. `on_behalf_of` is whom he comes in for (the
/// supplier he works at), which the letter says: a stranger's address gets a letter it can make sense of.
pub async fn invite_to(tx: &Tx, address: &str, on_behalf_of: Option<&str>) -> Result<()> {
    invited(tx, address, Given::System, on_behalf_of).await
}

async fn invited(tx: &Tx, address: &str, given: Given, on_behalf_of: Option<&str>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    if accounts.settings().registration == Registration::Closed {
        return Err(Refusal::new(403, "registration_closed").into());
    }
    check(roka_core::Format::Email.fits(address), "email_invalid").at_field("email")?;
    let address = normal(address);
    check(!is_taken(tx, &address).await?, "address_taken").at_field("email")?;
    tx.note("address", address.clone());
    sign_up(
        tx,
        &accounts,
        &address,
        Purpose::Invite,
        given,
        on_behalf_of,
    )
    .await
}

/// Takes back an invitation the system sent ([`invite_to`]) not yet taken up (the member it was for left before he came): its
/// link opens nothing from the commit on. One a person sent by hand stays; one taken up already, or none, changes nothing; the
/// account made by it stays.
pub async fn uninvite(tx: &Tx, address: &str) -> Result<()> {
    let address = normal(address);
    tx.execute(
        "UPDATE roka_accounts.link SET until = $3 WHERE purpose = $1 AND address = $2 AND until > $3 AND given = 'system'",
        &[&Purpose::Invite, &address, &tx.now()],
    )
    .await?;
    tx.note("address", address);
    Ok(())
}

async fn sign_up(
    tx: &Tx,
    accounts: &Accounts,
    address: &str,
    purpose: Purpose,
    given: Given,
    on_behalf_of: Option<&str>,
) -> Result<()> {
    let taken = is_taken(tx, address).await?;
    let link = accounts
        .link(tx, purpose, Some(address), None, !taken, given)
        .await?
        .or_too_soon()?;
    let Some(link) = link else { return Ok(()) };
    match (taken, purpose) {
        (true, _) => accounts.tell(tx, What::RegisteredAlready, address, ""),
        (false, Purpose::Invite) => {
            let message = Message {
                on_behalf_of: on_behalf_of.map(str::to_owned),
                ..Message::new(tx, What::Invited, address, &link)
            };
            accounts.send(tx, message)
        }
        (false, _) => accounts.tell(tx, What::Register, address, &link),
    }
}

#[derive(Deserialize, Schema)]
pub(crate) struct Completed {
    /// What stands behind the `#` of the link.
    secret: String,
    /// The new one.
    password: String,
}

#[derive(Serialize, Schema)]
struct SignedUp {
    account_id: Id<Account>,
}

/// Makes the account of whoever has opened the link, with the password he sets now, and signs him in. Whoever asked for the link
/// has no part in it: he may have been somebody else.
pub(crate) async fn complete_registration(
    visit: Visit,
    Json(input): Json<Completed>,
) -> Result<Reply> {
    let purposes = [Purpose::Register, Purpose::Invite];
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let link = look(&visit, &input.secret, &purposes).await?;
    check(
        link.purpose != Purpose::Register || accounts.settings().registration == Registration::Open,
        VOID,
    )?;
    let address = link.address.ok_or_else(|| refuse(VOID))?;
    password::fit(&input.password, &[&address])?;
    let hash = password::cost(None).hash(input.password.clone()).await?;
    let secret = random();
    let account = visit
        .transaction(|tx| {
            let (link, address, hash, secret) = (input.secret.clone(), address.clone(), hash.clone(), secret.clone());
            async move {
                use_up(&tx, &link, &[Purpose::Register, Purpose::Invite]).await?;
                check(!is_taken(&tx, &address).await?, VOID)?;
                let account = tx.new_id::<Account>();
                tx.execute(
                    "INSERT INTO roka_accounts.account (id, kind, state, password, created_at) VALUES ($1, 'person', 'active', $2, $3)",
                    &[&account, &hash, &tx.now()],
                )
                .await?;
                tx.execute(
                    "INSERT INTO roka_accounts.login (value, kind, account_id, verified_at) VALUES ($1, 'email', $2, $3)",
                    &[&address, &account, &tx.now()],
                )
                .await?;
                tx.tell(Verified { account, address }).await?;
                tx.about("account", account);
                let opening = sessions::Opening::of(tx.caller(), None);
                tx.with_commit(|last| sessions::begin(last, &secret, account, tx.now(), false, &opening));
                Ok(account)
            }
        })
        .await?;
    let reply = Reply::json(
        201,
        &SignedUp {
            account_id: account,
        },
    )?;
    Ok(reply.with_cookie(sessions::cookie(Some(&secret))))
}

#[derive(Record)]
struct Whose {
    account_id: Id<Account>,
}

/// Sends a letter with a link to set a new password, if the address is one of an account.
pub(crate) async fn recover(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let address = normal(&input.email);
    let whose: Option<Whose> = tx
        .maybe(
            "SELECT a.id AS account_id FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE l.value = $1 AND l.kind = 'email' AND l.verified_at IS NOT NULL AND a.state = 'active'",
            &[&address],
        )
        .await?;
    let account = whose.map(|w| w.account_id);
    let link = accounts
        .link(
            &tx,
            Purpose::Recover,
            Some(&address),
            account,
            account.is_some(),
            Given::Person,
        )
        .await?
        .or_too_soon()?;
    if let (Some(link), Some(account)) = (link, account) {
        tx.about("account", account);
        accounts.tell(&tx, What::Recover, &address, &link)?;
    }
    Ok(())
}

/// Sets the password of whoever has opened the link. All his sessions are over, and he is told, but for the first one he sets. His second factor stays, for who
/// reads his mail is not yet he; but not where somebody who may manage accounts has given him the link: the code of his telephone,
/// its number and his passkeys are lost, and he sets up anew what is wanted.
pub(crate) async fn complete_recovery(visit: Visit, Json(input): Json<Completed>) -> Result<()> {
    let purposes = [Purpose::Recover, Purpose::Welcome];
    let account = look(&visit, &input.secret, &purposes).await?.account_id;
    let account = account.ok_or_else(|| refuse(VOID))?;
    let logins = logins(&visit, account).await?;
    let names: Vec<&str> = logins.iter().map(String::as_str).collect();
    password::fit(&input.password, &names)?;
    let hash = password::cost(None).hash(input.password.clone()).await?;
    visit
        .transaction(|tx| {
            let (secret, hash) = (input.secret.clone(), hash.clone());
            async move {
                let link = use_up(&tx, &secret, &[Purpose::Recover, Purpose::Welcome]).await?;
                let first = !came_in_before(&tx, account).await?;
                set_password(&tx, account, &hash, None).await?;
                if link.purpose == Purpose::Welcome {
                    forget(&tx, account, &OF_THE_TELEPHONE).await?;
                    forget(&tx, account, &OF_PASSKEYS).await?;
                    forget(&tx, account, &OF_ELSEWHERE).await?;
                    forget(&tx, account, &OF_THE_NUMBER).await?;
                }
                // Whoever comes by a letter reads what is sent there.
                let new = tx
                    .execute(
                        "UPDATE roka_accounts.login SET verified_at = $3 WHERE account_id = $1 AND value = $2 AND verified_at IS NULL",
                        &[&account, &link.address, &tx.now()],
                    )
                    .await?;
                if let Some(address) = link.address.filter(|_| new > 0) {
                    tx.tell(Verified { account, address }).await?;
                }
                tx.about("account", account);
                // One who could not come in till now has changed nothing: it would only alarm him.
                if first {
                    return Ok(());
                }
                told(&tx, account, What::PasswordChanged).await
            }
        })
        .await
}

/// Whether anybody could come in by this account: it has a password, a passkey, a login elsewhere or a telephone number.
async fn came_in_before(tx: &Tx, account: Id<Account>) -> Result<bool> {
    let ways: Option<Whose> = tx
        .maybe(
            "SELECT a.id AS account_id FROM roka_accounts.account a WHERE a.id = $1 AND (a.password IS NOT NULL OR EXISTS (SELECT FROM roka_accounts.passkey WHERE account_id = a.id) OR EXISTS (SELECT FROM roka_accounts.identity WHERE account_id = a.id) OR EXISTS (SELECT FROM roka_accounts.number WHERE account_id = a.id))",
            &[&account],
        )
        .await?;
    Ok(ways.is_some())
}

pub(crate) async fn logins(visit: &Visit, account: Id<Account>) -> Result<Vec<String>> {
    let sql = "SELECT coalesce(array_agg(value), '{}') FROM (SELECT value FROM roka_accounts.login WHERE account_id = $1 UNION ALL SELECT value FROM roka_accounts.number WHERE account_id = $1) l";
    visit.reader().await?.scalar(sql, &[&account]).await
}

/// Where somebody gets his mail, if he has shown that he does.
pub(crate) async fn address_of(tx: &Tx, account: Id<Account>) -> Result<Option<String>> {
    tx.scalar(
        "SELECT (SELECT value FROM roka_accounts.login WHERE account_id = $1 AND kind = 'email' AND verified_at IS NOT NULL)",
        &[&account],
    )
    .await
}

/// Another password: his sessions are over but for `keep`, and links to set one are void. 422 for an account that is shut.
pub(crate) async fn set_password(
    tx: &Tx,
    account: Id<Account>,
    hash: &str,
    keep: Option<Vec<u8>>,
) -> Result<()> {
    alone(tx, account).await?;
    let set = tx
        .execute(
            "UPDATE roka_accounts.account SET password = $2 WHERE id = $1 AND state = 'active' AND kind = 'person'",
            &[&account, &hash],
        )
        .await?;
    check(set == 1, VOID)?;
    void(tx, account);
    tx.with_commit(|last| sessions::end(last, account, keep));
    Ok(())
}

/// No link of his is good any more.
pub(crate) fn void(tx: &Tx, account: Id<Account>) {
    let now = tx.now();
    tx.with_commit(|last| {
        last.change(
            "links",
            None,
            "UPDATE roka_accounts.link SET until = $2 WHERE account_id = $1 AND until > $2",
            vec![Box::new(account), Box::new(now)],
        );
    });
}

/// Sends a letter to the new address; the account has it once the link was opened.
pub(crate) async fn change_email(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let (account, address) = (tx.account()?, normal(&input.email));
    let taken = is_anothers(&tx, &address, account).await?;
    let link = accounts
        .link(
            &tx,
            Purpose::Email,
            Some(&address),
            Some(account),
            !taken,
            Given::Person,
        )
        .await?
        .or_too_soon()?;
    let Some(link) = link else { return Ok(()) };
    // Told to the one whose address it is, not to the one who asks.
    let what = if taken {
        What::RegisteredAlready
    } else {
        What::ChangeEmail
    };
    accounts.tell(&tx, what, &address, if taken { "" } else { &link })
}

#[derive(Deserialize, Schema)]
pub(crate) struct Opened {
    /// What stands behind the `#` of the link.
    secret: String,
}

#[derive(Record)]
struct Before {
    value: String,
    verified_at: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
pub(crate) struct WhoseLink {
    /// What he signs in by: his name, his address.
    logins: Vec<String>,
}

/// Whose account a link is for, before it is used: whoever has it may set the password, so his login is no secret to him. One that
/// opens nothing any more is refused here, not once a password was thought up.
pub(crate) async fn whose(visit: Visit, Json(input): Json<Opened>) -> Result<Json<WhoseLink>> {
    let link = look(
        &visit,
        &input.secret,
        &[
            Purpose::Register,
            Purpose::Invite,
            Purpose::Recover,
            Purpose::Welcome,
            Purpose::Email,
        ],
    )
    .await?;
    let logins = match (link.purpose, link.account_id) {
        (Purpose::Recover | Purpose::Welcome, Some(account)) => logins(&visit, account).await?,
        // One not made yet, and an address that is to be his.
        (_, _) => link.address.into_iter().collect(),
    };
    Ok(Json(WhoseLink { logins }))
}

pub(crate) async fn complete_email(tx: Tx, Json(input): Json<Opened>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let link = use_up(&tx, &input.secret, &[Purpose::Email]).await?;
    let (Some(account), Some(address)) = (link.account_id, link.address) else {
        return Err(refuse(VOID));
    };
    alone(&tx, account).await?;
    let active: bool = tx
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active')",
            &[&account],
        )
        .await?;
    check(active && !is_anothers(&tx, &address, account).await?, VOID)?;
    let before: Option<Before> = tx
        .maybe(
            "DELETE FROM roka_accounts.login WHERE account_id = $1 AND kind = 'email' RETURNING value, verified_at",
            &[&account],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka_accounts.login (value, kind, account_id, verified_at) VALUES ($1, 'email', $2, $3)",
        &[&address, &account, &tx.now()],
    )
    .await?;
    tx.tell(Verified { account, address }).await?;
    // A link that went to the address before opens nothing any more.
    void(&tx, account);
    tx.about("account", account);
    if let Some(before) = before.filter(|b| b.verified_at.is_some()) {
        accounts.tell(&tx, What::EmailChanged, &before.value, "")?;
    }
    Ok(())
}
