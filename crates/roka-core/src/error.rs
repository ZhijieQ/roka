use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_postgres::error::SqlState;

/// What is wrong with one field of what was sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// Such as `lines.0.quantity`.
    pub field: String,
    /// `required`, `invalid`, `too_long`, `too_short`, `too_large`, `too_small` or `unknown`.
    pub code: String,
    /// What was given there, where it is told to somebody who does not see it before him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
}

impl Fault {
    pub fn new(field: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            code: code.into(),
            given: None,
        }
    }
}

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
    /// When it can be asked again.
    #[serde(skip)]
    pub after: Option<Duration>,
    /// It passes: the same request sent again may go well, so it is not kept as the answer to it.
    #[serde(skip)]
    pub passes: bool,
    /// It was the answer to the same request before.
    #[serde(skip)]
    pub replayed: bool,
    /// It is in the audit already, where it has to be.
    #[serde(skip)]
    pub noted: bool,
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
    #[must_use]
    pub fn again_in(self, after: Duration) -> Self {
        Self {
            after: Some(after),
            passes: true,
            ..self
        }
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
            fault.given = Some(value.to_string());
        }
        self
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
            .try_for_each(|x| write!(f, ", {}: {}", x.field, x.code))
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
            Err(Refusal::invalid([one.faults, other.faults].concat()).into())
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
        Self::Failed(error.into())
    }
}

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
    pub fn is_noted(&self) -> bool {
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

    /// For a program that only wants to say what went wrong.
    pub fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Failed(error) => error,
            Self::Refused(no) => anyhow::anyhow!("{no}"),
        }
    }

    pub fn refusal(&self) -> Option<&Refusal> {
        match self {
            Self::Refused(no) => Some(no),
            Self::Failed(_) => None,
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
    fn unique_field(&self) -> Option<&str> {
        let Self::Failed(error) = self else {
            return None;
        };
        let said = error.chain().find_map(|e| {
            let ours = e.downcast_ref::<roka_database::Error>();
            ours.and_then(roka_database::Error::db)
                .or_else(|| e.downcast_ref::<tokio_postgres::Error>()?.as_db_error())
        })?;
        said.constraint()?
            .strip_prefix(said.table()?)?
            .strip_prefix('_')?
            .strip_suffix("_key")
    }

    /// Two transactions stood in each other's way, and the database ended this one: done again it goes well.
    pub fn collided(&self) -> bool {
        matches!(
            self.sql_state(),
            Some(&SqlState::T_R_DEADLOCK_DETECTED | &SqlState::T_R_SERIALIZATION_FAILURE)
        )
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

    /// The refusal for what was sent and the database cannot take: something that is there already, the id of something that is
    /// not, a text no text can be. Of what is there already it is told which field it is, where the index is named as PostgreSQL
    /// names that of one column that is `UNIQUE` (`warehouse_code_key` of the table `warehouse`: `code`).
    pub(crate) fn as_refusal(&self) -> Option<Refusal> {
        match self.sql_state()?.code() {
            "23505" => {
                let no = Refusal::conflict("already_exists");
                Some(match self.unique_field() {
                    Some(field) => no.at_field(field),
                    None => no,
                })
            }
            "23503" => Some(Refusal::new(422, "reference_unknown")),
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
    /// And what was given there, where the refusal is read by somebody who does not see what was sent:
    /// `product(tx, &sku).await.at_field("lines.0.sku").given(&sku)?`.
    fn given(self, value: impl std::fmt::Display) -> Result<T>;
}

impl<T> ResultExt<T> for Result<T> {
    fn if_exists(self, code: &str) -> Result<T> {
        self.map_err(|error| {
            if error.sql_state() == Some(&SqlState::UNIQUE_VIOLATION) {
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
    fn given(self, value: impl std::fmt::Display) -> Result<T> {
        self.map_err(|error| match error {
            Error::Refused(refusal) => refusal.given(value).into(),
            failed @ Error::Failed(_) => failed,
        })
    }
}
