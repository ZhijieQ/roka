//! What everything else in Roka stands on: who is calling, refusals, transactions with all that goes with them, the audit,
//! requests that come twice, permissions and what they say of each kind of data. It knows neither HTTP nor how somebody logs in.

extern crate self as roka;

mod adjust;
mod audit;
mod caller;
mod context;
mod day;
mod edit;
mod error;
mod events;
mod field;
mod history;
mod id;
mod keep;
mod listing;
mod meet;
mod memory;
mod migrations;
mod once;
mod operation;
mod params;
mod permission;
mod record;
mod rule;
mod run;
mod schema;
mod tx;
mod when;
mod which;
mod words;
mod words_of_roka;
mod work_days;
mod written;
mod zone;

pub use adjust::{AnySetting, SETTINGS_CHANGED, Setting, Usual, Values};
pub use audit::{Event, Outcome};
pub use caller::{Caller, Callers, CallersOf, Origin, Way};
pub use context::{Along, Context, Kind, Kinds, PartKind, Parts, Shared, WOKEN};
pub use day::day_in;
pub use edit::Edit;
pub use error::{Error, Fault, Refusal, Result, ResultExt, both, check, refuse};
pub use events::{CHANNEL, Events, Said, Topic};
pub use field::{FieldRule, Sealed, covered, hidden, sealed_place};
pub use history::{Happened, History, changed, said};
pub use id::{Account, Id};
pub use keep::let_old_go;
pub use listing::{ListQuery, Listing, Needs, Page};
pub use meet::{Departure, Happening, Leaves, Meetings, Meets, Question, Verified};
pub use memory::OLDEST;
pub use migrations::Migrations;
pub use once::Once;
pub use operation::{Can, Opened, Operation};
pub use params::Params;
pub use permission::{
    Access, Grant, Held, HeldIn, PLACES_CHANGED, PUBLIC, Permission, Place, PlaceAt, Places, Reach,
    Role, RoleNow, SIGNED_IN, Scope, Tree, places,
};
pub use record::{Column, Field, NotOneOf, Ordered, Part, Record, Single};
pub use roka_macros::{Choice, Record, Schema, migrations};
pub use rule::{
    Asked, OwnerColumn, PlaceColumn, Points, Resource, Rule, all, along, along_only, any, anyone,
    having, may, may_anywhere, nobody, not, owned, through, through_only,
};
pub use run::{Action, Done, IfMatch};
pub use schema::{Format, Schema, Shape};
pub use tx::{Key, Reader, Tx, Unchecked};
pub use when::When;
pub use which::Which;
pub use words::{Text, Words, asked as asked_languages, is_language};
pub use work_days::{Calendar, WORK_DAYS_CHANGED, WORK_WEEK, WeekDay, WorkDays};
pub use written::To;
pub use zone::{ByZone, Zone, Zones};

pub use roka_values::{Clock, Decimal, Each, Money, Quantity, Rate, Round, Same, Units};

/// What the derives write; not for anybody else.
#[doc(hidden)]
pub mod __private {
    pub use crate::{
        Column, Field, Migrations, NotOneOf, Record, Schema, Single,
        record::{BytesMut, IsNull, SqlError, Type},
        schema::{describe, limit},
    };
    pub use roka_database::{File, Param, Set};
    pub use serde;
    pub use serde_json::{Map, Value as Json, json};
    pub use tokio_postgres::{
        Error as PgError, Row,
        types::{FromSql, ToSql},
    };
    pub use uuid::Uuid;
}

/// The tables of this crate. They come before all others.
pub const MIGRATIONS: Migrations = roka_macros::migrations!("migrations", "roka");
