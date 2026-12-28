//! What a value looks like as JSON, and whether one is so: said once by its type, for what is sent, for the settings, for the tools
//! of an assistant. It knows nothing of a database.

mod edit;
mod fault;
mod fields;
mod schema;

pub use edit::Edit;
pub use fault::Fault;
pub use fields::{Entry, Fields, Holds, MayBeLeftOut, Sent};
#[doc(hidden)]
pub use schema::{
    ABOUT, AMOUNT, ANSWERED_FOR, EMPTIES, IN, InRange, LABEL_OF, OF, OfItems, OfText, about,
    answered_for, describe, in_place, is_nullable, limit, never_null,
};
pub use schema::{Format, Schema, Shape};
