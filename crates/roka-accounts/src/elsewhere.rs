//! Signing in where somebody else knows who he is: the one login of a company, or one open to everybody such as Google's. There may
//! be several, each by its own name. The first time he is found by his address here, or given an account where everybody may sign up,
//! or he ties himself from his account; from then on only his number there counts.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::ensure;
use axum::{
    Router,
    extract::{Path, Query},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::future::{BoxFuture, join_all};
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Id, Reader, Record, Refusal, Result, ResultExt, Schema, Tx, Verified, check,
};
use roka_web::{Json, Visit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Url, form_urlencoded};

use crate::{
    Accounts, Registration, What, factors,
    message::told,
    normal,
    sessions::{self, By, Opening, Showed, admitted},
    signing_in::himself,
};

const AWAY: &str = "__Host-away";
const AWAY_FOR: SignedDuration = SignedDuration::from_mins(10);
const TIE: &str = "tie";
const TIE_WITHIN: SignedDuration = SignedDuration::from_mins(1);

/// Somebody else who knows who people are: where to send one, and who he is who comes back. What it is asked and answers is its own
/// affair; whose account that is here, and his session, are Roka's.
pub trait Vouches: Send + Sync {
    /// What people are tied to: always the same of the same one, and of no other.
    fn issuer(&self) -> &str;
    /// It can have somebody show once more that it is he, though he is signed in there.
    fn shows_anew(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }
    /// Where to send him, and what to keep until he is back.
    fn way<'a>(&'a self, going: &'a Going) -> BoxFuture<'a, anyhow::Result<(Url, Value)>>;
    /// Who he is who came back with this in the address. An error says what did not fit: he need not know, the log does.
    fn who<'a>(
        &'a self,
        kept: Value,
        answer: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, anyhow::Result<Who>>;
}

/// How he goes there.
#[derive(Clone, Debug)]
pub struct Going {
    /// The address of ours he is to be sent back to.
    pub back: String,
    /// To be in the address he comes back to, as `state`: that is looked at here.
    pub state: String,
    /// He is to show once more that it is he.
    pub anew: bool,
}

/// Who he is, as he who vouches for him says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    /// His number there, never given to another.
    pub subject: String,
    /// What he is called there, for his login here; may be empty where it says nothing of it.
    pub login: String,
    /// It has seen to it that the login is his.
    pub verified: bool,
}

/// One who vouches for people here, and what is believed of him.
#[derive(Clone)]
pub struct Elsewhere {
    /// In addresses and settings: `google`.
    pub name: String,
    /// On the button.
    pub title: String,
    /// The address it has seen to is taken for the account here that has it; otherwise he ties himself from his account.
    pub trusts_address: bool,
    /// Somebody it knows and this system does not gets an account here where anyone may sign up and its address is trusted.
    pub newcomers: bool,
    pub by: Arc<dyn Vouches>,
}

/// What it may be called: `google`, `firm2`.
pub fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Each by its own name, and none twice: who comes from one is not to be taken for who comes from another.
pub(crate) fn apart(all: &[Elsewhere]) -> anyhow::Result<()> {
    for (i, one) in all.iter().enumerate() {
        ensure!(
            is_name(&one.name),
            "a login elsewhere is called {:?}: small letters and digits, a letter first",
            one.name
        );
        for other in &all[..i] {
            ensure!(
                other.name != one.name,
                "two logins elsewhere are called {}",
                one.name
            );
            ensure!(
                other.by.issuer() != one.by.issuer(),
                "the logins {} and {} are the same one: {}",
                other.name,
                one.name,
                one.by.issuer()
            );
        }
    }
    Ok(())
}

#[cfg(feature = "oidc")]
impl Vouches for roka_oidc::Oidc {
    fn issuer(&self) -> &str {
        Self::issuer(self)
    }
    fn shows_anew(&self) -> BoxFuture<'_, bool> {
        Box::pin(Self::shows_anew(self))
    }
    fn way<'a>(&'a self, going: &'a Going) -> BoxFuture<'a, anyhow::Result<(Url, Value)>> {
        Box::pin(async move {
            let (to, asked) = Self::way(self, &going.back, &going.state, going.anew).await?;
            Ok((to, serde_json::to_value(asked)?))
        })
    }
    fn who<'a>(
        &'a self,
        kept: Value,
        answer: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, anyhow::Result<Who>> {
        Box::pin(async move {
            let code = answer.get("code").map_or("", String::as_str);
            let who = Self::who(self, &serde_json::from_value(kept)?, code).await?;
            Ok(Who {
                subject: who.subject,
                login: who.login,
                verified: who.verified,
            })
        })
    }
}

