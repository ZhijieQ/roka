use std::time::Duration;

use roka_schema::{Fault, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio_postgres::error::SqlState;
use uuid::Uuid;

use crate::told::{Tells, WhyNot};

/// An answer that is a no: the caller can do something about it, or has no right to what it asked for. The code is for programs;
/// what a person reads is up to the pages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    /// Why it is not allowed: `no_permission`, `out_of_scope`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The permission that is missing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub permission: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<Fault>,
    /// What is told with the code, by name: what a page puts into its words for it. Which ones is said where the code is
    /// ([`crate::Code::tells`]).
    #[serde(default, skip_serializing_if = "Tells::is_empty")]
    pub values: Tells,
    /// Why not by the rights of the others by whose he could do it, where that is something else: he stands in for somebody.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<WhyNot>,
    /// What it is about, where the code speaks of several things: each as the code has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<Json>,
    /// When it can be asked again.
    #[serde(skip)]
    pub after: Option<Duration>,
    /// It passes: the same request sent again may go well, so it is not kept as the answer to it.
    #[serde(skip)]
    pub passes: bool,
    /// What another system said, where it is that one that refused: for who runs this one (the log, what stopped), and never answered.
    #[serde(skip)]
    pub said: String,
    /// It was the answer to the same request before.
    #[serde(skip)]
    pub replayed: bool,
    /// It is in the audit already, where it has to be.
    #[serde(skip)]
    pub noted: bool,
    /// What was named and not found: a kind of record, and these of it. Which of them are there and out of his sight goes into the
    /// audit once he has his answer ([`Refusal::unseen`]).
    #[serde(skip)]
    pub unseen: Option<Box<(&'static str, Vec<Uuid>)>>,
}

impl Refusal {
    pub fn new(status: u16, code: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            ..Self::default()
        }
    }
    pub fn not_signed_in() -> Self {
        Self::new(401, "not_signed_in")
    }
    /// Also the answer about what is there but not for the caller: it is told the same as when there is nothing.
    pub fn not_found() -> Self {
        Self::new(404, "not_found")
    }
    /// The same answer about records named by their ids, by who looked for them by a query of his own: that he asked for one that
    /// is there and not for him is then in the audit, as where Roka looks for them. Of an id that nothing has there is no line.
    pub fn unseen(kind: &'static str, ids: impl IntoIterator<Item = Uuid>) -> Self {
        Self {
            unseen: Some(Box::new((kind, ids.into_iter().collect()))),
            ..Self::not_found()
        }
    }
    /// He has to show anew that it is he: the pages ask him for it, and send the same again.
    pub fn confirmation_required() -> Self {
        Self::new(401, "confirmation_required").passing()
    }
    pub fn not_allowed(reason: &str, permission: &str) -> Self {
        Self {
            reason: reason.to_owned(),
            permission: permission.to_owned(),
            ..Self::new(403, "not_allowed")
        }
    }
    /// What was sent is not what it has to be. Nothing was tried, so it can be sent again put right.
    pub fn invalid(faults: Vec<Fault>) -> Self {
        Self {
            faults,
            passes: true,
            ..Self::new(422, "input_invalid")
        }
    }
    pub fn conflict(code: impl Into<String>) -> Self {
        Self::new(409, code)
    }
    /// Which things it is about: whoever is told can do something about each.
    pub fn about(self, things: impl IntoIterator<Item = impl Serialize>) -> Result<Self> {
        let each = things.into_iter().map(serde_json::to_value);
        Ok(Self {
            about: each.collect::<Result<_, _>>()?,
            ..self
        })
    }
    /// Tells this too, for a page to put into its words: `refuse("over_the_limit").with("left", left)`. Whoever is refused reads it:
    /// nothing he does not see.
    pub fn with(mut self, name: &str, value: impl Serialize) -> Error {
        match serde_json::to_value(value) {
            Ok(value) => {
                self.values.insert(name.to_owned(), value);
                self.into()
            }
            Err(error) => anyhow::Error::from(error)
                .context(format!("{name}, told with {}", self.code))
                .into(),
        }
    }
    /// Why it cannot be done, and why not by the rights of others.
    pub(crate) fn because(status: u16, (why, others): (WhyNot, Vec<WhyNot>)) -> Self {
        Self {
            values: why.values,
            others,
            ..Self::new(status, why.code)
        }
    }
    #[must_use]
    pub fn again_in(self, after: Duration) -> Self {
        Self {
            after: Some(after),
            passes: true,
            ..self
        }
    }
    /// Its faults, for where it goes and they stay: each has what was told with its code.
    fn faults_alone(self) -> Vec<Fault> {
        let mut faults = self.faults;
        for one in faults.iter_mut().filter(|one| one.code == self.code) {
            one.values = self.values.clone();
        }
        faults
    }
    /// About this field of what was sent: a page says it there.
    #[must_use]
    pub fn at_field(mut self, field: &str) -> Self {
        self.faults.push(Fault::new(field, self.code.clone()));
        self
    }
    /// What was given at the field said last: who gets to see the refusal may not see what was sent, as with a message of another
    /// system that waits for a person.
    #[must_use]
    pub fn given(mut self, value: impl std::fmt::Display) -> Self {
        if let Some(fault) = self.faults.last_mut() {
            // No text the database keeps can have that one in it.
            fault.given = Some(value.to_string().replace('\0', ""));
        }
        self
    }
    /// What another system said by which it refused, or came to nothing.
    #[must_use]
    pub fn as_said(self, said: impl std::fmt::Display) -> Self {
        Self {
            said: said.to_string(),
            ..self
        }
    }
    #[must_use]
    pub fn passing(self) -> Self {
        Self {
            passes: true,
            ..self
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "refused: {} {}", self.status, self.code)?;
        for more in [&self.reason, &self.permission] {
            if !more.is_empty() {
                write!(f, " {more}")?;
            }
        }
        self.faults
            .iter()
            .try_for_each(|x| write!(f, ", {}: {}", x.field, x.code))?;
        if !self.said.is_empty() {
            write!(f, " ({})", self.said)?;
        }
        Ok(())
    }
}

