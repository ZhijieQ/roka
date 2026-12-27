//! Links that are good once: to sign up, to get back in, to change an address. They go to the address they are about, and whoever
//! asks for one is told the same whether there is an account or not: also that one went there just now, which is counted by the
//! address alone.

use std::{sync::Arc, time::Duration};

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, CallersOf, Choice, Id, Reader, Record, Refusal, Result, ResultExt, Schema, Tx,
    Verified, check, refuse,
};
use roka_web::{Json, Output, Reply, Visit};
use serde::{Deserialize, Serialize};

use crate::{
    Accounts, Registration,
    beside::logins,
    factors::forget_every_way,
    message::{Message, What, told},
    normal, password,
    sessions::{self, By, Opening, Showed, admitted, digest, random},
    signing_in::{alone, himself, until_old},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum Purpose {
    Register,
    Invite,
    Recover,
    /// For an account somebody else has made, or whose password somebody else has taken away.
    Welcome,
    Email,
    /// To come in by it, without a password.
    SignIn,
}

impl Purpose {
    fn lasts(self, given: Given) -> SignedDuration {
        match self {
            // Whoever did not ask for it does not wait for it.
            Self::Email if given == Given::Person => SignedDuration::from_hours(7 * 24),
            Self::Register | Self::Recover | Self::Email => SignedDuration::from_hours(1),
            Self::Invite | Self::Welcome => SignedDuration::from_hours(7 * 24),
            Self::SignIn => SignedDuration::from_mins(15),
        }
    }
    /// The page of the system it leads to. What stands behind the `#` is sent to no server and stands in no log.
    fn page(self) -> &'static str {
        match self {
            Self::Register | Self::Invite => "/account/register",
            Self::Recover | Self::Welcome => "/account/recover",
            Self::Email => "/account/email",
            Self::SignIn => "/account/enter",
        }
    }
}

/// So many letters of one kind of asking ([`Given`]) an address gets in a day; and one a minute.
const MOST_LETTERS: i64 = 10;
/// So many are asked for from one place in an hour by who is not signed in.
const MOST_FROM: i64 = 50;
/// So many somebody has sent to addresses that are to be his, in an hour: whoever may sign up could write to strangers by it.
const MOST_OF_HIS: i64 = 5;

/// A link as it was found.
#[derive(Clone, Debug, Record)]
struct Link {
    id: Id<Link>,
    purpose: Purpose,
    address: Option<String>,
    account_id: Option<Id<Account>>,
    given_by: Option<Id<Account>>,
    opens_to: Vec<String>,
}

/// Who has a link made. The code takes back only what it made ([`uninvite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum Given {
    /// The code of the system, as part of what it does.
    System,
    /// Somebody who may give one to another: he invites, or manages accounts.
    Person,
    /// Somebody signed in, for his own account.
    Himself,
    /// Anybody, not signed in.
    Anyone,
}

impl Given {
    /// Those who are counted together for an address. Whoever only knows an address takes no letter away from those who may write to
    /// it, nor does somebody who says that it is to be his.
    fn share(self) -> Vec<String> {
        let all: &[Self] = match self {
            Self::System | Self::Person => &[Self::System, Self::Person],
            Self::Himself => &[Self::Himself],
            Self::Anyone => &[Self::Anyone],
        };
        all.iter().map(|one| one.as_str().to_owned()).collect()
    }
    /// What he gives is in the place of what was given before. What somebody asks for himself is not: he may hold the letter before
    /// in his hands, and whoever asked for this one may not have been he.
    fn takes_the_place(self) -> bool {
        matches!(self, Self::System | Self::Person)
    }
}

/// What became of a link that was asked for.
pub(crate) enum Made {
    Link(String),
    /// One that was given out before still opens: the code makes none beside it.
    Stands,
    /// One went to the address within the last minute.
    JustNow(Duration),
    /// The address got as many as it gets in a day.
    TooMany(Duration),
}

impl Made {
    /// Who asked is told where none was made, or he waits for a letter that does not come.
    pub(crate) fn or_too_soon(self) -> Result<Option<String>> {
        let (code, wait) = match self {
            Self::Link(link) => return Ok(Some(link)),
            Self::Stands => return Ok(None),
            Self::JustNow(wait) => ("letter_just_sent", wait),
            Self::TooMany(wait) => ("too_many_attempts", wait),
        };
        Err(Refusal::new(429, code).again_in(wait).into())
    }
}