/// What he goes there for. He says so before he goes: that he came back signed in here says nothing of what he wanted.
#[derive(Serialize, Deserialize)]
enum For {
    SignIn,
    /// To be tied to this account, which he was signed in to and confirmed.
    Tie(Id<Account>),
    /// To show once more that it is he.
    Anew,
}

/// What is kept in his browser while he is away: sealed, so that nobody makes up another.
#[derive(Serialize, Deserialize)]
struct Away {
    /// Who vouches: the answer of one is none of another's.
    by: String,
    state: String,
    kept: Value,
    /// Where he wanted to go, on this site.
    next: String,
    since: Timestamp,
    purpose: For,
}

/// The ties of an account: with these gone nobody elsewhere lets him in.
pub(crate) const OF_ELSEWHERE: [&str; 1] =
    ["DELETE FROM roka_accounts.identity WHERE account_id = $1"];

/// The two addresses: there and back.
pub(crate) fn router() -> Router {
    Router::new()
        .route("/api/auth/with/{name}/start", get(start))
        .route("/api/auth/with/{name}/callback", get(back))
}

/// For the description of the interface: where a browser goes, not what a page asks for.
pub(crate) fn described(start: bool) -> serde_json::Value {
    let asked = |name: &str, about: &str| serde_json::json!({"name": name, "in": "query", "required": false, "schema": {"type": "string"}, "description": about});
    let mut parameters = vec![
        serde_json::json!({"name": "name", "in": "path", "required": true, "schema": {"type": "string"}, "description": "Who vouches for him: GET /api/auth/ways names them."}),
    ];
    let (id, about) = if start {
        parameters.extend([
            asked("next", "Where he goes once he is back: an address here."),
            asked(
                "anew",
                "1: he is signed in, and shows there once more that it is he.",
            ),
            asked(
                "tie",
                "What POST /api/me/logins/{name} gave: he is tied to it.",
            ),
        ]);
        (
            "accounts.elsewhere_start",
            "Sends a browser to sign in elsewhere.",
        )
    } else {
        (
            "accounts.elsewhere_back",
            "Where that one sends the browser back to.",
        )
    };
    serde_json::json!({
        "operationId": id, "description": about, "tags": ["accounts"], "parameters": parameters,
        "responses": {"303": {"description": "To the next page; where it came to nothing with ?elsewhere=, which says why."}},
    })
}

#[derive(Serialize, Schema)]
#[schema(name = "LoginWay")]
pub(crate) struct Way {
    name: String,
    title: String,
}

/// The ways to come in, for the page where one does.
#[derive(Serialize, Schema)]
#[schema(name = "LoginWays")]
pub(crate) struct Ways {
    passkeys: bool,
    elsewhere: Vec<Way>,
    /// Anybody may sign up by himself.
    register: bool,
    /// Who forgot his password gets a link by himself.
    recover: bool,
    /// Who has given his telephone number gets a code there to sign in by.
    text: bool,
    /// Who has shown an address to be his gets a link there to sign in by.
    mail: bool,
    /// Who is signed in gives out keys for scripts of his own.
    own_keys: bool,
}

pub(crate) async fn ways(db: Reader) -> Result<Json<Ways>> {
    let accounts: Arc<Accounts> = db.shared()?;
    #[cfg(feature = "passkeys")]
    let passkeys = accounts.passkeys.is_some();
    #[cfg(not(feature = "passkeys"))]
    let passkeys = false;
    let elsewhere = accounts.elsewhere.iter().map(|one| Way {
        name: one.name.clone(),
        title: one.title.clone(),
    });
    Ok(Json(Ways {
        passkeys,
        elsewhere: elsewhere.collect(),
        register: accounts.settings.registration == Registration::Open,
        recover: accounts.deliver.is_some(),
        text: accounts.texts.is_some(),
        mail: accounts.settings.mail_sign_in,
        own_keys: accounts.settings.own_keys,
    }))
}

