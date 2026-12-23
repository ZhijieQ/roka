//! The description of the interface where the program runs: as JSON, and as a page to read it on and to ask an address from. In
//! development it is there for anybody; elsewhere only where the system says for whom ([`crate::App::interface`]).

use axum::{
    Router,
    http::header,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use roka_core::{Access, Refusal};
use roka_web::{Module, Problem, Served, Visit};

const PAGE: &str = include_str!("described.html");
/// Beside the page: none may hold a script of its own.
const SCRIPT: &str = include_str!("described.js");

pub(crate) fn module(access: Access) -> Module {
    let router = Router::new()
        .route("/api/openapi", get(|| async { Html(PAGE) }))
        .route(
            "/api/openapi.js",
            get(|| async { ([(header::CONTENT_TYPE, "text/javascript")], SCRIPT) }),
        )
        .route("/api/openapi.json", get(description));
    Module::new("interface").axum(access, router)
}

async fn description(visit: Visit) -> Response {
    let cx = visit.context();
    match cx
        .shared::<Served>()
        .ok()
        .and_then(|served| served.server())
    {
        Some(server) => axum::Json(server.describe(cx.name, cx.version)).into_response(),
        None => Problem::from(Refusal::new(503, "not_ready")).into_response(),
    }
}
