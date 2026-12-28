//! Tools for AI assistants (MCP): the routes a system says an assistant may be given, done as the person who let it in, with what
//! he may do. It comes in by OAuth 2.1 with PKCE, as MCP has it (`roka-oauth`); its credentials are sessions of the kind `assistant`. What changes
//! something waits for the person to confirm it in our pages.
//!
//! The protocol is written here, not taken from the official `rmcp`: an assistant here needs five methods (initialize, ping, the
//! notices, tools/list, tools/call) over plain POST, with its own login and no session of the protocol's; the tools are made from
//! the routes while the program runs, which `rmcp`'s typed tools do not help with, and it would bring its own sessions, macros and
//! JSON Schema library besides ours.

extern crate roka_core as roka;

mod mcp;
mod resource;
mod waiting;

pub use waiting::Waiting;

use std::time::Duration;

use roka_core::Round;
use roka_web::{Module, PUBLIC, SIGNED_IN, get, post};

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "mcp");

/// The door, and what waits for the person; `public_url` is where people open the system.
pub fn module(public_url: &str) -> Module {
    let challenge =
        format!("Bearer resource_metadata=\"{public_url}/.well-known/oauth-protected-resource\"");
    Module::new("assistants")
        .notices(&["roka.assistant.waiting"])
        .assistants_door(PUBLIC, mcp::router(), challenge)
        .axum(PUBLIC, resource::router())
        .describes("POST /mcp", mcp::described())
        .describes(
            "GET /.well-known/oauth-protected-resource",
            resource::described(),
        )
        .round(Round::every(
            Duration::from_hours(1),
            "assistants.forget_waiting",
            waiting::forget_old,
        ))
        .routes([
            get("/api/me/assistants/waiting", SIGNED_IN, waiting::mine).named("waiting"),
            post(
                "/api/me/assistants/waiting/{id}/confirm",
                SIGNED_IN,
                waiting::confirm,
            )
            .refuses(&["not_waiting", "tool_gone"])
            .named("confirm")
            .repeatable("what is confirmed is done once"),
            post(
                "/api/me/assistants/waiting/{id}/refuse",
                SIGNED_IN,
                waiting::refuse,
            )
            .always("what was begun is brought to its end")
            .refuses(&["not_waiting"])
            .named("refuse")
            .repeatable("what is refused once stays refused"),
        ])
}