/// One he can come in by, and since when he can.
#[derive(Serialize, Schema)]
#[schema(name = "MyLoginElsewhere")]
pub(crate) struct Mine {
    name: String,
    title: String,
    /// None: he is not tied to it.
    since: Option<Timestamp>,
    /// He can show there once more that it is he.
    shows_anew: bool,
}

#[derive(Record)]
struct Tied {
    issuer: String,
    since: Timestamp,
}

pub(crate) async fn mine(visit: Visit) -> Result<Json<Vec<Mine>>> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let db = visit.reader().await?;
    let tied: Vec<Tied> = db
        .all(
            "SELECT issuer, since FROM roka_accounts.identity WHERE account_id = $1",
            &[&db.account()?],
        )
        .await?;
    // They may have to be asked.
    drop(db);
    let all = accounts.elsewhere.iter().map(async |one| Mine {
        name: one.name.clone(),
        title: one.title.clone(),
        since: tied
            .iter()
            .find(|t| t.issuer == one.by.issuer())
            .map(|t| t.since),
        shows_anew: one.by.shows_anew().await,
    });
    Ok(Json(visit.aside(join_all(all)).await))
}

/// Who asked to be tied to what, and when.
#[derive(Serialize, Deserialize)]
struct Asked {
    account: Id<Account>,
    by: String,
    since: Timestamp,
}

#[derive(Serialize, Schema)]
#[schema(name = "GoElsewhere")]
pub(crate) struct Go {
    /// Where his browser goes for it, within a minute. `&next=/…` may be put to it.
    go: String,
}

/// He wants to come in by it from now on: he goes there, and is tied when he is back.
pub(crate) async fn tie(tx: Tx, Path(name): Path<String>) -> Result<Json<Go>> {
    let accounts: Arc<Accounts> = tx.shared()?;
    accounts.one(&name)?;
    let asked = Asked {
        account: tx.account()?,
        by: name.clone(),
        since: tx.now(),
    };
    let lent = tx.context().keys.lend(TIE, &serde_json::to_vec(&asked)?)?;
    Ok(Json(Go {
        go: format!("/api/auth/with/{name}/start?tie={lent}"),
    }))
}

/// He comes in by it no more, until he ties himself anew; only where he gets in without it.
pub(crate) async fn untie(tx: Tx, Path(name): Path<String>) -> Result<()> {
    let accounts: Arc<Accounts> = tx.shared()?;
    let issuer = accounts.one(&name)?.by.issuer();
    let me = himself(&tx).await?;
    let gone = tx
        .execute(
            "DELETE FROM roka_accounts.identity WHERE account_id = $1 AND issuer = $2",
            &[&me, &issuer],
        )
        .await?;
    if gone == 1 {
        accounts.gets_in(&tx, me).await?;
        factors::only_this_session(&tx)?;
        told(&tx, me, What::LoginUntied).await?;
    }
    tx.about("account", me);
    tx.note("issuer", issuer);
    Ok(())
}

impl Accounts {
    /// Whoever takes away one of his ways in keeps another.
    pub(crate) async fn gets_in(&self, tx: &Tx, me: Id<Account>) -> Result<()> {
        let open: Vec<&str> = self.elsewhere.iter().map(|one| one.by.issuer()).collect();
        let some: bool = tx
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND password IS NOT NULL) OR EXISTS (SELECT FROM roka_accounts.passkey WHERE account_id = $1) OR EXISTS (SELECT FROM roka_accounts.identity WHERE account_id = $1 AND issuer = ANY ($2)) OR ($3 AND EXISTS (SELECT FROM roka_accounts.number WHERE account_id = $1 AND since IS NOT NULL))",
                &[&me, &open, &self.texts.is_some()],
            )
            .await?;
        check(some, "last_way_in")
    }
    fn one(&self, name: &str) -> Result<&Elsewhere> {
        let one = self.elsewhere.iter().find(|one| one.name == name);
        one.ok_or_else(|| Refusal::not_found().into())
    }
}

#[derive(Deserialize)]
struct Start {
    next: Option<String>,
    anew: Option<String>,
    tie: Option<String>,
}

