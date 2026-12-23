//! How an AI assistant is let in (OAuth 2.1 with PKCE, as MCP has it): its program says what it is (dynamic client registration),
//! sends the person to our page, where he sees which program asks and chooses the tools it may use; it gets a code good once for a
//! minute, and changes it, with the secret only it had (PKCE, S256), into an access token of ten minutes and a token to renew it.

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get as axum_get, post as axum_post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use jiff::SignedDuration;
use roka_core::{Context, Due, Id, Reader, Record, Refusal, Result, Schema, Tx, check, clear_out};
use roka_web::{Created, Json, Query, Served, Visit};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// How long a code is good.
const CODE: SignedDuration = SignedDuration::from_mins(1);
/// How long a program that says it is an assistant's is known before anybody lets it in; and how long after the last time somebody
/// did, once nobody has it in any more.
const NEW: SignedDuration = SignedDuration::from_hours(24);
const UNUSED: SignedDuration = SignedDuration::from_hours(90 * 24);

/// The program of an assistant, for its id.
pub enum Client {}

pub(crate) fn base(cx: &Context) -> Result<String> {
    let accounts: Arc<roka_accounts::Accounts> = cx.shared()?;
    Ok(accounts.settings().public_url.clone())
}

/// What is told before anybody signs in: where the assistant finds the rest.
pub(crate) fn router() -> Router {
    Router::new()
        .route("/.well-known/oauth-protected-resource", axum_get(protected))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            axum_get(protected),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            axum_get(authorization),
        )
        .route("/api/oauth/token", axum_post(token))
}

/// For the description of the interface, of what OAuth 2.1 itself says how it looks.
pub(crate) fn described(which: &str) -> serde_json::Value {
    let answer = json!({"description": "As the standard has it.", "content": {"application/json": {"schema": {"type": "object"}}}});
    let mut all = json!({
        "operationId": format!("assistants.{which}"),
        "tags": ["assistants"],
        "responses": {"200": answer},
        "description": match which {
            "token" => "A code, or a token to renew by, for tokens (OAuth 2.1).",
            "resource" => "Who lets assistants in here (RFC 9728).",
            _ => "Where an assistant asks to be let in (RFC 8414).",
        },
    });
    if which == "token" {
        all["requestBody"] = json!({"required": true, "content": {"application/x-www-form-urlencoded": {"schema": {
            "type": "object",
            "required": ["grant_type", "client_id"],
            "properties": {
                "grant_type": {"type": "string", "enum": ["authorization_code", "refresh_token"]},
                "client_id": {"type": "string", "format": "uuid"},
                "code": {"type": "string"},
                "code_verifier": {"type": "string"},
                "redirect_uri": {"type": "string"},
                "refresh_token": {"type": "string"},
            },
        }}}});
        all["responses"]["400"] =
            json!({"description": "No: `error` says why, as OAuth names it."});
    }
    all
}

async fn protected(visit: Visit) -> Response {
    match base(visit.context()) {
        Ok(base) => axum::Json(json!({
            "resource": format!("{base}/mcp"),
            "authorization_servers": [base],
            "bearer_methods_supported": ["header"],
        }))
        .into_response(),
        Err(error) => roka_web::Problem(error).into_response(),
    }
}

async fn authorization(visit: Visit) -> Response {
    match base(visit.context()) {
        Ok(base) => axum::Json(json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/assistant/authorize"),
            "token_endpoint": format!("{base}/api/oauth/token"),
            "registration_endpoint": format!("{base}/api/oauth/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
        }))
        .into_response(),
        Err(error) => roka_web::Problem(error).into_response(),
    }
}

