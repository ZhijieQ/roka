//! A code for its tokens, or a token to renew by for new ones; and who somebody is, for the token to ask that by.

use std::collections::HashMap;

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, prelude::BASE64_STANDARD, prelude::BASE64_URL_SAFE_NO_PAD};
use jiff::Timestamp;
use roka_accounts::{ACCESS, InSystem, ToSystem, digest};
use roka_core::{Account, Id, Record, Result, Tx};
use roka_web::{Problem, Visit};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use url::form_urlencoded;
use uuid::Uuid;

use crate::{
    asking::base,
    clients::{ClientRow, any_system},
    keys,
    who::{STAYS, may_he, told},
};

/// Why not, by the names OAuth has.
#[derive(Clone, Copy)]
struct No(&'static str);

const INVALID: No = No("invalid_request");
const CLIENT: No = No("invalid_client");
const GRANT: No = No("invalid_grant");

impl No {
    fn reply(self, by_header: bool) -> Response {
        let unknown = by_header && self.0 == CLIENT.0;
        let status = match unknown {
            true => StatusCode::UNAUTHORIZED,
            false => StatusCode::BAD_REQUEST,
        };
        let mut response = (
            status,
            [(header::CACHE_CONTROL, "no-store")],
            axum::Json(json!({ "error": self.0 })),
        )
            .into_response();
        if unknown {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"token\""),
            );
        }
        response
    }
}

pub(crate) type Form = HashMap<String, String>;

/// What a form says; none where it says something twice.
pub(crate) fn form(body: &[u8]) -> Option<Form> {
    let mut form = Form::new();
    for (name, value) in form_urlencoded::parse(body).into_owned() {
        if form.insert(name, value).is_some() {
            return None;
        }
    }
    form.retain(|_, value| !value.is_empty());
    Some(form)
}

/// Whether the body is a form, or there is none.
fn is_form(headers: &HeaderMap, body: &[u8]) -> bool {
    let kind = headers.get(header::CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    body.is_empty() || kind.eq_ignore_ascii_case("application/x-www-form-urlencoded")
}

/// Which program it says it is, and what it shows for that.
struct Shows {
    client: String,
    secret: Option<String>,
}

fn after<'a>(headers: &'a HeaderMap, scheme: &str) -> Option<&'a str> {
    let said = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (its, rest) = said.split_once(' ')?;
    its.eq_ignore_ascii_case(scheme).then(|| rest.trim())
}

fn shows(headers: &HeaderMap, form: &Form) -> std::result::Result<Shows, No> {
    let (id, secret) = (form.get("client_id"), form.get("client_secret"));
    if !headers.contains_key(header::AUTHORIZATION) {
        return Ok(Shows {
            client: id.cloned().ok_or(CLIENT)?,
            secret: secret.cloned(),
        });
    }
    let said = after(headers, "basic").ok_or(CLIENT)?;
    let said = BASE64_STANDARD.decode(said).map_err(|_| CLIENT)?;
    let said = String::from_utf8(said).map_err(|_| CLIENT)?;
    let (its, shown) = said.split_once(':').ok_or(CLIENT)?;
    // Each of the two is written as in a form before they are put together (RFC 6749, 2.3.1).
    let plain = |part: &str| {
        let whole = format!("v={part}");
        let mut all = form_urlencoded::parse(whole.as_bytes());
        all.next().map(|(_, value)| value.into_owned())
    };
    let client = plain(its).ok_or(CLIENT)?;
    if secret.is_some() || id.is_some_and(|id| *id != client) {
        return Err(INVALID);
    }
    Ok(Shows {
        client,
        secret: plain(shown),
    })
}

