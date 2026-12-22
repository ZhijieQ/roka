//! The interface over HTTP. A [`Route`] is registered once, with who it is for and the function that answers it; from that come
//! the check of who is calling, of what he may do and of what he sent, the answer to a request that comes twice, the audit, and
//! the OpenAPI description.

mod argument;
mod around;
mod coming;
mod door;
mod endpoint;
mod handler;
mod live;
mod module;
mod openapi;
mod problem;
mod reply;
mod route;
mod serve;
mod server;
mod visit;

pub use argument::{Argument, Described, Incoming, Upload};
pub use around::cookie;
pub use axum::{
    Json,
    extract::{Path, Query},
};
pub use endpoint::{Asked, Endpoint};
pub use handler::{Act, Handler, Look, Report};
pub use module::{Check, Export, FileType, Job, Module, Personal, SHARE, Shareable, Told};
pub use openapi::openapi;
pub use problem::Problem;
pub use reply::{Created, Output, Reply};
pub use roka_core::{PUBLIC, SIGNED_IN};
pub use route::{Route, delete, get, list, patch, post, put};
pub use serve::serve;
pub use server::{COOKIE, Identify, Proof, Served, Server, Settings};
pub use visit::Visit;
