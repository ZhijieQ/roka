//! The interface over HTTP. A [`Route`] is registered once, with who it is for and the function that answers it; from that come
//! the check of who is calling, of what he may do and of what he sent, the answer to a request that comes twice, the audit, and
//! the OpenAPI description.

extern crate roka_core as roka;

mod argument;
mod around;
mod codes;
mod coming;
mod doing;
mod door;
mod endpoint;
mod form;
mod glance;
mod handler;
mod limits;
mod line;
mod live;
mod lookout;
mod module;
mod often;
mod old;
mod openapi;
mod problem;
mod put_together;
mod quiet;
mod remind;
mod reply;
mod route;
mod serve;
mod server;
mod visit;
mod within;

pub use argument::{Argument, Described, Incoming, Streamed, Upload};
pub use around::{Answered, cookie};
pub use axum::{
    Json,
    body::Body,
    extract::{Path, Query},
};
pub use coming::Waits;
pub use doing::{Does, Sent, operation};
pub use endpoint::Endpoint;
pub use glance::{Glance, glances};
pub use handler::{Act, Handler, InParts, Look, Report};
pub use live::{APART, LiveAnswers};
pub use lookout::{Found, LOOK_AFTER_SYSTEM, Lookout, Said, Trouble};
pub use module::{
    Brought, Check, Export, FileType, Module, Personal, Plain, SHARE, Shareable, Told,
};
pub use openapi::{COMMON, OF_MODULES, refused};
pub use problem::Problem;
pub use put_together::Rows;
pub use quiet::KEPT;
pub use remind::{Condition, Reminder, Reminding, ToSay};
pub use reply::{Created, Output, Reply};
pub use roka_core::{PUBLIC, SIGNED_IN};
pub use route::{Route, ask, delete, get, list, patch, post, put};
pub use serve::{Comes, serve};
pub use server::{COOKIE, Identify, Needed, Proof, Served, Server, Settings, Takes};
pub use visit::Visit;
pub use within::{Another, Asked, Came};

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "web");

/// Takes away what is over of how often each caller asked for what.
pub async fn prune(cx: &roka_core::Context) -> roka_core::Result<()> {
    roka_core::clear_out(cx, "roka_web.asked", "until < $1", &[&cx.now()]).await?;
    Ok(())
}
