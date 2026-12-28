#![allow(
    clippy::wildcard_enum_match_arm,
    reason = "a value of JSON is asked whether it is of one kind, and all others are the rest"
)]

extern crate roka_core as roka;

mod kept;
mod listed;
mod path;
mod schemas;
mod serve;
#[cfg(test)]
mod tests;
mod value;
mod wrong;

pub use listed::{Directories, Directory, List, Listed, SCIM, forget};

use roka_core::{Happening, Permission, Role};
use roka_web::Module;

pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "directory");

pub const SEND: Permission = Permission::new(
    "directory.send",
    "Send the people and the groups of the firm's directory here",
);

pub const DIRECTORY: Role = Role::new("directory", "The firm's directory", &[SEND]).for_programs();

#[derive(Clone, Copy, Debug)]
pub struct Changed;

impl Happening for Changed {
    const NAME: &'static str = "directory.changed";
}

pub fn module(public_url: &str) -> Module {
    let module = Module::new("directory")
        .role(DIRECTORY)
        .tells::<Changed>()
        .axum(SEND, serve::router(public_url));
    serve::described()
        .into_iter()
        .fold(module, |module, (address, operation)| {
            module.describes(address, operation)
        })
}