/// Sends him there. `?next=/…` is where he goes once he is back; with `anew=1` one who is signed in shows there once more that it
/// is he; with `tie=…`, which [`tie`] gives, he is tied to it.
async fn start(visit: Visit, Path(name): Path<String>, Query(start): Query<Start>) -> Response {
    let next = start.next.clone().filter(|to| here(to));
    let next = next.unwrap_or_else(|| "/".to_owned());
    let purpose = match purpose(&visit, &name, &start) {
        Ok(purpose) => purpose,
        Err(error) => return lost(&For::SignIn, &next, &error),
    };
    match go(&visit, &name, &next, &purpose).await {
        Ok((to, away)) => {
            let set = format!(
                "{AWAY}={away}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
                AWAY_FOR.as_secs()
            );
            let headers = [
                (header::LOCATION, to.to_string()),
                (header::SET_COOKIE, set),
            ];
            (StatusCode::SEE_OTHER, headers).into_response()
        }
        Err(error) => lost(&purpose, &next, &error),
    }
}

fn purpose(visit: &Visit, name: &str, start: &Start) -> Result<For> {
    let cx = visit.context();
    if let Some(lent) = &start.tie {
        let asked = cx.keys.back(TIE, lent);
        let asked = asked.and_then(|asked| serde_json::from_slice::<Asked>(&asked).ok());
        let asked = asked.filter(|asked| {
            asked.by == name
                && Some(asked.account) == visit.caller().account
                && cx.now().duration_since(asked.since) < TIE_WITHIN
        });
        let asked = asked.ok_or_else(|| Refusal::new(400, "login_over"))?;
        return Ok(For::Tie(asked.account));
    }
    Ok(if start.anew.as_deref() == Some("1") {
        For::Anew
    } else {
        For::SignIn
    })
}

async fn go(visit: &Visit, name: &str, next: &str, purpose: &For) -> Result<(Url, String)> {
    let cx = visit.context();
    let accounts: Arc<Accounts> = cx.shared()?;
    let one = accounts.one(name)?;
    let anew = matches!(purpose, For::Anew);
    if anew {
        visit.caller().account()?;
        check(visit.aside(one.by.shows_anew()).await, "shows_nothing_anew")?;
    }
    let going = Going {
        back: format!(
            "{}/api/auth/with/{name}/callback",
            accounts.settings.public_url
        ),
        state: sessions::random(),
        anew,
    };
    let (to, kept) = visit.aside(one.by.way(&going)).await?;
    let away = Away {
        by: name.to_owned(),
        state: going.state,
        kept,
        next: next.to_owned(),
        since: cx.now(),
        purpose: match purpose {
            For::SignIn => For::SignIn,
            For::Tie(account) => For::Tie(*account),
            For::Anew => For::Anew,
        },
    };
    Ok((to, cx.keys.lend(AWAY, &serde_json::to_vec(&away)?)?))
}

/// The longest way back that is kept while he is away: a browser drops a cookie of more than 4096 bytes.
const LONGEST_WAY: usize = 1000;

/// Only a path of this site: no `//host`, nor anything a browser reads as one.
fn here(to: &str) -> bool {
    to.len() <= LONGEST_WAY
        && to.starts_with('/')
        && !to.starts_with("//")
        && !to.contains('\\')
        && !to.chars().any(char::is_control)
}

