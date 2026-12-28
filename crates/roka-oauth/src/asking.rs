//! A program sends somebody here to let it in: that of an assistant, to be given tools, or a system he signs in to. His browser opens
//! `sign-in`; where there is nothing to ask him he goes straight back with a code. Else he comes to the page `/let-in` of the system
//! this is in, where he signs in first if he has not, and which asks here what to show him and says his yes or no.

use std::{collections::HashMap, sync::Arc};

use axum::{
    extract::RawQuery,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Caller, Context, Due, Event, Fault, Id, Outcome, Reader, Refusal, Result, Schema, Tx, check,
    clear_out, refuse,
};
use roka_web::{Json, Problem, Query, Served, Visit};
use serde::{Deserialize, Serialize};
use url::form_urlencoded;

use crate::{
    clients::{Client, ClientRow, goes_to},
    who::{OPENID, SCOPES, agreed, keep, may_he, tells},
};

/// How long a code is good.
const CODE: SignedDuration = SignedDuration::from_mins(1);
/// All a program asks for in one go, in bytes: it goes with him wherever he signs in.
const LONGEST: usize = 2000;
/// So long the page of ours is good that has him show anew that it is he.
const ANEW: SignedDuration = SignedDuration::from_hours(1);
const SIGNED: &str = "oauth.asked_at";
/// Where the system has the page that asks him.
const PAGE: &str = "/let-in";

pub(crate) fn base(cx: &Context) -> Result<String> {
    let accounts: Arc<roka_accounts::Accounts> = cx.shared()?;
    Ok(accounts.settings().public_url.clone())
}

/// Sends the browser on, and tells nobody where it was.
pub(crate) fn on_to(address: &str) -> Response {
    let Ok(to) = HeaderValue::from_str(address) else {
        return Problem(anyhow::anyhow!("no address to send anybody to").into()).into_response();
    };
    let headers = [
        (header::LOCATION, to),
        (
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    (StatusCode::SEE_OTHER, headers).into_response()
}

pub(crate) fn with(address: &str, more: &[(&str, &str)]) -> Result<String> {
    let mut to = url::Url::parse(address)?;
    to.query_pairs_mut().extend_pairs(more);
    Ok(to.into())
}

/// What a program asks for, as the standard names it.
#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
pub(crate) struct Asking {
    pub client_id: Id<Client>,
    #[check(length = 1..=2000)]
    pub redirect_uri: String,
    #[check(length = 43..=128)]
    pub code_challenge: String,
    /// S256: nothing else is taken.
    pub code_challenge_method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = ..=2000)]
    pub state: Option<String>,
    /// Of a system: `openid`, and what of `profile email offline_access` it wants.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = ..=2000)]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = ..=2000)]
    pub nonce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = ..=100)]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(range = 0..=1_000_000_000)]
    pub max_age: Option<i64>,
    /// When he was sent here, in milliseconds, and that we said so: from then on he has to show anew that it is he, where the system
    /// wants it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[check(length = ..=200)]
    pub signed: Option<String>,
}

impl Asking {
    fn wants(&self, prompt: &str) -> bool {
        self.prompt
            .iter()
            .flat_map(|all| all.split_ascii_whitespace())
            .any(|one| one == prompt)
    }

    /// Of what it asks for, what there is, in one order.
    pub fn scopes(&self) -> Vec<String> {
        let asked = self.scope.as_deref().unwrap_or_default();
        let has = |scope: &&&str| asked.split_ascii_whitespace().any(|one| one == **scope);
        let there = SCOPES.iter().filter(has);
        there.map(|scope| (*scope).to_owned()).collect()
    }

    fn in_a_query(&self) -> Result<String> {
        let serde_json::Value::Object(all) = serde_json::to_value(self)? else {
            return Err(anyhow::anyhow!("no object").into());
        };
        let mut out = form_urlencoded::Serializer::new(String::new());
        for (name, value) in all {
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            out.append_pair(&name, &value);
        }
        Ok(out.finish())
    }

