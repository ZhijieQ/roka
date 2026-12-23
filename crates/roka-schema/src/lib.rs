//! What a value looks like as JSON, and whether one is so: said once by its type, for what is sent, for the settings, for the tools
//! of an assistant. It knows nothing of a database.

mod edit;
mod fault;
mod schema;

pub use edit::Edit;
pub use fault::Fault;
#[doc(hidden)]
pub use schema::{ABOUT, OF, about, describe, in_place, is_nullable, limit, never_null};
pub use schema::{Format, Schema, Shape};