/// It came to nothing. Why is told on the page he lands on, as `login=<code>`, and in full in the log: who wanted to come in lands
/// where one does, who was in goes on where he was.
fn lost(purpose: &For, next: &str, error: &roka_core::Error) -> Response {
    let code = match error.refusal() {
        Some(no) => no.code.as_str(),
        None => {
            tracing::warn!(%error, "a login by somebody else came to nothing");
            "login_failed"
        }
    };
    let to = if matches!(purpose, For::SignIn) {
        let mut told = form_urlencoded::Serializer::new(String::new());
        told.append_pair("login", code);
        if next != "/" {
            told.append_pair("next", next);
        }
        format!("/?{}", told.finish())
    } else {
        let (path, part) = next.split_once('#').unwrap_or((next, ""));
        let and = if path.contains('?') { '&' } else { '?' };
        let hash = if part.is_empty() { "" } else { "#" };
        format!("{path}{and}login={code}{hash}{part}")
    };
    (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response()
}

/// He is back.
async fn back(
    visit: Visit,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(answer): Query<BTreeMap<String, String>>,
) -> Response {
    let cx = visit.context();
    let kept = roka_web::cookie(&headers, AWAY).and_then(|v| cx.keys.back(AWAY, v));
    let away = kept.and_then(|kept| serde_json::from_slice::<Away>(&kept).ok());
    let away = away.filter(|a| {
        a.by == name
            && answer.get("state") == Some(&a.state)
            && cx.now().duration_since(a.since) < AWAY_FOR
    });
    let mut response = match away {
        // Gone too long, or somebody else's way back was put before him.
        None => lost(&For::SignIn, "/", &Refusal::new(400, "login_over").into()),
        Some(away) => match came(&visit, &away, &answer).await {
            Ok(cookie) => {
                let mut there =
                    (StatusCode::SEE_OTHER, [(header::LOCATION, away.next)]).into_response();
                if let Some(set) = cookie.and_then(|set| HeaderValue::from_str(&set).ok()) {
                    there.headers_mut().append(header::SET_COOKIE, set);
                }
                there
            }
            Err(error) => lost(&away.purpose, &away.next, &error),
        },
    };
    let gone = format!("{AWAY}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0");
    if let Ok(gone) = HeaderValue::from_str(&gone) {
        response.headers_mut().append(header::SET_COOKIE, gone);
    }
    response
}

/// What he went for is done; the cookie of his session where he signed in.
async fn came(
    visit: &Visit,
    away: &Away,
    answer: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let accounts: Arc<Accounts> = visit.context().shared()?;
    let one = accounts.one(&away.by)?;
    if let Some(error) = answer.get("error") {
        tracing::info!(error, by = one.name, "he who vouches said no");
        return Err(Refusal::new(401, "login_failed").into());
    }
    let who = visit.aside(one.by.who(away.kept.clone(), answer)).await?;
    match away.purpose {
        For::SignIn => {
            let opening = Opening::of(visit.caller(), None);
            signed_in(visit, &accounts, one, &who, &opening).await?;
            Ok(Some(opening.cookie()))
        }
        For::Tie(account) => tied(visit, one, &who, account).await.map(|()| None),
        For::Anew => confirmed(visit, one, &who).await.map(|()| None),
    }
}

async fn confirmed(visit: &Visit, one: &Elsewhere, who: &Who) -> Result<()> {
    let (cx, caller) = (visit.context(), visit.caller());
    let me = caller.account()?;
    let session = caller.session.clone().ok_or_else(Refusal::not_signed_in)?;
    let issuer = one.by.issuer();
    cx.transaction(caller, &Action::new("accounts.confirm"), |tx| {
        let session = session.clone();
        async move {
            let n = tx
                .execute(
                    "UPDATE roka_accounts.session s SET confirmed_at = $5, shown_anew_at = $5 FROM roka_accounts.identity i WHERE s.digest = $1 AND s.account_id = $2 AND i.account_id = $2 AND i.issuer = $3 AND i.subject = $4",
                    &[&session, &me, &issuer, &who.subject, &tx.now()],
                )
                .await?;
            if n == 1 { Ok(()) } else { Err(Refusal::new(403, "somebody_else").into()) }
        }
    })
    .await
}

/// From now on he comes in by it too.
async fn tied(visit: &Visit, one: &Elsewhere, who: &Who, account: Id<Account>) -> Result<()> {
    let (cx, caller) = (visit.context(), visit.caller());
    // Another may have signed in here meanwhile.
    if caller.account != Some(account) {
        return Err(Refusal::new(400, "login_over").into());
    }
    let issuer = one.by.issuer();
    cx.transaction(caller, &Action::new("accounts.tie"), |tx| async move {
        himself(&tx).await?;
        let new = tx
            .execute(
                "INSERT INTO roka_accounts.identity (issuer, subject, account_id, since) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                &[&issuer, &who.subject, &account, &tx.now()],
            )
            .await?;
        let his: bool = tx
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_accounts.identity WHERE issuer = $1 AND subject = $2 AND account_id = $3)",
                &[&issuer, &who.subject, &account],
            )
            .await?;
        check(his, "tied_already")?;
        if new == 1 {
            factors::only_this_session(&tx)?;
            told(&tx, account, What::LoginTied).await?;
        }
        tx.about("account", account);
        tx.note("issuer", issuer);
        Ok(())
    })
    .await
}

