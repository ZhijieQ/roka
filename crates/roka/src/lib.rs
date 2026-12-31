//! Roka: a backend framework on PostgreSQL. A system made with it says what data it has, what may be done with it and by whom,
//! and the routes that do it; accounts, permissions, the audit, requests that come twice, tasks in the background, the order of
//! starting and stopping and the commands come with it.
//! ```no_run
//! use roka::prelude::*;
//! fn main() -> std::process::ExitCode {
//!     App::new("shop", env!("CARGO_PKG_VERSION"))
//!         .migrations(migrations!("migrations"))
//!         .module(Module::new("hello").routes([get("/api/hello", PUBLIC, hello)]))
//!         .run()
//! }
//! async fn hello(_: Reader) -> Result<Json<String>> {
//!     Ok(Json("hello".to_owned()))
//! }
//! ```

extern crate self as roka;

mod adjust;
mod app;
mod at;
#[cfg(feature = "programs")]
pub mod beside;
mod bin;
mod client;
mod clock;
mod commands;
mod described;
mod gathered;
mod given_up;
#[cfg(feature = "programs")]
mod groups;
#[cfg(feature = "grpc")]
pub mod grpc;
mod identify;
mod indexes;
mod known;
mod late;
#[cfg(feature = "mail")]
mod letters;
mod looked_up;
mod machines;
mod old;
pub mod outside;
pub mod partners;
mod parts;
mod present;
#[cfg(feature = "profiling")]
mod profile_file;
#[cfg(feature = "profiling")]
mod profiling;
mod program;
#[cfg(feature = "programs")]
pub mod programs;
mod proof;
mod reset;
mod rewrap;
mod rounds;
mod seats;
mod seed;
mod settings;
mod since;
mod tables;
pub mod tokens;
pub mod visitor;
mod watch;
mod which;
mod work;
mod work_days;

pub use adjust::{MANAGE_SETTINGS, SettingChanged, SettingsThere};
pub use app::{App, Command, Making, WithApp};
pub use commands::Tables;
pub use commands::password_from_stdin;
pub use given_up::MANAGE_TASKS;
pub use looked_up::READ_AUDIT;
pub use machines::MANAGE_MACHINES;
pub use old::{AUDIT_WARM_AFTER, DATABASE_MOST, HOURS as OLD_HOURS, WARM};
#[cfg(feature = "profiling")]
pub use profiling::Allocator;
pub use program::{Fits, Program};
pub use reset::{RESET, WasReset};
pub use rewrap::Resealed;
pub use roka_web::LOOK_AFTER_SYSTEM;
pub use seats::TRY_OUT;
pub use seed::{Filled, Putting, Seeded, Seeding};
pub use settings::{Env, EnvSetting, Environment, Login, Settings};
pub use watch::{
    CONNECTIONS, DISK_DAYS, DISK_LEFT, ENDS, ERRORS_LEAST, ERRORS_SHARE, REPLICA, SIGN_TO,
    TRANSACTION, WAITS, WATCHING,
};
pub use work_days::MANAGE_WORK_DAYS;

#[cfg(feature = "mail")]
pub use letters::address_bounced;
pub use roka_accounts as accounts;
#[cfg(feature = "cache")]
pub use roka_cache as cache;
pub use roka_calls as calls;
pub use roka_core as core;
#[cfg(feature = "directory")]
pub use roka_directory as directory;
#[cfg(feature = "files")]
pub use roka_files as files;
#[cfg(feature = "graphql")]
pub use roka_graphql as graphql;
#[cfg(feature = "hooks")]
pub use roka_hooks as hooks;
#[cfg(feature = "mail")]
pub use roka_mail as mail;
#[cfg(feature = "assistants")]
pub use roka_mcp as assistants;
pub use roka_notices as notices;
#[cfg(feature = "provider")]
pub use roka_oauth as provider;
pub use roka_permissions as permissions;
#[cfg(feature = "sources")]
pub use roka_sources as sources;
#[cfg(feature = "streams")]
pub use roka_streams as streams;
pub use roka_tasks as tasks;
pub use roka_web as web;
pub use roka_words as words;

/// What a system needs to write its modules: `use roka::prelude::*;`.
pub mod prelude {
    pub use crate::{App, Env as _, EnvSetting, WithApp as _};
    pub use jiff::{
        SignedDuration, Timestamp,
        civil::{Date, Time, Weekday},
    };
    pub use roka_accounts::{Departure, Leaves, Manage as _, Returns, Verified};
    #[cfg(feature = "cache")]
    pub use roka_cache::{Cache as _, Cached, Forget as _};
    pub use roka_core::__private::ToSql;
    pub use roka_core::{
        Account, Action, Asks, Caller, Choice, Code, Column, Context, Decimal, Due, Each, Edit,
        Error, FieldRule, Fields, Form, Happening, Id, InHistory, IsAccount, Label, ListAlong,
        ListQuery, Listing, MADE, Marked, Money, New, Opened, Operation, OwnerColumn, Page, Part,
        Permission, Place, PlaceColumn, Quantity, Question, Rate, Reader, Record, Ref, Refusal,
        Resource, Result, ResultExt, Role, Round, Rounding, Rule, Same, Schema, Scope, Sealed,
        Secret, Serial, Setting, Single, Told, Topic, Tx, Units, When, Whenever, Which, all, along,
        along_only, any, anyone, both, by_himself, check, covered, day_in, having, hidden, may,
        may_anywhere, migrations, named_by, nobody, not, owned, refuse, through, through_only,
        unshared,
    };
    #[cfg(feature = "files")]
    pub use roka_files::{Attach as _, File, Kept as _};
    #[cfg(feature = "mail")]
    pub use roka_mail::{Mail, SendMail as _};
    pub use roka_notices::{Notice, Notify as _};
    pub use roka_permissions::{Permit as _, nobody_holds};
    #[cfg(feature = "streams")]
    pub use roka_streams::{Ear, Message, Say as _};
    pub use roka_tasks::{
        About, Deadline, Enqueue as _, Job, Lane, Length, ReadDeadlines as _, Remains,
        SetDeadline as _, Task,
    };
    pub use roka_web::{
        Created, Found, Glance, Json, Lookout, Module, PUBLIC, Path, Query, Reminder, Report,
        Route, SIGNED_IN, Said, Trouble, Visit, delete, get, list, operation, patch, post, put,
    };
    pub use roka_words::Text;
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::{Value, json};
}

/// What the derives and `migrations!` write.
#[doc(hidden)]
pub use roka_core::__private;
