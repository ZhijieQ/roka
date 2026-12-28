//! What an assistant is told before anybody signs in: who lets it in here.

use std::sync::Arc;

use axum::{
    Router,
    response::{IntoResponse, Response},
    routing::get,
};
use roka_core::{Context, Result};
use roka_web::Visit;
use serde_json::json;

pub(crate) fn base(cx: &Context) -> Result<String> {
    let accounts: Arc<roka_accounts::Accounts> = cx.shared()?;
    Ok(accounts.settings().public_url.clone())
}

pub(crate) fn router() -> Router {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(protected))
        .route("/.well-known/oauth-protected-resource/mcp", get(protected))
}

pub(crate) fn described() -> serde_json::Value {
    json!({
        "operationId": "assistants.resource",
        "responses": {"200": {"description": "As the standard has it.", "content": {"application/json": {"schema": {"type": "object"}}}}},
        "description": "Who lets assistants in here (RFC 9728).",
    })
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