#[derive(Record)]
struct Found {
    account_id: Id<Account>,
    active: bool,
}

/// Lets in whom somebody else vouches for, by his number there; the first time by his address here, which is then tied to it.
async fn signed_in(
    visit: &Visit,
    accounts: &Accounts,
    one: &Elsewhere,
    who: &Who,
    opening: &Opening,
) -> Result<Id<Account>> {
    let (cx, caller) = (visit.context(), visit.caller());
    let issuer = one.by.issuer();
    let login = normal(&who.login);
    cx.transaction(caller, &Action::new("accounts.vouched"), |tx| {
        let login = login.clone();
        async move {
            // Whoever comes the first time twice at once is tied once.
            tx.one_at_a_time(&format!("vouched {issuer} {}", who.subject))
                .await?;
            let tied: Option<Found> = tx
                .maybe(
                    "SELECT i.account_id, a.state = 'active' AS active FROM roka_accounts.identity i JOIN roka_accounts.account a ON a.id = i.account_id WHERE i.issuer = $1 AND i.subject = $2",
                    &[&issuer, &who.subject],
                )
                .await?;
            // Taken by his address only where that is said of this one, and it has seen to it that it is his.
            let trusted = one.trusts_address && who.verified;
            let account = match tied {
                Some(Found { account_id, active: true }) => account_id,
                Some(_) => return Err(Refusal::new(403, "not_known_here").into()),
                // He shows here first that it is he, and ties himself from his account.
                None if !trusted => return Err(Refusal::new(403, "sign_in_here_first").into()),
                None => {
                    let account = by_address(&tx, accounts, one, &login).await?;
                    tx.execute(
                        "INSERT INTO roka_accounts.identity (issuer, subject, account_id, since) VALUES ($1, $2, $3, $4)",
                        &[&issuer, &who.subject, &account, &tx.now()],
                    )
                    .await
                    .if_exists("not_known_here")?;
                    account
                }
            };
            let by = By::Elsewhere { issuer: issuer.to_owned(), subject: who.subject.clone() };
            let admitted = admitted(&tx, account, by).await?;
            let admitted = admitted.ok_or_else(|| Refusal::new(403, "not_known_here"))?;
            let showed = Showed { second: true, himself: true };
            tx.with_commit(|last| sessions::begin(last, opening, admitted, tx.now(), showed));
            tx.about("account", account);
            tx.note("issuer", issuer);
            Ok(account)
        }
    })
    .await
}

/// The account that has the address and is not tied to another there; or a new one, where newcomers get one.
async fn by_address(
    tx: &Tx,
    accounts: &Accounts,
    one: &Elsewhere,
    login: &str,
) -> Result<Id<Account>> {
    let found: Option<Found> = tx
        .maybe(
            "SELECT l.account_id, true AS active FROM roka_accounts.login l JOIN roka_accounts.account a ON a.id = l.account_id WHERE l.value = $1 AND l.verified_at IS NOT NULL AND a.state = 'active' AND NOT EXISTS (SELECT FROM roka_accounts.identity i WHERE i.issuer = $2 AND i.account_id = a.id)",
            &[&login, &one.by.issuer()],
        )
        .await?;
    if let Some(found) = found {
        return Ok(found.account_id);
    }
    let made = accounts.settings.registration == Registration::Open
        && one.newcomers
        && login.contains('@');
    if !made {
        return Err(Refusal::new(403, "not_known_here").into());
    }
    let account = tx.new_id::<Account>();
    tx.execute(
        "INSERT INTO roka_accounts.account (id, kind, state, created_at) VALUES ($1, 'person', 'active', $2)",
        &[&account, &tx.now()],
    )
    .await?;
    tx.execute(
        "INSERT INTO roka_accounts.login (value, kind, account_id, verified_at) VALUES ($1, 'email', $2, $3)",
        &[&login, &account, &tx.now()],
    )
    .await
    .if_exists("not_known_here")?;
    let address = login.to_owned();
    tx.tell(Verified { account, address }).await?;
    Ok(account)
}
