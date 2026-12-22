//! Tools for AI assistants (MCP): the routes a system says an assistant may be given, done as the person who let it in, with what
//! he may do. It comes in by OAuth 2.1 with PKCE, as MCP has it; its credentials are sessions of the kind `assistant`. What changes
//! something waits for the person to confirm it in our pages.
//!
//! The protocol is written here, not taken from the official `rmcp`: an assistant here needs five methods (initialize, ping, the
//! notices, tools/list, tools/call) over plain POST, with its own login and no session of the protocol's; the tools are made from
//! the routes while the program runs, which `rmcp`'s typed tools do not help with, and it would bring its own sessions, macros and
//! JSON Schema library besides ours.

extern crate roka_core as roka;

mod mcp;
mod oauth;
mod waiting;

pub use oauth::Client;
pub use waiting::Waiting;

use std::time::Duration;

use roka_web::{Module, PUBLIC, SIGNED_IN, get, post};

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Migrations = roka_core::migrations!("migrations", "mcp");

/// The door, the letting in, and what waits for the person; `public_url` is where people open the system.
pub fn module(public_url: &str) -> Module {
    let challenge = format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
        public_url.trim_end_matches('/')
    );
    Module::new("assistants")
        .notices(&["roka.assistant.waiting"])
        .assistants_door(PUBLIC, mcp::router(), challenge)
        .axum(PUBLIC, oauth::router())
        .every(
            Duration::from_mins(10),
            "assistants.forget_codes",
            oauth::forget_codes,
        )
        .every(
            Duration::from_hours(1),
            "assistants.forget_clients",
            oauth::forget_clients,
        )
        .every(
            Duration::from_hours(1),
            "assistants.forget_waiting",
            waiting::forget_old,
        )
        .routes([
            post("/api/oauth/register", PUBLIC, oauth::register)
                .named("register")
                .repeatable("it is known twice, and what nobody lets in is let go of"),
            get("/api/oauth/authorize", SIGNED_IN, oauth::asked).named("asked"),
            post("/api/oauth/authorize", SIGNED_IN, oauth::yes)
                .named("yes")
                .repeatable("a code more, good once, does no harm"),
            get("/api/me/assistants/waiting", SIGNED_IN, waiting::mine).named("waiting"),
            post(
                "/api/me/assistants/waiting/{id}/confirm",
                SIGNED_IN,
                waiting::confirm,
            )
            .named("confirm")
            .repeatable("what is confirmed is done once"),
            post(
                "/api/me/assistants/waiting/{id}/refuse",
                SIGNED_IN,
                waiting::refuse,
            )
            .named("refuse")
            .repeatable("what is refused once stays refused"),
        ])
}