/// What else the standard has (RFC 7591: `grant_types`, `scope`, `logo_uri` and more) is let be, as it says: the answer tells what
/// the program gets.
#[derive(Deserialize, Schema)]
#[schema(open)]
pub(crate) struct Registering {
    /// What it calls itself; one that does not say is called by where it sends people back to.
    #[check(length = 1..=100)]
    client_name: Option<String>,
    /// Where the person is sent back with the code: https, or a loopback address of a program on his own machine.
    #[check(items = 1..=10)]
    redirect_uris: Vec<String>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Registered {
    client_id: Id<Client>,
    client_name: String,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: String,
    grant_types: Vec<String>,
    response_types: Vec<String>,
}

/// Where a code may be sent: to a site, or to a program on the person's own machine.
fn fits(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    url.fragment().is_none()
        && match url.scheme() {
            "https" => true,
            "http" => loopback,
            // A program's own scheme (`cursor://`, `com.example.app:/`): only that program opens it. What a browser runs or
            // reads itself is none.
            "javascript" | "data" | "file" | "vbscript" | "about" | "blob" | "ftp" | "ws"
            | "wss" => false,
            other => other.len() > 2,
        }
}

/// A program of an assistant says what it is: nobody signs in for that.
pub(crate) async fn register(
    visit: Visit,
    Json(input): Json<Registering>,
) -> Result<Created<Registered>> {
    let wrong = input.redirect_uris.iter().position(|u| !fits(u));
    if let Some(nth) = wrong {
        return Err(Refusal::invalid(vec![roka_core::Fault::new(
            format!("redirect_uris.{nth}"),
            "invalid",
        )])
        .into());
    }
    let uris = input.redirect_uris;
    let name = input.client_name.or_else(|| Some(goes_to(uris.first()?)));
    let name: String = name.unwrap_or_default().chars().take(100).collect();
    let id = visit
        .transaction_as("assistants.register", |tx| {
            let (name, uris) = (&name, &uris);
            async move {
                let id = tx.new_id::<Client>();
                tx.execute(
                    "INSERT INTO roka_mcp.client (id, name, redirect_uris, created_at) VALUES ($1, $2, $3, $4)",
                    &[&id, name, uris, &tx.now()],
                )
                .await?;
                tx.about("client", id);
                Ok(id)
            }
        })
        .await?;
    Ok(Created(Registered {
        client_id: id,
        client_name: name,
        redirect_uris: uris,
        token_endpoint_auth_method: "none".to_owned(),
        grant_types: vec!["authorization_code".to_owned(), "refresh_token".to_owned()],
        response_types: vec!["code".to_owned()],
    }))
}

#[derive(Deserialize, Schema)]
pub(crate) struct Asking {
    client_id: Id<Client>,
    #[check(length = 1..=2000)]
    redirect_uri: String,
    #[check(length = 43..=128)]
    code_challenge: String,
    /// S256: nothing else is taken.
    code_challenge_method: String,
    #[check(length = ..=500)]
    state: Option<String>,
}

#[derive(Record)]
struct ClientRow {
    name: String,
    redirect_uris: Vec<String>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Asked {
    /// Where what he says yes to goes: the host of the address, or the scheme of a program on his machine. This is what can be
    /// trusted to tell who asks; show it large.
    goes_to: String,
    /// What the program calls itself: it says so of itself, and nobody checked it.
    client_name: String,
    /// The tools it may be given: what each is for, and whether it changes something.
    tools: Vec<ToolSeen>,
}

#[derive(Serialize, Schema)]
pub(crate) struct ToolSeen {
    name: String,
    about: String,
    /// It changes something: he confirms each time in our pages.
    changes: bool,
}

async fn client_of(db: &Reader, asking: &Asking) -> Result<ClientRow> {
    check(
        asking.code_challenge_method == "S256",
        "challenge_method_unknown",
    )?;
    let client: Option<ClientRow> = db
        .maybe(
            "SELECT name, redirect_uris FROM roka_mcp.client WHERE id = $1",
            &[&asking.client_id],
        )
        .await?;
    let client = client.ok_or_else(|| roka_core::refuse("client_unknown"))?;
    check(
        client.redirect_uris.contains(&asking.redirect_uri),
        "redirect_unknown",
    )?;
    Ok(client)
}

/// What tells where a code goes: the host, or the scheme where it is a program's own (`cursor:`).
fn goes_to(uri: &str) -> String {
    match url::Url::parse(uri) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => {
            url.host_str().unwrap_or_default().to_owned()
        }
        Ok(url) => format!("{}:", url.scheme()),
        Err(_) => uri.to_owned(),
    }
}

/// What a program of an assistant asks for, for the page that asks the person.
pub(crate) async fn asked(db: Reader, Query(asking): Query<Asking>) -> Result<Json<Asked>> {
    db.account()?;
    let client = client_of(&db, &asking).await?;
    let served: Arc<Served> = db.shared()?;
    let server = served
        .server()
        .ok_or_else(|| anyhow::anyhow!("no interface"))?;
    let tools = server
        .endpoints()
        .iter()
        .filter_map(|e| {
            e.for_assistants().map(|about| ToolSeen {
                name: e.name().to_owned(),
                about: about.to_owned(),
                changes: !e.reads(),
            })
        })
        .collect();
    Ok(Json(Asked {
        goes_to: goes_to(&asking.redirect_uri),
        client_name: client.name,
        tools,
    }))
}

#[derive(Deserialize, Schema)]
pub(crate) struct Yes {
    /// The tools he gives it, by name.
    #[check(items = ..=500)]
    tools: Vec<String>,
    client_id: Id<Client>,
    #[check(length = 1..=2000)]
    redirect_uri: String,
    #[check(length = 43..=128)]
    code_challenge: String,
    code_challenge_method: String,
    #[check(length = ..=500)]
    state: Option<String>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Back {
    /// Where the page sends him, with the code.
    redirect: String,
}

/// He says yes, to these tools: the assistant's program gets a code at the address it gave.
pub(crate) async fn yes(tx: Tx, Json(input): Json<Yes>) -> Result<Json<Back>> {
    let me = tx.account()?;
    let asking = Asking {
        client_id: input.client_id,
        redirect_uri: input.redirect_uri,
        code_challenge: input.code_challenge,
        code_challenge_method: input.code_challenge_method,
        state: input.state,
    };
    client_of(&tx, &asking).await?;
    let served: Arc<Served> = tx.shared()?;
    let server = served
        .server()
        .ok_or_else(|| anyhow::anyhow!("no interface"))?;
    let known: Vec<&str> = server
        .endpoints()
        .iter()
        .filter(|e| e.for_assistants().is_some())
        .map(|e| e.name())
        .collect();
    if let Some(nth) = input
        .tools
        .iter()
        .position(|t| !known.contains(&t.as_str()))
    {
        return Err(Refusal::invalid(vec![roka_core::Fault::new(
            format!("tools.{nth}"),
            "unknown",
        )])
        .into());
    }
    let code = hex::encode(rand::random::<[u8; 32]>());
    tx.execute(
        "INSERT INTO roka_mcp.code (digest, client_id, account_id, redirect_uri, challenge, tools, until, said_in) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[&roka_accounts::digest(&code), &asking.client_id, &me, &asking.redirect_uri, &asking.code_challenge, &input.tools, &(tx.now() + CODE), &tx.caller().session],
    )
    .await?;
    tx.execute(
        "UPDATE roka_mcp.client SET let_in_at = $2 WHERE id = $1",
        &[&asking.client_id, &tx.now()],
    )
    .await?;
    tx.about("client", asking.client_id);
    let mut back = url::Url::parse(&asking.redirect_uri)?;
    back.query_pairs_mut().append_pair("code", &code);
    if let Some(state) = &asking.state {
        back.query_pairs_mut().append_pair("state", state);
    }
    Ok(Json(Back {
        redirect: back.to_string(),
    }))
}

#[derive(Record)]
struct Code {
    client_id: Uuid,
    account_id: Id<roka_core::Account>,
    redirect_uri: String,
    challenge: String,
    tools: Vec<String>,
    said_in: Vec<u8>,
    name: String,
}

/// What OAuth answers where it says no.
fn no(error: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(json!({ "error": error })),
    )
        .into_response()
}

/// A code for its tokens, or a token to renew by for new ones: form-encoded, as OAuth has it.
async fn token(visit: Visit, body: Bytes) -> Response {
    let form: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(&body).into_owned().collect();
    let said = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    let Ok(client) = said("client_id").parse::<Uuid>() else {
        return no("invalid_client");
    };
    let given = match said("grant_type") {
        "authorization_code" => by_code(&visit, client, &form).await,
        "refresh_token" => {
            let refresh = said("refresh_token").to_owned();
            visit
                .transaction_as("assistants.renew", |tx| {
                    let refresh = refresh.clone();
                    async move { roka_accounts::renew_assistant(&tx, &refresh, client).await }
                })
                .await
        }
        _ => return no("unsupported_grant_type"),
    };
    match given {
        Ok(Some(given)) => (
            [(header::CACHE_CONTROL, "no-store")],
            axum::Json(json!({
                "access_token": given.access,
                "token_type": "Bearer",
                "expires_in": roka_accounts::ACCESS.as_secs(),
                "refresh_token": given.refresh,
            })),
        )
            .into_response(),
        Ok(None) => no("invalid_grant"),
        Err(error) => roka_web::Problem(error).into_response(),
    }
}

async fn by_code(
    visit: &Visit,
    client: Uuid,
    form: &std::collections::HashMap<String, String>,
) -> Result<Option<roka_accounts::Given>> {
    let said = |name: &str| form.get(name).cloned().unwrap_or_default();
    let (code, verifier, redirect) = (said("code"), said("code_verifier"), said("redirect_uri"));
    if !(43..=128).contains(&verifier.len()) {
        return Ok(None);
    }
    visit
        .transaction_as("assistants.let_in", |tx| {
            let (code, verifier, redirect) = (code.clone(), verifier.clone(), redirect.clone());
            async move {
                // Good once: taken as it is read. Shown again, what it was taken for ends too (OAuth 2.1).
                let found: Option<Code> = tx
                    .maybe(
                        "WITH taken AS (UPDATE roka_mcp.code SET session_id = '00000000-0000-0000-0000-000000000000' WHERE digest = $1 AND until > $2 AND session_id IS NULL RETURNING *) SELECT t.client_id, t.account_id, t.redirect_uri, t.challenge, t.tools, t.said_in, c.name FROM taken t JOIN roka_mcp.client c ON c.id = t.client_id",
                        &[&roka_accounts::digest(&code), &tx.now()],
                    )
                    .await?;
                let Some(found) = found else {
                    tx.execute(
                        "DELETE FROM roka_accounts.session WHERE id = (SELECT session_id FROM roka_mcp.code WHERE digest = $1)",
                        &[&roka_accounts::digest(&code)],
                    )
                    .await?;
                    return Ok(None);
                };
                let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                if found.client_id != client || found.redirect_uri != redirect || found.challenge != challenge {
                    return Ok(None);
                }
                let said_in = found.said_in;
                let given = roka_accounts::let_in_assistant(&tx, (found.account_id, said_in), client, &found.name, &found.tools).await?;
                let Some(given) = given else { return Ok(None) };
                tx.execute(
                    "UPDATE roka_mcp.code SET session_id = $2 WHERE digest = $1",
                    &[&roka_accounts::digest(&code), &given.session],
                )
                .await?;
                Ok(Some(given))
            }
        })
        .await
}

/// Lets go of codes nobody took.
pub(crate) async fn forget_codes(due: Due) -> Result<()> {
    let cx = due.context();
    clear_out(cx, "roka_mcp.code", "until < $1", &[&cx.now()]).await?;
    Ok(())
}

/// Lets go of programs nobody let in within a day, and of those nobody has in any more, long after: anybody may say he is one, and
/// one that comes again says it again.
pub(crate) async fn forget_clients(due: Due) -> Result<()> {
    let cx = due.context();
    clear_out(
        cx,
        "roka_mcp.client",
        "CASE WHEN let_in_at IS NULL THEN created_at < $1 ELSE let_in_at < $2 END AND NOT EXISTS (SELECT FROM roka_mcp.code WHERE client_id = client.id) AND NOT EXISTS (SELECT FROM roka_accounts.session WHERE client_id = client.id)",
        &[&(cx.now() - NEW), &(cx.now() - UNUSED)],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_goes_to_a_site_or_to_a_program_on_the_persons_machine() {
        for fine in [
            "https://claude.ai/callback",
            "http://127.0.0.1:33418/cb",
            "http://localhost:8080/",
            "cursor://anysphere.cursor-retrieval/oauth",
        ] {
            assert!(fits(fine), "{fine}");
        }
        for wrong in [
            "http://evil.example.com/cb",
            "https://x.example/cb#frag",
            "javascript:alert(1)",
            "nonsense",
        ] {
            assert!(!fits(wrong), "{wrong}");
        }
    }

    #[test]
    fn the_challenge_is_that_of_the_standard() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