/// Why something came to nothing: it was refused, or the program failed at it. `?` makes the second of any other error.
#[derive(Debug)]
pub enum Error {
    Refused(Box<Refusal>),
    Failed(anyhow::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A refusal of the business: 422 with this code.
pub fn refuse(code: impl Into<String>) -> Error {
    Refusal::new(422, code).into()
}

/// Refuses with this code where something does not hold.
pub fn check(holds: bool, code: &str) -> Result<()> {
    if holds { Ok(()) } else { Err(refuse(code)) }
}

/// Both, or what is wrong with either: where two fields are looked at one after the other, he who filled them in hears of both.
pub fn both<A, B>(one: Result<A>, other: Result<B>) -> Result<(A, B)> {
    match (one, other) {
        (Ok(one), Ok(other)) => Ok((one, other)),
        (Err(Error::Refused(one)), Err(Error::Refused(other)))
            if !one.faults.is_empty() && !other.faults.is_empty() =>
        {
            Err(Refusal::invalid([one.faults_alone(), other.faults_alone()].concat()).into())
        }
        // What the program failed at comes first: a refusal beside it may be only what came of that.
        (Err(failed @ Error::Failed(_)), _) | (_, Err(failed @ Error::Failed(_))) => Err(failed),
        (Err(no), _) | (_, Err(no)) => Err(no),
    }
}

impl From<Refusal> for Error {
    fn from(no: Refusal) -> Self {
        Self::Refused(Box::new(no))
    }
}
impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(error: E) -> Self {
        // One that went through what knows only of errors is a refusal still.
        match error.into().downcast::<Carried>() {
            Ok(Carried(no)) => Self::Refused(no),
            Err(error) => Self::Failed(error),
        }
    }
}

/// A refusal on its way through what knows only of errors ([`Error::into_anyhow`]).
#[derive(Debug)]
struct Carried(Box<Refusal>);

impl std::fmt::Display for Carried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Carried {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(no) => no.fmt(f),
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl Error {
    /// Whether it is in the audit already, where it has to be.
    pub(crate) fn is_noted(&self) -> bool {
        self.refusal().is_some_and(|no| no.noted)
    }
    #[must_use]
    pub(crate) fn noted(self) -> Self {
        match self {
            Self::Refused(mut no) => {
                no.noted = true;
                Self::Refused(no)
            }
            failed @ Self::Failed(_) => failed,
        }
    }

    /// For what knows only of errors: a program that wants to say what went wrong, a stream. Made an [`Error`] again, a refusal is one
    /// as before.
    pub fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Failed(error) => error,
            Self::Refused(no) => Carried(no).into(),
        }
    }

    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Refused(no) => Some(no),
            Self::Failed(_) => None,
        }
    }
    /// Tells this too, as [`Refusal::with`]; what is no refusal stays what it is.
    #[must_use]
    pub fn with(self, name: &str, value: impl Serialize) -> Self {
        match self {
            Self::Refused(no) => no.with(name, value),
            failed @ Self::Failed(_) => failed,
        }
    }
    /// The refusal it is, also one the database says of what was sent; what is none stays what it is.
    pub(crate) fn into_refusal(self) -> Result<Refusal> {
        match (self.as_refusal(), self) {
            (Some(no), _) => Ok(no),
            (None, Self::Refused(no)) => Ok(*no),
            (None, failed @ Self::Failed(_)) => Err(failed),
        }
    }

    /// Says what was being done, for whoever reads the log.
    #[must_use]
    pub fn doing(self, what: impl FnOnce() -> String) -> Self {
        match self {
            Self::Failed(error) => Self::Failed(error.context(what())),
            no @ Self::Refused(_) => no,
        }
    }

    /// The code PostgreSQL gave, where it was the database.
    pub fn sql_state(&self) -> Option<&SqlState> {
        let Self::Failed(error) = self else {
            return None;
        };
        error.chain().find_map(|e| {
            e.downcast_ref::<roka_database::Error>()
                .and_then(roka_database::Error::code)
                .or_else(|| e.downcast_ref::<tokio_postgres::Error>()?.code())
                .or_else(|| e.downcast_ref::<Earlier>()?.state.as_ref())
        })
    }

    /// The field of which no two may have the same, by the name of the index that says so.
    /// Which column is there already, where it is one alone. The database tells it by its detail, `Key (code)=(a7) already exists.`,
    /// in whatever language it speaks; it says none of a column this program may not read.
    pub(crate) fn unique_field(&self) -> Option<&str> {
        let said = self.said_by_database()?;
        let (before, _) = said.detail()?.split_once(")=(")?;
        let (_, field) = before.split_once('(')?;
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        field.chars().all(plain).then_some(field)
    }

    /// The table it is about, where the database says so.
    pub(crate) fn table(&self) -> Option<String> {
        let said = self.said_by_database()?;
        Some(format!("{}.{}", said.schema()?, said.table()?))
    }
    fn said_by_database(&self) -> Option<&tokio_postgres::error::DbError> {
        let Self::Failed(error) = self else {
            return None;
        };
        error.chain().find_map(|e| {
            let ours = e.downcast_ref::<roka_database::Error>();
            ours.and_then(roka_database::Error::db)
                .or_else(|| e.downcast_ref::<tokio_postgres::Error>()?.as_db_error())
        })
    }

    /// Two transactions stood in each other's way, and the database ended this one, or an upgrade changed a table under it: done
    /// again it goes well.
    pub fn collided(&self) -> bool {
        let Self::Failed(error) = self else {
            return false;
        };
        error.chain().any(|e| {
            e.downcast_ref::<roka_database::Error>()
                .is_some_and(roka_database::Error::is_well_again)
                || e.downcast_ref::<Earlier>().is_some_and(|e| e.collided)
        })
    }

    /// What is to be done first of a record this came to lock.
    pub(crate) fn first(&self) -> Option<&crate::owing::First> {
        match self {
            Self::Failed(error) => error.downcast_ref(),
            Self::Refused(_) => None,
        }
    }

    /// The database could not be reached or went away meanwhile: done again in a moment it may go well. Whether it was committed
    /// before that nobody knows; the same request with its key tells.
    pub fn is_database_away(&self) -> bool {
        let Self::Failed(error) = self else {
            return false;
        };
        error.chain().any(|e| {
            e.downcast_ref::<roka_database::Error>()
                .is_some_and(roka_database::Error::is_away)
                || e.downcast_ref::<tokio_postgres::Error>()
                    .is_some_and(roka_database::is_away)
        })
    }

    /// The disk of the database is full.
    pub fn is_out_of_room(&self) -> bool {
        self.sql_state() == Some(&SqlState::DISK_FULL)
    }

    /// Somebody else held on to what was to be changed for longer than is waited: done again in a moment it may go well.
    pub fn is_held_up(&self) -> bool {
        self.sql_state() == Some(&SqlState::LOCK_NOT_AVAILABLE)
    }

    /// The refusal for what was sent and the database cannot take: something that is there already, the id of something that is
    /// not, a text no text can be. Of what is there already it is told which field it is, where one alone has to be another.
    pub(crate) fn as_refusal(&self) -> Option<Refusal> {
        match self.sql_state()?.code() {
            "23505" => {
                let no = Refusal::conflict("already_exists");
                Some(match self.unique_field() {
                    Some(field) => no.at_field(field),
                    None => no,
                })
            }
            // Two that may not be beside each other (a room twice at the same time): `EXCLUDE USING gist (…)`.
            "23P01" => Some(Refusal::conflict("already_exists")),
            "23503" => Some(Refusal::new(422, "reference_unknown")),
            crate::SEATED => Some(crate::caller::seated()),
            "22021" | "22P05" => Some(Refusal::new(422, "input_invalid")),
            _ => None,
        }
    }
}