impl Accounts {
    /// Makes a link. `opens` is false for one that only counts.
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
        let source = (given == Given::Anyone).then(|| tx.caller().origin.network());
        let whose = address.map(str::to_owned);
        let whose = whose.or_else(|| account.map(|a| a.to_string()));
        tx.one_at_a_time(&format!("links of {}", whose.unwrap_or_default()))
            .await?;
        let (minute, hour, day) = (
            SignedDuration::from_mins(1),
            SignedDuration::from_hours(1),
            SignedDuration::from_hours(24),
        );
        let lately: Lately = tx
            .one(
                "SELECT (SELECT max(at) FROM roka_accounts.link WHERE address = $1 AND given = ANY ($2) AND at > $3) AS last, (SELECT at FROM roka_accounts.link WHERE address = $1 AND given = ANY ($2) AND at > $4 ORDER BY at DESC OFFSET $5 LIMIT 1) AS fills, (SELECT at FROM roka_accounts.link WHERE source = $6 AND at > $7 ORDER BY at DESC OFFSET $8 LIMIT 1) AS there, (SELECT at FROM roka_accounts.link WHERE account_id = $9 AND given = 'himself' AND at > $7 ORDER BY at DESC OFFSET $10 LIMIT 1) AS his",
                &[
                    &address,
                    &given.share(),
                    &(now - minute),
                    &(now - day),
                    &(MOST_LETTERS - 1),
                    &source,
                    &(now - hour),
                    &(MOST_FROM - 1),
                    &account.filter(|_| given == Given::Himself),
                    &(MOST_OF_HIS - 1),
                ],
            )
            .await?;
        if let Some(at) = lately.there.max(lately.his) {
            return Ok(Made::TooMany(until_old(at, hour, now)));
        }
        let too_soon = match (lately.fills, lately.last) {
            (Some(at), _) => Some(Made::TooMany(until_old(at, day, now))),
            (None, Some(at)) => Some(Made::JustNow(until_old(at, minute, now))),
            (None, None) => None,
        };
        // What the code makes stands beside a person's: while a person's is live, the code makes none, and it never voids one. One of
        // its own that went just now is as good as another.
        if given == Given::System {
            let live: Option<String> = tx
                .scalar(
                    "SELECT min(given) FROM roka_accounts.link WHERE purpose = $1 AND (address = $2 OR account_id = $3) AND until > $4 AND given IN ('person', 'system')",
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
        if given.takes_the_place() {
            tx.execute(
                "UPDATE roka_accounts.link SET until = $4 WHERE purpose = $1 AND (address = $2 OR account_id = $3) AND until > $4",
                &[&purpose, &address, &account, &now],
            )
            .await?;
        }
        let secret = random();
        tx.execute(
            "INSERT INTO roka_accounts.link (id, purpose, digest, address, account_id, source, at, until, given, given_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &[
                &tx.new_id::<Link>(),
                &purpose,
                &opens.then(|| digest(&secret)),
                &address,
                &account,
                &source,
                &now,
                &(now + purpose.lasts(given)),
                &given,
                &tx.caller().account.filter(|_| given == Given::Person),
            ],
        )
        .await?;
        let url = &self.settings().public_url;
        Ok(Made::Link(format!("{url}{}#{secret}", purpose.page())))
    }
}

/// When letters went out lately: the last to the address, and of each limit that is full the one that has to grow old before there
/// is room again.
#[derive(Record)]
struct Lately {
    last: Option<Timestamp>,
    fills: Option<Timestamp>,
    there: Option<Timestamp>,
    his: Option<Timestamp>,
}

pub(crate) const VOID: &str = "link_void";

/// Refuses a link by which whoever gave it would get hold of what he has not: he gave it when the account held less, or he more. He
/// may still have it in his hands. One somebody asked for himself is not his whom it would let in, and is not asked about.
async fn reached_still(db: &Reader, link: &Link) -> Result<()> {
    let (Some(by), Some(account)) = (link.given_by, link.account_id) else {
        return Ok(());
    };
    let callers = db.shared::<CallersOf>()?;
    let still = callers
        .reaches_still(db, by, account, &link.opens_to)
        .await?;
    check(still, "link_outgrown")
}

/// Looks whether a link is good, without using it.
async fn look(visit: &Visit, secret: &str, purposes: &[Purpose]) -> Result<Link> {
    let found: Option<Link> = visit
        .reader()
        .await?
        .maybe(
            "SELECT id, purpose, address, account_id, given_by, opens_to FROM roka_accounts.link WHERE digest = $1 AND until > $2",
            &[&digest(secret), &visit.context().now()],
        )
        .await?;
    found
        .filter(|link| purposes.contains(&link.purpose))
        .ok_or_else(|| refuse(VOID))
}

