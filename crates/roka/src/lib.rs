//! Roka: a backend framework on PostgreSQL. A system made with it says what data it has, what may be done with it and by whom,
//! and the routes that do it; accounts, permissions, the audit, requests that come twice, tasks in the background, the order of
//! starting and stopping and the commands come with it.
//!
//! ```no_run
//! use roka::prelude::*;
//!
//! fn main() -> std::process::ExitCode {
//!     App::new("shop", env!("CARGO_PKG_VERSION"))
//!         .migrations(migrations!("migrations"))
//!         .module(Module::new("hello").routes([get("/api/hello", PUBLIC, hello)]))
//!         .run()
//! }
//!
//! async fn hello(_: Reader) -> Result<Json<String>> {
//!     Ok(Json("hello".to_owned()))
//! }
//! ```

extern crate self as roka;

mod adjust;
mod app;
mod commands;
mod given_up;
mod identify;
mod indexes;
mod known;
#[cfg(feature = "mail")]
mod letters;
mod looked_up;
pub mod partners;
mod parts;
#[cfg(feature = "profiling")]
mod profiling;
mod program;
mod rewrap;
mod rounds;
mod settings;
mod work_days;

pub use adjust::MANAGE_SETTINGS;
pub use app::{App, Command};
pub use commands::migrate_at;
pub use given_up::MANAGE_TASKS;
pub use looked_up::READ_AUDIT;
#[cfg(feature = "profiling")]
pub use profiling::Allocator;
pub use program::Program;
pub use rewrap::{Resealed, rewrap, sealed_by_older};
pub use settings::{EnvSetting, Environment, Login, Settings};
pub use work_days::MANAGE_WORK_DAYS;

#[cfg(feature = "mail")]
pub use letters::address_bounced;
pub use roka_accounts as accounts;
#[cfg(feature = "cache")]
pub use roka_cache as cache;
pub use roka_calls as calls;
pub use roka_core as core;
#[cfg(feature = "files")]
pub use roka_files as files;
#[cfg(feature = "hooks")]
pub use roka_hooks as hooks;
#[cfg(feature = "mail")]
pub use roka_mail as mail;
#[cfg(feature = "assistants")]
pub use roka_mcp as assistants;
pub use roka_notices as notices;
pub use roka_permissions as permissions;
#[cfg(feature = "streams")]
pub use roka_streams as streams;
pub use roka_tasks as tasks;
pub use roka_web as web;

/// What a system needs to write its modules: `use roka::prelude::*;`.
pub mod prelude {
    pub use crate::{App, EnvSetting};
    pub use jiff::{
        SignedDuration, Timestamp,
        civil::{Date, Time, Weekday},
    };
    pub use roka_accounts::{Departure, Leaves, Manage as _, Verified};
    #[cfg(feature = "cache")]
    pub use roka_cache::{Cache as _, Cached, Forget as _};
    pub use roka_core::__private::ToSql;
    pub use roka_core::{
        Account, Action, Caller, Choice, Column, Context, Decimal, Each, Edit, Error, FieldRule,
        Happening, Id, ListQuery, Listing, Money, Opened, Operation, OwnerColumn, Page, Part,
        Permission, Place, PlaceColumn, Quantity, Question, Rate, Reader, Record, Refusal,
        Resource, Result, ResultExt, Role, Round, Rule, Same, Schema, Scope, Sealed, Setting, Text,
        Topic, Tx, Units, When, Which, all, along, along_only, any, anyone, both, check, covered,
        day_in, having, hidden, may, may_anywhere, migrations, nobody, not, owned, refuse, through,
        through_only,
    };
    #[cfg(feature = "files")]
    pub use roka_files::{Attach as _, File, Kept as _};
    #[cfg(feature = "mail")]
    pub use roka_mail::{Mail, SendMail as _};
    pub use roka_notices::{Notice, Notify as _};
    pub use roka_permissions::Permit as _;
    #[cfg(feature = "streams")]
    pub use roka_streams::{Ear, Message, Say as _};
    pub use roka_tasks::{About, Enqueue as _, Job, Lane, Task};
    pub use roka_web::{
        Created, Json, Module, PUBLIC, Path, Query, Reply, Report, Route, SIGNED_IN, Visit, delete,
        get, list, patch, post, put,
    };
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::{Value, json};
}

/// What the derives and `migrations!` write.
#[doc(hidden)]
pub use roka_core::__private;