/// The program, where it is the one it says.
async fn it_is(visit: &Visit, shows: Shows) -> Result<std::result::Result<ClientRow, No>> {
    let Ok(id) = shows.client.parse::<Uuid>() else {
        return Ok(Err(CLIENT));
    };
    let db = visit.reader().await?;
    let Some(client) = ClientRow::of(&db, id).await? else {
        return Ok(Err(CLIENT));
    };
    if !client.is_system() {
        return Ok(Ok(client));
    }
    let fits = match (&shows.secret, client.public) {
        (None, true) => true,
        (Some(secret), false) => {
            let sql = "SELECT EXISTS (SELECT FROM roka_oauth.secret WHERE client_id = $1 AND digest = $2 AND (until IS NULL OR until > $3))";
            db.scalar(sql, &[&client.id, &digest(secret), &db.now()])
                .await?
        }
        (Some(_), true) | (None, false) => false,
    };
    drop(db);
    if !fits {
        tracing::warn!(system = %client.id, "a system showed no secret that is good");
        return Ok(Err(CLIENT));
    }
    Ok(if client.is_off() {
        Err(CLIENT)
    } else {
        Ok(client)
    })
}

/// `POST /api/oauth/token`, as OAuth has it.
pub(crate) async fn token(visit: Visit, headers: HeaderMap, body: Bytes) -> Response {
    let by_header = headers.contains_key(header::AUTHORIZATION);
    match given(&visit, &headers, &body).await {
        Ok(Ok(said)) => (
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::PRAGMA, "no-cache"),
            ],
            axum::Json(Value::Object(said)),
        )
            .into_response(),
        Ok(Err(no)) => no.reply(by_header),
        Err(error) => Problem(error).into_response(),
    }
}

/// The same where there are no assistants: before the first system is put down there is nothing here.
pub(crate) async fn token_of_systems(visit: Visit, headers: HeaderMap, body: Bytes) -> Response {
    let any = visit.clone();
    let answer = token(visit, headers, body).await;
    if !answer.status().is_client_error() {
        return answer;
    }
    let any = async { any_system(&any.reader().await?).await };
    match any.await {
        Ok(true) => answer,
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => Problem(error).into_response(),
    }
}

type Given = std::result::Result<Map<String, Value>, No>;

async fn given(visit: &Visit, headers: &HeaderMap, body: &[u8]) -> Result<Given> {
    let Some(form) = form(body).filter(|_| is_form(headers, body)) else {
        return Ok(Err(INVALID));
    };
    let client = match shows(headers, &form) {
        Ok(shows) => it_is(visit, shows).await?,
        Err(no) => Err(no),
    };
    let client = match client {
        Ok(client) => client,
        Err(no) => return Ok(Err(no)),
    };
    match form.get("grant_type").map(String::as_str) {
        None => Ok(Err(INVALID)),
        Some("authorization_code") => by_code(visit, &client, &form).await,
        Some("refresh_token") => by_refresh(visit, &client, &form).await,
        Some(_) => Ok(Err(No("unsupported_grant_type"))),
    }
}

fn tokens(access: &str, refresh: Option<&str>) -> Map<String, Value> {
    let mut said = Map::new();
    said.insert("access_token".to_owned(), access.into());
    said.insert("token_type".to_owned(), "Bearer".into());
    said.insert("expires_in".to_owned(), ACCESS.as_secs().into());
    if let Some(refresh) = refresh {
        said.insert("refresh_token".to_owned(), refresh.into());
    }
    said
}

/// The token that says who he is, for the system it is given to.
async fn id_token(
    tx: &Tx,
    client: &ClientRow,
    session: Uuid,
    of: (Id<Account>, Timestamp),
    scopes: &[String],
    nonce: Option<&str>,
) -> Result<String> {
    let (account, signed_in_at) = of;
    let mut said = told(tx, client, account, scopes).await?;
    let now = tx.now().as_second();
    let its = [
        ("iss", base(tx.context())?.into()),
        ("aud", json!(client.id)),
        ("iat", now.into()),
        ("exp", (now + ACCESS.as_secs()).into()),
        ("auth_time", signed_in_at.as_second().into()),
        ("sid", json!(session)),
    ];
    said.extend(its.map(|(name, value)| (name.to_owned(), value)));
    if let Some(nonce) = nonce {
        said.insert("nonce".to_owned(), nonce.into());
    }
    keys::signed(tx, "JWT", said).await
}

#[derive(Record)]
struct Code {
    client_id: Uuid,
    account_id: Id<Account>,
    redirect_uri: String,
    challenge: String,
    tools: Vec<String>,
    scopes: Vec<String>,
    nonce: Option<String>,
    signed_in_at: Timestamp,
    said_in: Vec<u8>,
}

