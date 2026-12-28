//! What is told before anybody signs in: where everything is, by the names the standards have (OpenID Connect Discovery, RFC 8414).

use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use roka_core::Result;
use roka_web::{Problem, Visit};
use serde_json::{Map, Value, json};

use crate::{asking::base, clients::any_system, keys, who::SCOPES};

/// What serves assistants alone, where no system is there yet; and all of it.
async fn server(visit: &Visit, assistants: bool) -> Result<Option<Value>> {
    let systems = {
        let db = visit.reader().await?;
        any_system(&db).await?
    };
    if !assistants && !systems {
        return Ok(None);
    }
    let base = base(visit.context())?;
    let mut said = json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/api/oauth/sign-in"),
        "token_endpoint": format!("{base}/api/oauth/token"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "authorization_response_iss_parameter_supported": true,
    });
    let mut add = |more: Value| {
        let more: Map<String, Value> = serde_json::from_value(more)?;
        if let Some(all) = said.as_object_mut() {
            all.extend(more);
        }
        Ok::<_, roka_core::Error>(())
    };
    if assistants {
        add(json!({"registration_endpoint": format!("{base}/api/oauth/register")}))?;
    }
    if systems {
        add(json!({
            "jwks_uri": format!("{base}/api/oauth/jwks"),
            "userinfo_endpoint": format!("{base}/api/oauth/userinfo"),
            "end_session_endpoint": format!("{base}/api/oauth/sign-out"),
            "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
            "scopes_supported": SCOPES,
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
            "claims_supported": ["iss", "sub", "aud", "exp", "iat", "auth_time", "nonce", "sid", "name", "email", "email_verified", "groups", "group_ids", "roles"],
            "prompt_values_supported": ["none", "login", "consent", "select_account"],
            "claims_parameter_supported": false,
            "request_parameter_supported": false,
            "request_uri_parameter_supported": false,
            "backchannel_logout_supported": true,
            "backchannel_logout_session_supported": true,
        }))?;
    }
    Ok(Some(said))
}

fn said(answer: Result<Option<Value>>, fresh: u32) -> Response {
    match answer {
        Ok(Some(said)) => {
            let cache = format!("public, max-age={fresh}");
            ([(header::CACHE_CONTROL, cache)], axum::Json(said)).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => Problem(error).into_response(),
    }
}

/// So long where everything is may be kept, in seconds.
const FRESH: u32 = 300;

pub(crate) async fn configuration(visit: Visit) -> Response {
    said(server(&visit, false).await, FRESH)
}

pub(crate) async fn with_assistants(visit: Visit) -> Response {
    said(server(&visit, true).await, FRESH)
}

pub(crate) async fn jwks(visit: Visit) -> Response {
    let answer = async {
        let db = visit.reader().await?;
        match any_system(&db).await? {
            true => keys::shown(&db).await.map(Some),
            false => Ok(None),
        }
    };
    said(answer.await, keys::FRESH)
}

/// For the description of the interface, of what the standards themselves say how it looks.
pub(crate) fn described(name: &str, about: &str, form: &[&str]) -> Value {
    let answer = json!({"description": "As the standard has it.", "content": {"application/json": {"schema": {"type": "object"}}}});
    let mut all = json!({
        "operationId": name,
        "responses": {"200": answer},
        "description": about,
    });
    if !form.is_empty() {
        let fields = form
            .iter()
            .map(|one| ((*one).to_owned(), json!({"type": "string"})));
        let fields: Map<String, Value> = fields.collect();
        all["x-always"] = true.into();
        all["requestBody"] = json!({"required": true, "content": {"application/x-www-form-urlencoded": {"schema": {
            "type": "object",
            "properties": fields,
        }}}});
        all["responses"]["400"] =
            json!({"description": "No: `error` says why, as OAuth names it."});
    }
    all
}

/// The same of what a form brings: it goes on with what an address goes on with, and alters nothing by itself.
pub(crate) fn described_as_a_form(name: &str) -> Value {
    let mut all = described_as_a_way(name, "The same by a form.", &[]);
    all["x-always"] = true.into();
    all
}

/// The same of an address that a browser is sent to.
pub(crate) fn described_as_a_way(name: &str, about: &str, query: &[&str]) -> Value {
    let query = query.iter().map(
        |one| json!({"name": one, "in": "query", "required": false, "schema": {"type": "string"}}),
    );
    json!({
        "operationId": name,
        "description": about,
        "parameters": query.collect::<Vec<_>>(),
        "responses": {"303": {"description": "On to a page of ours, or back with an answer."}},
    })
}