    /// What is signed: all of it but that.
    fn unsigned(&self) -> Result<String> {
        let mut plain = self.clone();
        plain.signed = None;
        plain.in_a_query()
    }

    fn asked_now(mut self, cx: &Context) -> Result<Self> {
        (self.asked_at, self.signed) = (None, None);
        if self.wants("login") || self.max_age.is_some() {
            self.asked_at = Some(cx.now().as_millisecond());
            self.signed = Some(cx.keys.sign(SIGNED, self.unsigned()?.as_bytes()));
        }
        Ok(self)
    }

    /// Whether he has to show anew that it is he: the system wants that, and he has not since he was sent here.
    fn anew(&self, cx: &Context, signed_in_at: Timestamp) -> Result<bool> {
        if !self.wants("login") && self.max_age.is_none() {
            return Ok(false);
        }
        let (Some(at), Some(signed)) = (self.asked_at, &self.signed) else {
            return Err(refuse("asked_too_long_ago"));
        };
        let fits = cx.keys.signed(SIGNED, self.unsigned()?.as_bytes(), signed);
        check(fits, "asked_too_long_ago")?;
        let at = Timestamp::from_millisecond(at)?;
        check(at + ANEW > cx.now(), "asked_too_long_ago")?;
        let login = self.wants("login") && signed_in_at < at;
        let age = self
            .max_age
            .is_some_and(|most| signed_in_at < at - SignedDuration::from_secs(most));
        Ok(login || age)
    }
}

/// The program, where it is one we know and he is sent back to where it said; what is wrong with that is told him, and he is not sent
/// there.
async fn client_of(db: &Reader, asking: &Asking) -> Result<ClientRow> {
    check(
        asking.code_challenge_method == "S256",
        "challenge_method_unknown",
    )?;
    known(db, asking.client_id, &asking.redirect_uri).await
}

async fn known(db: &Reader, client: Id<Client>, redirect_uri: &str) -> Result<ClientRow> {
    let client = ClientRow::of(db, client.uuid()).await?;
    let client = client.ok_or_else(|| refuse("client_unknown"))?;
    check(
        client.redirect_uris.iter().any(|one| one == redirect_uri),
        "redirect_unknown",
    )?;
    check(!client.is_off(), "system_off")?;
    Ok(client)
}

/// How he stands to the system he is sent from.
struct Stands {
    may: bool,
    anew: bool,
    /// The page has something to ask him.
    asks: bool,
    tells: Vec<String>,
    signed_in_at: Timestamp,
}

async fn stands(db: &Reader, client: &ClientRow, asking: &Asking) -> Result<Stands> {
    let me = db.account()?;
    let session = db.caller().session.clone().unwrap_or_default();
    let signed_in_at = roka_accounts::signed_in_at(db, &session)
        .await?
        .ok_or_else(Refusal::not_signed_in)?;
    if !client.is_system() {
        return Ok(Stands {
            may: true,
            anew: false,
            asks: true,
            tells: Vec::new(),
            signed_in_at,
        });
    }
    let tells = tells(client, &asking.scopes());
    let asks = asking.wants("consent")
        || asking.wants("select_account")
        || client.asks && !agreed(db, client.id.uuid(), me, &tells).await?;
    Ok(Stands {
        may: may_he(db, client, me).await?,
        anew: asking.anew(db.context(), signed_in_at)?,
        asks,
        tells,
        signed_in_at,
    })
}

/// What is wrong with what was asked for, as the standard names it; the program is told.
struct Wrong(&'static str, &'static str);