async fn by_code(visit: &Visit, client: &ClientRow, form: &Form) -> Result<Given> {
    let said = |name: &str| form.get(name).map(String::as_str);
    let Some(code) = said("code") else {
        return Ok(Err(INVALID));
    };
    let verifier = said("code_verifier").filter(|one| (43..=128).contains(&one.len()));
    let (Some(verifier), Some(redirect)) = (verifier, said("redirect_uri")) else {
        return Ok(Err(GRANT));
    };
    let action = match client.is_system() {
        true => "provider.let_in",
        false => "assistants.let_in",
    };
    visit
        .transaction_as(action, |tx| async move {
            let digest_of_code = digest(code);
            // Good once: taken as it is read. Shown again, what it was taken for ends too (OAuth 2.1).
            let found: Option<Code> = tx
                .maybe(
                    "UPDATE roka_oauth.code SET session_id = '00000000-0000-0000-0000-000000000000' WHERE digest = $1 AND until > $2 AND session_id IS NULL RETURNING client_id, account_id, redirect_uri, challenge, tools, scopes, nonce, signed_in_at, said_in",
                    &[&digest_of_code, &tx.now()],
                )
                .await?;
            let Some(found) = found else {
                let of = "SELECT (SELECT session_id FROM roka_oauth.code WHERE digest = $1)";
                let of: Option<Uuid> = tx.scalar(of, &[&digest_of_code]).await?;
                if let Some(of) = of
                    && roka_accounts::end_session(&tx, of).await?
                {
                    tx.note("ended", "a code shown again");
                }
                return Ok(Err(GRANT));
            };
            let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            if found.client_id != client.id.uuid() || found.redirect_uri != redirect || found.challenge != challenge {
                return Ok(Err(GRANT));
            }
            let (session, said) = match client.is_system() {
                true => system_by_code(&tx, client, &found).await?,
                false => assistant_by_code(&tx, client, &found).await?,
            }
            .unzip();
            let (Some(session), Some(said)) = (session, said) else {
                return Ok(Err(GRANT));
            };
            tx.execute(
                "UPDATE roka_oauth.code SET session_id = $2 WHERE digest = $1",
                &[&digest_of_code, &session],
            )
            .await?;
            Ok(Ok(said))
        })
        .await
}

type Session = Option<(Uuid, Map<String, Value>)>;

async fn assistant_by_code(tx: &Tx, client: &ClientRow, code: &Code) -> Result<Session> {
    let who = (code.account_id, code.said_in.clone());
    let id = client.id.uuid();
    let given = roka_accounts::let_in_assistant(tx, who, id, &client.name, &code.tools).await?;
    Ok(given.map(|given| (given.session, tokens(&given.access, Some(&given.refresh)))))
}

async fn system_by_code(tx: &Tx, client: &ClientRow, code: &Code) -> Result<Session> {
    if !may_he(tx, client, code.account_id).await? {
        return Ok(None);
    }
    let to = ToSystem {
        account: code.account_id,
        from: code.said_in.clone(),
        client: client.id.uuid(),
        name: &client.name,
        scopes: &code.scopes,
        stays: code.scopes.iter().any(|scope| scope == STAYS),
        signed_in_at: code.signed_in_at,
    };
    let Some(given) = roka_accounts::let_in_system(tx, &to).await? else {
        return Ok(None);
    };
    let of = (code.account_id, code.signed_in_at);
    let nonce = code.nonce.as_deref();
    let id_token = id_token(tx, client, given.session, of, &code.scopes, nonce).await?;
    let mut said = tokens(&given.access, given.refresh.as_deref());
    said.insert("id_token".to_owned(), id_token.into());
    said.insert("scope".to_owned(), code.scopes.join(" ").into());
    tx.about("system", client.id);
    tx.note("system", client.name.clone());
    tx.note("account", json!(code.account_id));
    Ok(Some((given.session, said)))
}