/// A statement that was sent after another failed in the same transaction fails too: it is told as that one, which is what went
/// wrong.
#[derive(Debug)]
pub(crate) struct Earlier {
    pub state: Option<SqlState>,
    pub collided: bool,
    pub said: String,
}

impl std::fmt::Display for Earlier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (a statement before it)", self.said)
    }
}
impl std::error::Error for Earlier {}

pub trait ResultExt<T> {
    /// Refuses with a code of one's own (409) where the database says that something is there already.
    fn if_exists(self, code: &str) -> Result<T>;
    /// Refuses with a code of one's own (422) where what was asked for is not there to him: something he named in what he sent,
    /// not what he asked for by its address.
    fn if_missing(self, code: &str) -> Result<T>;
    /// Says of a refusal which field of what was sent it is about: `check(fits, "mobile_invalid").at_field("mobile")?`.
    fn at_field(self, field: &str) -> Result<T>;
    /// Tells this with the code: `check(asked <= left, "over_the_limit").with("left", left)?`.
    fn with(self, name: &str, value: impl Serialize) -> Result<T>;
    /// And what was given there, where the refusal is read by somebody who does not see what was sent:
    /// `product(tx, &sku).await.at_field("lines.0.sku").given(&sku)?`.
    fn given(self, value: impl std::fmt::Display) -> Result<T>;
}