/// Uses a link up, and with it every other of the same address and account: of two who come with one at once, one finds it void.
async fn use_up(tx: &Tx, secret: &str, purposes: &[Purpose]) -> Result<Link> {
    let found: Option<Link> = tx
        .maybe(
            "UPDATE roka_accounts.link SET until = $2 WHERE digest = $1 AND until > $2 RETURNING id, purpose, address, account_id, given_by, opens_to",
            &[&digest(secret), &tx.now()],
        )
        .await?;
    let link = found.filter(|link| purposes.contains(&link.purpose));
    let link = link.ok_or_else(|| refuse(VOID))?;
    tx.execute(
        "UPDATE roka_accounts.link SET until = $3 WHERE (address = $1 OR account_id = $2) AND until > $3",
        &[&link.address, &link.account_id, &tx.now()],
    )
    .await?;
    Ok(link)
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
#[schema(name = "AddressInput")]
pub(crate) struct Address {
    #[check(format = "email")]
    pub email: String,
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
        Given::Anyone,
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
        (true, _) => accounts.tell(tx, What::RegisteredAlready, address, None),
        (false, Purpose::Invite) => {
            let message = Message {
                on_behalf_of: on_behalf_of.map(str::to_owned),
                ..Message::new(tx, What::Invited, address, Some(&link))?
            };
            accounts.send(tx, message)
        }
        (false, _) => accounts.tell(tx, What::Register, address, Some(&link)),
    }
}

#[derive(Deserialize, Schema)]
#[schema(name = "PasswordByLink")]
pub(crate) struct Completed {
    /// What stands behind the `#` of the link.
    secret: String,
    /// The new one.
    password: String,
}

#[derive(Serialize, Schema)]
#[schema(name = "SignedUp")]
struct NewAccount {
    account_id: Id<Account>,
}

/// He has an account now, and is signed in to it in his browser.
pub(crate) struct SignedUp {
    account_id: Id<Account>,
    cookie: String,
}

impl Output for SignedUp {
    const STATUS: u16 = 201;
    fn schema() -> Option<serde_json::Value> {
        Some(NewAccount::schema())
    }
    fn reply(self) -> Result<Reply> {
        let account_id = self.account_id;
        Ok(Reply::json(201, &NewAccount { account_id })?.with_cookie(self.cookie))
    }
}

/// Makes the account of whoever has opened the link, with the password he sets now, and signs him in. Whoever asked for the link
/// has no part in it: he may have been somebody else.
pub(crate) async fn complete_registration(
    visit: Visit,
    Json(input): Json<Completed>,
) -> Result<SignedUp> {
    let purposes = [Purpose::Register, Purpose::Invite];
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let link = look(&visit, &input.secret, &purposes).await?;
    check(
        link.purpose != Purpose::Register || accounts.settings().registration == Registration::Open,
        VOID,
    )?;
    let address = link.address.ok_or_else(|| refuse(VOID))?;
    password::fit(&input.password, std::slice::from_ref(&address))?;
    let hash = password::cost(None).hash(input.password.clone()).await?;
    let opening = Opening::of(visit.caller(), None);
    let account = visit
        .transaction(|tx| {
            let (link, address, hash) = (&input.secret, address.clone(), &hash);
            let opening = &opening;
            async move {
                use_up(&tx, link, &[Purpose::Register, Purpose::Invite]).await?;
                check(!is_taken(&tx, &address).await?, VOID)?;
                let account = tx.new_id::<Account>();
                tx.execute(
                    "INSERT INTO roka_accounts.account (id, kind, state, password, created_at) VALUES ($1, 'person', 'active', $2, $3)",
                    &[&account, hash, &tx.now()],
                )
                .await?;
                tx.execute(
                    "INSERT INTO roka_accounts.login (value, kind, account_id, verified_at) VALUES ($1, 'email', $2, $3)",
                    &[&address, &account, &tx.now()],
                )
                .await?;
                tx.tell(Verified { account, address }).await?;
                tx.about("account", account);
                let who = admitted(&tx, account, By::New).await?;
                let who = who.ok_or_else(|| refuse(VOID))?;
                let showed = Showed {
                    second: false,
                    himself: true,
                };
                tx.with_commit(|last| sessions::begin(last, opening, who, tx.now(), showed));
                Ok(account)
            }
        })
        .await?;
    Ok(SignedUp {
        account_id: account,
        cookie: opening.cookie(),
    })
}

#[derive(Record)]
struct Whose {
    account_id: Id<Account>,
}

/// Sends a letter with a link to set a new password, if the address is one of an account.
pub(crate) async fn recover(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    to_whose_it_is(&tx, &input, Purpose::Recover, What::Recover).await
}