async fn by_refresh(visit: &Visit, client: &ClientRow, form: &Form) -> Result<Given> {
    let Some(refresh) = form.get("refresh_token") else {
        return Ok(Err(INVALID));
    };
    let asked = form.get("scope");
    let action = match client.is_system() {
        true => "provider.renew",
        false => "assistants.renew",
    };
    visit
        .transaction_as(action, |tx| async move {
            let given = roka_accounts::renew(&tx, refresh, client.id.uuid()).await?;
            let Some(given) = given else {
                return Ok(Err(GRANT));
            };
            let mut said = tokens(&given.access, Some(&given.refresh));
            if !client.is_system() {
                return Ok(Ok(said));
            }
            tx.about("system", client.id);
            tx.note("system", client.name.clone());
            let Some(of) = roka_accounts::in_system(&tx, given.session).await? else {
                return Ok(Err(GRANT));
            };
            tx.note("account", json!(of.account_id));
            if !may_he(&tx, client, of.account_id).await? {
                roka_accounts::end_session(&tx, given.session).await?;
                return Ok(Err(GRANT));
            }
            let scopes: Vec<String> = match asked {
                None => of.scopes.clone(),
                Some(asked) => asked.split_ascii_whitespace().map(str::to_owned).collect(),
            };
            if scopes.is_empty() || !scopes.iter().all(|scope| of.scopes.contains(scope)) {
                // It keeps the token it had: nothing was given.
                return Err(roka_core::refuse(MORE));
            }
            roka_accounts::asks_for(&tx, given.session, &scopes).await?;
            let who = (of.account_id, of.signed_in_at);
            let id_token = id_token(&tx, client, given.session, who, &scopes, None).await?;
            said.insert("id_token".to_owned(), id_token.into());
            said.insert("scope".to_owned(), scopes.join(" ").into());
            Ok(Ok(said))
        })
        .await
        .or_else(|error| match error.refusal() {
            Some(no) if no.code == MORE => Ok(Err(No("invalid_scope"))),
            Some(_) | None => Err(error),
        })
}

/// It asks for more than he said yes to.
const MORE: &str = "scope_invalid";

/// `GET` and `POST /api/oauth/userinfo`: who he is of whom the token was given.
pub(crate) async fn who_he_is(visit: Visit, headers: HeaderMap, body: Bytes) -> Response {
    match asked_who(&visit, &headers, &body).await {
        Ok(response) => response,
        Err(error) => Problem(error).into_response(),
    }
}

fn not_so(status: StatusCode, error: Option<&str>) -> Response {
    let said = match error {
        Some("invalid_token") => "Bearer error=\"invalid_token\"",
        Some(_) => "Bearer error=\"invalid_request\"",
        None => "Bearer",
    };
    let headers = [
        (header::WWW_AUTHENTICATE, said),
        (header::CACHE_CONTROL, "no-store"),
    ];
    match error {
        Some(error) => (status, headers, axum::Json(json!({ "error": error }))).into_response(),
        None => (status, headers).into_response(),
    }
}

async fn asked_who(visit: &Visit, headers: &HeaderMap, body: &[u8]) -> Result<Response> {
    let db = visit.reader().await?;
    if !any_system(&db).await? {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let wrong = || Ok(not_so(StatusCode::BAD_REQUEST, Some("invalid_request")));
    let Some(mut form) = form(body).filter(|_| is_form(headers, body)) else {
        return wrong();
    };
    let shown = match (after(headers, "bearer"), form.remove("access_token")) {
        (Some(_), Some(_)) => return wrong(),
        (Some(shown), None) => shown.to_owned(),
        (None, Some(shown)) => shown,
        (None, None) => return Ok(not_so(StatusCode::UNAUTHORIZED, None)),
    };
    let not = || Ok(not_so(StatusCode::UNAUTHORIZED, Some("invalid_token")));
    let Some(InSystem {
        account_id,
        client_id,
        asks_for,
        ..
    }) = roka_accounts::in_system_by(&db, &shown).await?
    else {
        return not();
    };
    let Some(client) = ClientRow::of(&db, client_id).await? else {
        return not();
    };
    if !may_he(&db, &client, account_id).await? {
        return not();
    }
    let said = told(&db, &client, account_id, &asks_for).await?;
    let headers = [(header::CACHE_CONTROL, "no-store")];
    Ok((headers, axum::Json(Value::Object(said))).into_response())
}