enum Read {
    Asks(Box<(Asking, ClientRow)>),
    /// He is told on our page.
    Here(&'static str),
    Back(String, Option<String>, Wrong),
}

/// Reads what a browser came with. Nobody is sent to an address before it is known to be the program's.
async fn read(visit: &Visit, query: &str) -> Result<Read> {
    if query.len() > LONGEST {
        return Ok(Read::Here("asked_too_much"));
    }
    let (mut said, mut twice) = (HashMap::<String, String>::new(), Vec::new());
    for (name, value) in form_urlencoded::parse(query.as_bytes()).into_owned() {
        if said.insert(name.clone(), value).is_some() {
            twice.push(name);
        }
    }
    said.retain(|_, value| !value.is_empty());
    let is_twice = |name: &str| twice.iter().any(|one| one == name);
    if is_twice("client_id") || is_twice("redirect_uri") {
        return Ok(Read::Here("redirect_unknown"));
    }
    let mut take = |name: &str| said.remove(name);
    let Some(client_id) = take("client_id").and_then(|id| id.parse::<Id<Client>>().ok()) else {
        return Ok(Read::Here("client_unknown"));
    };
    let Some(redirect_uri) = take("redirect_uri") else {
        return Ok(Read::Here("redirect_unknown"));
    };
    let db = visit.reader().await?;
    let client = match known(&db, client_id, &redirect_uri).await {
        Ok(client) => client,
        Err(error) => {
            let code = error.refusal().map(|no| no.code.clone());
            return match code.as_deref() {
                Some("client_unknown") => Ok(Read::Here("client_unknown")),
                Some("redirect_unknown") => Ok(Read::Here("redirect_unknown")),
                Some("system_off") => Ok(Read::Here("system_off")),
                Some(_) | None => Err(error),
            };
        }
    };
    let state = take("state").filter(|_| !is_twice("state"));
    let invalid = |why| Wrong("invalid_request", why);
    let (kind, mode) = (take("response_type"), take("response_mode"));
    let (challenge, method) = (take("code_challenge"), take("code_challenge_method"));
    let (scope, prompt, max_age) = (take("scope"), take("prompt"), take("max_age"));
    let max_age = max_age.map(|n| n.parse::<u32>().map(i64::from));
    let prompts: Vec<_> = prompt
        .iter()
        .flat_map(|all| all.split_ascii_whitespace())
        .collect();
    let is_challenge = |said: &str| {
        said.len() == 43
            && said
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let wrong = if !twice.is_empty() {
        Some(invalid("something is there twice"))
    } else if take("request").is_some() {
        Some(Wrong("request_not_supported", "request is not taken"))
    } else if take("request_uri").is_some() {
        Some(Wrong(
            "request_uri_not_supported",
            "request_uri is not taken",
        ))
    } else if take("registration").is_some() {
        Some(Wrong(
            "registration_not_supported",
            "registration is not taken",
        ))
    } else if kind.is_none() {
        Some(invalid("response_type is missing"))
    } else if kind.as_deref() != Some("code") {
        Some(Wrong(
            "unsupported_response_type",
            "response_type is to be code",
        ))
    } else if mode.is_some_and(|mode| mode != "query") {
        Some(invalid("response_mode is to be query"))
    } else if !challenge.as_deref().is_some_and(is_challenge) {
        Some(invalid("code_challenge is to be there (PKCE)"))
    } else if method.as_deref() != Some("S256") {
        Some(invalid("code_challenge_method is to be S256"))
    } else if client.is_system()
        && !scope
            .iter()
            .flat_map(|all| all.split_ascii_whitespace())
            .any(|one| one == OPENID)
    {
        Some(Wrong("invalid_scope", "scope is to have openid"))
    } else if prompts
        .iter()
        .any(|one| !["none", "login", "consent", "select_account"].contains(one))
        || prompts.contains(&"none") && prompts.len() > 1
    {
        Some(invalid("prompt"))
    } else if matches!(max_age, Some(Err(_))) {
        Some(invalid("max_age"))
    } else {
        None
    };
    if let Some(wrong) = wrong {
        return Ok(Read::Back(redirect_uri, state, wrong));
    }
    let asking = Asking {
        client_id,
        redirect_uri,
        code_challenge: challenge.unwrap_or_default(),
        code_challenge_method: "S256".to_owned(),
        state,
        scope,
        nonce: take("nonce"),
        max_age: max_age.and_then(std::result::Result::ok),
        prompt,
        asked_at: None,
        signed: None,
    };
    Ok(Read::Asks(Box::new((
        asking.asked_now(visit.context())?,
        client,
    ))))
}

/// Back to the program with why not.
fn back_with(cx: &Context, redirect_uri: &str, state: Option<&str>, no: &Wrong) -> Result<String> {
    let issuer = base(cx)?;
    let mut more = vec![("error", no.0), ("error_description", no.1)];
    more.push(("iss", &issuer));
    more.extend(state.map(|state| ("state", state)));
    with(redirect_uri, &more)
}

/// Where another system, or an assistant, has his browser come.
pub(crate) async fn sign_in(visit: Visit, RawQuery(query): RawQuery) -> Response {
    match signing_in(&visit, query.as_deref().unwrap_or_default()).await {
        Ok(to) => on_to(&to),
        Err(error) => Problem(error).into_response(),
    }
}

/// The same said by a form: the browser is had to look, as it does with what it knows of him.
pub(crate) async fn sign_in_by_form(body: axum::body::Bytes) -> Response {
    let query = String::from_utf8_lossy(&body);
    let query: String = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form_urlencoded::parse(query.as_bytes()))
        .finish();
    on_to(&format!("/api/oauth/sign-in?{query}"))
}

async fn signing_in(visit: &Visit, query: &str) -> Result<String> {
    let (cx, caller) = (visit.context(), visit.caller());
    let ours = base(cx)?;
    let (asking, client) = match read(visit, query).await? {
        Read::Asks(both) => *both,
        Read::Here(why) => return Ok(format!("{ours}{PAGE}?wrong={why}")),
        Read::Back(to, state, no) => return back_with(cx, &to, state.as_deref(), &no),
    };
    let page = || Ok(format!("{ours}{PAGE}?{}", asking.in_a_query()?));
    let silent = asking.wants("none");
    let no = |error, why| {
        back_with(
            cx,
            &asking.redirect_uri,
            asking.state.as_deref(),
            &Wrong(error, why),
        )
    };
    if !is_in(caller) {
        return match silent {
            true => no("login_required", "nobody is signed in"),
            false => page(),
        };
    }
    if !client.is_system() {
        return match silent {
            true => no("consent_required", "he is to say what it may do"),
            false => page(),
        };
    }
    let stands = {
        let db = visit.reader().await?;
        stands(&db, &client, &asking).await?
    };
    if !stands.may {
        kept_out(visit, &client).await;
        return match silent {
            true => no("access_denied", "he may not sign in there"),
            false => page(),
        };
    }
    if stands.anew {
        return match silent {
            true => no("login_required", "he is to show anew that it is he"),
            false => page(),
        };
    }
    if stands.asks {
        return match silent {
            true => no("consent_required", "he is to say yes"),
            false => page(),
        };
    }
    visit
        .transaction_as("provider.sign_in", |tx| {
            let (client, asking, stands) = (&client, &asking, &stands);
            async move { give_code(&tx, client, asking, stands, &[], false).await }
        })
        .await
}

/// He is there himself, in a browser or on a device, with all that is wanted of him.
fn is_in(caller: &Caller) -> bool {
    let looks = caller.acting.is_some() && !caller.is_seated();
    caller.account.is_some()
        && caller.session.is_some()
        && caller.key.is_none()
        && !looks
        && !caller.former
        && !caller.guest
        && !caller.second_factor_missing
}

async fn kept_out(visit: &Visit, client: &ClientRow) {
    let event = Event {
        codes: vec!["not_let_in".to_owned()],
        record: Some(("system", client.id.uuid())),
        detail: Some(serde_json::json!({"system": client.name})),
        ..Event::new("provider.sign_in", Outcome::Refused)
    };
    visit.context().record(visit.caller(), event).await;
}

/// A code for the program, good once; what is answered is where it goes.
async fn give_code(
    tx: &Tx,
    client: &ClientRow,
    asking: &Asking,
    stands: &Stands,
    tools: &[String],
    agreed: bool,
) -> Result<String> {
    let me = tx.account()?;
    let code = hex::encode(rand::random::<[u8; 32]>());
    let scopes = match client.is_system() {
        true => asking.scopes(),
        false => Vec::new(),
    };
    tx.execute(
        "INSERT INTO roka_oauth.code (digest, client_id, account_id, redirect_uri, challenge, tools, scopes, nonce, signed_in_at, until, said_in) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        &[&roka_accounts::digest(&code), &client.id, &me, &asking.redirect_uri, &asking.code_challenge, &tools, &scopes, &asking.nonce, &stands.signed_in_at, &(tx.now() + CODE), &tx.caller().session],
    )
    .await?;
    tx.execute(
        "UPDATE roka_oauth.client SET let_in_at = $2 WHERE id = $1",
        &[&client.id, &tx.now()],
    )
    .await?;
    if client.is_system() {
        keep(tx, client.id.uuid(), me, &stands.tells, agreed).await?;
        tx.about("system", client.id);
        tx.note("system", client.name.clone());
    } else {
        tx.about("client", client.id);
    }
    let issuer = base(tx.context())?;
    let mut more = vec![("code", code.as_str())];
    more.push(("iss", &issuer));
    more.extend(asking.state.as_deref().map(|state| ("state", state)));
    with(&asking.redirect_uri, &more)
}

#[derive(Serialize, Schema)]
#[schema(name = "WhoAsksToSignIn")]
pub(crate) struct Asked {
    /// Where what he says yes to goes: the host of the address, or the scheme of a program on his machine. This is what can be
    /// trusted to tell who asks; show it large.
    goes_to: String,
    /// What the program calls itself: that of an assistant says so of itself, and nobody checked it; a system was put down by an
    /// administrator.
    client_name: String,
    /// It is a system he signs in to, and no assistant.
    system: bool,
    /// Of a system: `data:image/png;base64,…`.
    picture: Option<String>,
    /// Of an assistant: the tools it may be given, what each is for, and whether it changes something.
    tools: Vec<ToolSeen>,
    /// Of a system: what it will know of him (`number`, `name`, `email`, `groups`, `roles`), and that it may go on asking after he has gone
    /// (`stays`).
    tells: Vec<String>,
    /// He may sign in to it.
    may: bool,
    /// There is something to ask him; without it the page says his yes at once.
    asks: bool,
}

#[derive(Serialize, Schema)]
pub(crate) struct ToolSeen {
    name: String,
    about: String,
    /// It changes something: he confirms each time in our pages.
    changes: bool,
}

fn tools(db: &Reader) -> Result<Vec<ToolSeen>> {
    let served: Arc<Served> = db.shared()?;
    let server = served
        .server()
        .ok_or_else(|| anyhow::anyhow!("no interface"))?;
    let all = server.endpoints().iter().filter_map(|e| {
        e.for_assistants().map(|about| ToolSeen {
            name: e.name().to_owned(),
            about: about.to_owned(),
            changes: !e.reads(),
        })
    });
    Ok(all.collect())
}

/// What a program asks for, for the page that asks the person.
pub(crate) async fn asked(db: Reader, Query(asking): Query<Asking>) -> Result<Json<Asked>> {
    db.account()?;
    let client = client_of(&db, &asking).await?;
    let stands = stands(&db, &client, &asking).await?;
    let system = client.is_system();
    Ok(Json(Asked {
        goes_to: goes_to(&asking.redirect_uri),
        client_name: client.name,
        system,
        picture: client.picture,
        tools: if system { Vec::new() } else { tools(&db)? },
        tells: stands.tells,
        may: stands.may,
        asks: stands.asks,
    }))
}

#[derive(Clone, Deserialize, Schema)]
pub(crate) struct Yes {
    /// The tools he gives an assistant, by name.
    #[serde(default)]
    #[check(items = ..=500)]
    tools: Vec<String>,
    client_id: Id<Client>,
    #[check(length = 1..=2000)]
    redirect_uri: String,
    #[check(length = 43..=128)]
    code_challenge: String,
    code_challenge_method: String,
    #[check(length = ..=2000)]
    state: Option<String>,
    #[check(length = ..=2000)]
    scope: Option<String>,
    #[check(length = ..=2000)]
    nonce: Option<String>,
    #[check(length = ..=100)]
    prompt: Option<String>,
    #[check(range = 0..=1_000_000_000)]
    max_age: Option<i64>,
    asked_at: Option<i64>,
    #[check(length = ..=200)]
    signed: Option<String>,
}

impl Yes {
    fn parts(self) -> (Asking, Vec<String>) {
        let asking = Asking {
            client_id: self.client_id,
            redirect_uri: self.redirect_uri,
            code_challenge: self.code_challenge,
            code_challenge_method: self.code_challenge_method,
            state: self.state,
            scope: self.scope,
            nonce: self.nonce,
            prompt: self.prompt,
            max_age: self.max_age,
            asked_at: self.asked_at,
            signed: self.signed,
        };
        (asking, self.tools)
    }
}

#[derive(Serialize, Schema)]
pub(crate) struct Back {
    /// Where the page sends him.
    pub redirect: String,
}

/// He says yes: the program gets a code at the address it gave. An assistant is given these tools, and he shows first that it is he.
pub(crate) async fn yes(visit: Visit, Json(input): Json<Yes>) -> Result<Json<Back>> {
    let (asking, given) = input.parts();
    let (client, stands) = {
        let db = visit.reader().await?;
        db.account()?;
        let client = client_of(&db, &asking).await?;
        if !client.is_system() {
            visit.caller().confirmed_lately(db.now())?;
            let known = tools(&db)?;
            let unknown = |name: &String| known.iter().all(|tool| tool.name != *name);
            if let Some(nth) = given.iter().position(unknown) {
                let fault = Fault::new(format!("tools.{nth}"), "unknown");
                return Err(Refusal::invalid(vec![fault]).into());
            }
        }
        let stands = stands(&db, &client, &asking).await?;
        (client, stands)
    };
    check(is_in(visit.caller()), "not_let_in")?;
    if !stands.may {
        kept_out(&visit, &client).await;
        return Err(refuse("not_let_in"));
    }
    if stands.anew {
        return Err(Refusal::confirmation_required().into());
    }
    let action = match client.is_system() {
        true => "provider.sign_in",
        false => "assistants.yes",
    };
    let redirect = visit
        .transaction_as(action, |tx| {
            let (client, asking, stands, given) = (&client, &asking, &stands, &given);
            async move { give_code(&tx, client, asking, stands, given, stands.asks).await }
        })
        .await?;
    Ok(Json(Back { redirect }))
}

/// He says no, or may not: the program is told so.
pub(crate) async fn no(visit: Visit, Json(asking): Json<Asking>) -> Result<Json<Back>> {
    client_of(&visit.reader().await?, &asking).await?;
    let redirect = back_with(
        visit.context(),
        &asking.redirect_uri,
        asking.state.as_deref(),
        &Wrong("access_denied", "he did not say yes"),
    )?;
    Ok(Json(Back { redirect }))
}

/// Lets go of codes nobody took.
pub(crate) async fn forget_codes(due: Due) -> Result<()> {
    let cx = due.context();
    clear_out(cx, "roka_oauth.code", "until < $1", &[&cx.now()]).await?;
    Ok(())
}
