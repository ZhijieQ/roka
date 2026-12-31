//! What everything else in Roka stands on: who is calling, refusals, transactions with all that goes with them, the audit,
//! requests that come twice, permissions and what they say of each kind of data. It knows neither HTTP nor how somebody logs in.

extern crate self as roka;

mod adjust;
mod at_work;
mod audit;
mod bounds;
mod by;
mod caller;
mod clear;
mod closed;
mod cold;
mod context;
mod crowd;
mod day;
mod due;
mod error;
mod events;
mod export;
mod field;
mod form;
mod history;
mod id;
mod label;
mod language;
mod listing;
mod many;
mod meet;
mod memory;
mod once;
mod operation;
pub mod outside;
mod owing;
mod params;
mod part;
mod pass;
mod permission;
mod places;
pub mod proof;
mod record;
mod rights;
mod round;
mod rule;
mod run;
mod running;
mod secret;
mod sight;
mod system;
mod told;
mod tx;
mod warm;
mod when;
mod whenever;
mod which;
mod work_days;
mod zone;

pub use adjust::{AnySetting, OLD_DATA, SETTINGS_CHANGED, Setting, SettingGroup, Usual, Values};
pub use at_work::AtWork;
pub use audit::{Event, Outcome};
pub use bounds::{BOUNDS_CHANGED, BoundedBy, Bounds, GoesBy, Within};
pub use by::{By, ByGrant, ByRight, Over};
pub use caller::{Caller, Callers, CallersOf, Origin, RIGHTS_CHANGED, Way, rights_of};
pub use clear::clear_out;
pub use cold::{
    Anew, Behind, Blocks, GoesCold, MayBePressed, Place as PlaceInOrder, Resealed, Reshapes,
    Sought, ToPress, Way as InOrder, forget_in_blocks, pack as packs, seal_deleted,
    still_forgetting,
};
pub use context::{
    Along, Belonging, CalledAs, Comes, Context, GoesWith, Kind, Kinds, Moves, PartKind, Parts,
    Shared, WOKEN,
};
pub use day::day_in;
pub use due::{Dues, Listens, TaskDue};
pub use error::{Error, Refusal, Result, ResultExt, both, check, refuse};
pub use events::{CHANNEL, Events, Said, Topic};
pub use export::Exported;
pub use field::{FieldRule, Marked, Sealed, Seals, covered, hidden, sealed_place};
pub use form::{AskedForm, Asks, Form, Measured, New, Plan, Standing};
pub use history::{Happened, History, changed, said};
pub use id::{Account, Id, IsAccount};
pub use label::{Label, Named, Ref, Written};
pub use language::{asked as asked_languages, is_language};
pub use listing::{
    CURSOR_LASTS, Group, Groups, LONGEST_SEARCH, Leafing, ListAlong, ListQuery, Listing, LookedFor,
    MOST_COUNTED, Mostly, Names, Needs, OldInList, Page, SortBy, filter_parameter, parameter,
    written, wrong,
};
pub use listing::{LARGEST as LIST_LARGEST, USUAL as LIST_USUAL};
pub use meet::{
    Departure, Happening, Known, Leaves, Meetings, Meets, OneGroup, Question, Returns, Verified,
    WhoTheyAre,
};
pub use memory::{InMemory, Marks, Memory, OLDEST, Seen};
pub use once::Once;
pub use operation::{ATTACHING, Can, InList, LargestFile, Opened, Operation, Takes};
pub use owing::{Owed, Owing};
pub use params::Params;
#[doc(hidden)]
pub use part::{Begins, Came, Cut, PartAsked, Reads, RowsOf};
pub use pass::{Pass, PassKind, Passes, Vouched};
pub use permission::{
    Access, Grant, Held, HeldIn, PUBLIC, Permission, Place, PlaceAt, Reach, Role, RoleAt, RoleNow,
    SIGNED_IN, Scope, StandsFor,
};
pub use places::{PLACES_CHANGED, Places, Trees, places};
pub use record::{Column, Field, Kept, Lettered, NotOneOf, Ordered, Part, Pointer, Record, Single};
#[doc(hidden)]
pub use rights::{Rights, Sits};
pub use roka_database::Set;
pub use roka_macros::{Choice, Fields, Record, Schema, Single, migrations};
pub use round::{Due, Round};
#[doc(hidden)]
pub use rule::Way as WayTo;
pub use rule::{
    Asked, HangsOn, Moment, NamesAccount, NotHe, OwnerColumn, PlaceColumn, Points, ReachedBy,
    Resource, Rule, all, along, along_only, any, anyone, by_himself, having, may, may_anywhere,
    named_by, nobody, not, owned, through, through_only, unshared,
};
pub use run::{Action, Done, IfMatch, SentLive, Weighed};
pub use running::Running;
#[doc(hidden)]
pub use secret::{HIDDEN, SEALED, secret_of};
pub use secret::{Secret, hide};
pub use system::{SEATED, System};
pub use told::{Code, Tells, Told, WhyNot};
pub use tx::{
    BIN_CHANGED, Deleted, Did, InHistory, Key, MADE, MANAGE_BIN, Reader, Ruled, SAME, TAKE_BACK,
    Together, Topics, Tx, Unchecked, copy_is_behind,
};
pub use warm::{
    Before, GoesWarm, HasOld, MANAGE_OLD, NOTHING_MOVES, Old, PutAway, TOGETHER, WarmLink,
    hot_side, warm_side,
};
pub use when::When;
pub use whenever::{Watched, Whenever};
pub use which::Which;
pub use work_days::{
    Calendar, Clocks, FilledDay, Stretch, WORK_DAYS_CHANGED, WORK_HOURS, WORK_WEEK, WeekDay,
    WorkDays, WorkHours,
};
pub use zone::{ByZone, Zone, Zones, told_how};

pub use roka_schema::{Edit, Entry, Fault, Fields, Format, Schema, Shape};
pub use roka_values::{Clock, Decimal, Each, Money, Quantity, Rate, Rounding, Same, Serial, Units};

/// What the derives write; not for anybody else.
#[doc(hidden)]
pub mod __private {
    pub use crate::{
        Column, Field, Kept, NotOneOf, Ordered, Pointer, Record, Schema, Single,
        record::{BytesMut, IsNull, SqlError, Type},
    };
    pub use roka_database::{File, Param, Set};
    pub use roka_schema::{
        ABOUT, AMOUNT, ANSWERED_FOR, EMPTIES, Entry, Fields, IN, InRange, LABEL_OF, OF, OfItems,
        OfText, Sent, about, answered_for, describe, in_place, is_nullable, limit, never_null,
    };
    pub use serde;
    pub use serde_json::{Error as JsonError, Map, Value as Json, json};
    pub use tokio_postgres::{
        Error as PgError, Row,
        types::{FromSql, ToSql},
    };
    pub use uuid::Uuid;
}

/// The tables of this crate. They come before all others.
pub const MIGRATIONS: Set = roka_macros::migrations!("migrations", "roka");