impl<T> ResultExt<T> for Result<T> {
    fn if_exists(self, code: &str) -> Result<T> {
        self.map_err(|error| {
            let there = [&SqlState::UNIQUE_VIOLATION, &SqlState::EXCLUSION_VIOLATION];
            if error
                .sql_state()
                .is_some_and(|state| there.contains(&state))
            {
                Refusal::conflict(code).into()
            } else {
                error
            }
        })
    }
    fn if_missing(self, code: &str) -> Result<T> {
        self.map_err(|error| match error {
            Error::Refused(refusal) if refusal.status == 404 => crate::refuse(code),
            other @ (Error::Refused(_) | Error::Failed(_)) => other,
        })
    }
    fn at_field(self, field: &str) -> Result<T> {
        self.map_err(|error| match error {
            Error::Refused(refusal) => refusal.at_field(field).into(),
            failed @ Error::Failed(_) => failed,
        })
    }
    fn with(self, name: &str, value: impl Serialize) -> Result<T> {
        self.map_err(|error| error.with(name, value))
    }
    fn given(self, value: impl std::fmt::Display) -> Result<T> {
        self.map_err(|error| match error {
            Error::Refused(refusal) => refusal.given(value).into(),
            failed @ Error::Failed(_) => failed,
        })
    }
}

impl Schema for WhyNot {
    fn schema() -> Json {
        json!({"type": "object", "title": "WhyNot", "required": ["code"], "additionalProperties": false, "properties": {
            "code": {"type": "string"},
            "values": {"type": "object", "description": "What is told with the code, by name; left out where that is nothing."}
        }})
    }
}

impl Schema for Refusal {
    fn schema() -> Json {
        json!({"type": "object", "title": "Refusal", "required": ["status", "code"], "additionalProperties": false, "properties": {
            "status": {"type": "integer", "minimum": 400, "maximum": 599},
            "code": {"type": "string", "description": "What is not right, for a program."},
            "reason": {"type": "string", "description": "Why it is not allowed, where that is it."},
            "permission": {"type": "string", "description": "The permission that is missing."},
            "faults": {"type": "array", "description": "What is wrong, field by field.", "items": {"type": "object", "required": ["field", "code"], "additionalProperties": false, "properties": {
                "field": {"type": "string"},
                "code": {"type": "string"},
                "given": {"type": "string"},
                "values": {"type": "object", "description": "What is told with the code."}
            }}},
            "values": {"type": "object", "description": "What is told with the code, by name."},
            "others": {"type": "array", "description": "Why not by the rights of others by whose he could do it.", "items": WhyNot::schema()},
            "about": {"type": "array", "description": "Which things it is about, where the code speaks of several.", "items": {"type": "object"}}
        }})
    }
}