/// A letter with a link to the address of an account, where it is one; it counts as much where it is none.
pub(crate) async fn to_whose_it_is(
    tx: &Tx,
    input: &Address,
    purpose: Purpose,
    what: What,
) -> Result<()> {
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
            tx,
            purpose,
            Some(&address),
            account,
            account.is_some(),
            Given::Anyone,
        )
        .await?
        .or_too_soon()?;
    if let (Some(link), Some(account)) = (link, account) {
        tx.about("account", account);
        accounts.tell(tx, what, &address, Some(&link))?;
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
    password::fit(&input.password, &names_of(&visit, account).await?)?;
    let hash = password::cost(None).hash(input.password.clone()).await?;
    visit
        .transaction(|tx| {
            let (secret, hash) = (input.secret.clone(), hash.clone());
            async move {
                let link = use_up(&tx, &secret, &[Purpose::Recover, Purpose::Welcome]).await?;
                let first = !came_in_before(&tx, account).await?;
                set_password(&tx, account, &hash, None).await?;
                // Now that nobody gives the account anything until this is done.
                reached_still(&tx, &link).await?;
                if link.purpose == Purpose::Welcome {
                    forget_every_way(&tx, account).await?;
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
pub(crate) async fn came_in_before(tx: &Tx, account: Id<Account>) -> Result<bool> {
    let ways: Option<Whose> = tx
        .maybe(
            "SELECT a.id AS account_id FROM roka_accounts.account a WHERE a.id = $1 AND (a.password IS NOT NULL OR EXISTS (SELECT FROM roka_accounts.passkey WHERE account_id = a.id) OR EXISTS (SELECT FROM roka_accounts.identity WHERE account_id = a.id) OR EXISTS (SELECT FROM roka_accounts.number WHERE account_id = a.id AND since IS NOT NULL))",
            &[&account],
        )
        .await?;
    Ok(ways.is_some())
}

/// What somebody is known by who knows him, for a password that is not to be guessed: his logins and his telephone number.
pub(crate) async fn names_of(visit: &Visit, account: Id<Account>) -> Result<Vec<String>> {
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
            "UPDATE roka_accounts.account SET password = $2 WHERE id = $1 AND state = 'active' AND kind <> 'program'",
            &[&account, &hash],
        )
        .await?;
    check(set == 1, VOID)?;
    void(tx, account);
    tx.with_commit(|last| sessions::end(last, account, keep));
    Ok(())
}

/// What the code gave the account beside the link a person gave out is not weighed against that person when it is used.
pub(crate) async fn opens_to(tx: &Tx, account: Id<Account>, roles: &[&str]) -> Result<()> {
    tx.execute(
        "UPDATE roka_accounts.link SET opens_to = $3 WHERE account_id = $1 AND given = 'person' AND until > $2",
        &[&account, &tx.now(), &roles],
    )
    .await?;
    Ok(())
}

/// No link that was given out before now is good any more; one made after this in the same transaction is.
pub(crate) async fn void_now(tx: &Tx, account: Id<Account>) -> Result<()> {
    tx.execute(
        "UPDATE roka_accounts.link SET until = $2 WHERE account_id = $1 AND until > $2",
        &[&account, &tx.now()],
    )
    .await?;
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
    // Where the letter goes he gets back into the account.
    let account = himself(&tx).await?;
    let address = normal(&input.email);
    let taken = is_anothers(&tx, &address, account).await?;
    let link = accounts
        .link(
            &tx,
            Purpose::Email,
            Some(&address),
            Some(account),
            !taken,
            Given::Himself,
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
    accounts.tell(&tx, what, &address, (!taken).then_some(link.as_str()))
}

#[derive(Deserialize, Schema)]
#[schema(name = "LinkOpened")]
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

/// Whose account a link is for, before it is used: whoever has it may set the password or come in, so his login is no secret to him. One that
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
            Purpose::SignIn,
        ],
    )
    .await?;
    let db = visit.reader().await?;
    reached_still(&db, &link).await?;
    let logins = match (link.purpose, link.account_id) {
        (Purpose::Recover | Purpose::Welcome | Purpose::SignIn, Some(account)) => {
            let his = logins(&db, account).await?;
            his.username.into_iter().chain(his.email).collect()
        }
        // One not made yet, and an address that is to be his.
        (_, _) => link.address.into_iter().collect(),
    };
    Ok(Json(WhoseLink { logins }))
}

pub(crate) async fn complete_email(tx: Tx, Json(input): Json<Opened>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let link = use_up(&tx, &input.secret, &[Purpose::Email]).await?;
    let (Some(account), Some(address)) = (link.account_id, link.address.clone()) else {
        return Err(refuse(VOID));
    };
    alone(&tx, account).await?;
    // Whoever reads that address gets back into the account.
    reached_still(&tx, &link).await?;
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
    tx.about("account", account);
    if let Some(before) = before.filter(|b| b.verified_at.is_some()) {
        accounts.tell(&tx, What::EmailChanged, &before.value, None)?;
    }
    Ok(())
}
