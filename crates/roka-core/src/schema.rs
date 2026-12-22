//! What things look like as JSON, once for the check of what comes in and for what is said of it outside.

use jiff::{
    Timestamp,
    civil::{Date, DateTime, Time},
};
use roka_values::Money;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::Fault;

/// Says what a type looks like, in JSON Schema. `#[derive(Schema)]` writes it for a struct; a type with a form of its own says it
/// itself, in the words [`Shape`] knows.
pub trait Schema {
    /// It may be left out.
    const OPTIONAL: bool = false;
    fn schema() -> Json;
}

/// Puts a limit on a schema; on that of what is in an `Option`.
pub fn limit(schema: &mut Json, key: &str, value: Json) {
    let inner = match schema.get_mut("anyOf").and_then(|any| any.get_mut(0)) {
        Some(inner) => inner,
        None => schema,
    };
    if let Some(all) = inner.as_object_mut() {
        all.insert(key.to_owned(), value);
    }
}
pub fn describe(schema: &mut Json, doc: &str) {
    if !doc.is_empty()
        && let Some(all) = schema.as_object_mut()
    {
        all.insert("description".to_owned(), doc.into());
    }
}

macro_rules! plain {
    ($($ty:ty: $schema:tt),* $(,)?) => {$(
        impl Schema for $ty {
            fn schema() -> Json {
                json!($schema)
            }
        }
    )*};
}
plain! {
    bool: {"type": "boolean"},
    i16: {"type": "integer", "format": "int16", "minimum": (i16::MIN), "maximum": (i16::MAX)},
    i32: {"type": "integer", "format": "int32", "minimum": (i32::MIN), "maximum": (i32::MAX)},
    i64: {"type": "integer", "format": "int64"},
    u16: {"type": "integer", "minimum": 0, "maximum": (u16::MAX)},
    u32: {"type": "integer", "minimum": 0, "maximum": (u32::MAX)},
    u64: {"type": "integer", "minimum": 0},
    usize: {"type": "integer", "minimum": 0},
    f32: {"type": "number", "format": "float"},
    f64: {"type": "number", "format": "double"},
    String: {"type": "string"},
    Uuid: {"type": "string", "format": "uuid"},
    Timestamp: {"type": "string", "format": "date-time"},
    Date: {"type": "string", "format": "date"},
    DateTime: {"type": "string", "format": "local-date-time"},
    Time: {"type": "string", "format": "local-time"},
    Json: {},
    (): {"type": "null"},
}

impl Schema for Money {
    fn schema() -> Json {
        json!({"type": "object", "title": "Money", "required": ["amount", "currency"], "additionalProperties": false, "properties": {
            "amount": {"type": "integer", "format": "int64", "description": "In the smallest unit of the currency: 12.50 EUR is 1250."},
            "currency": {"type": "string", "format": "currency", "description": "ISO 4217."}
        }})
    }
}
impl Schema for roka_values::Quantity {
    fn schema() -> Json {
        json!({"type": "object", "title": "Quantity", "required": ["amount", "unit"], "additionalProperties": false, "properties": {
            "amount": roka_values::Decimal::schema(),
            "unit": {"type": "string", "format": "unit", "description": "A unit of this system."}
        }})
    }
}
impl Schema for roka_values::Same {
    fn schema() -> Json {
        json!({"type": "object", "title": "Same", "description": "So much of one unit is so much of another.", "required": ["this", "is"], "additionalProperties": false, "properties": {
            "this": roka_values::Quantity::schema(),
            "is": roka_values::Quantity::schema()
        }})
    }
}
impl Schema for roka_values::Decimal {
    fn schema() -> Json {
        json!({"type": "string", "title": "Decimal", "pattern": "^-?[0-9]+(\\.[0-9]+)?$", "description": "A decimal of at most 28 digits, exactly as it is written: 12.50."})
    }
}
impl Schema for roka_values::Rate {
    fn schema() -> Json {
        json!({"type": "string", "title": "Rate", "pattern": "^[0-9]+(\\.[0-9]+)?$", "description": "How much one whole unit of a currency is worth in another, as a decimal: 0.9234."})
    }
}
impl Schema for roka_values::Each {
    fn schema() -> Json {
        json!({"type": "array", "title": "Each", "description": "One value for each currency it is used in.", "items": Money::schema()})
    }
}
impl Schema for crate::Refusal {
    fn schema() -> Json {
        json!({"type": "object", "title": "Refusal", "required": ["status", "code"], "additionalProperties": false, "properties": {
            "status": {"type": "integer", "minimum": 400, "maximum": 599},
            "code": {"type": "string", "description": "What is not right, for a program."},
            "reason": {"type": "string", "description": "Why it is not allowed, where that is it."},
            "permission": {"type": "string", "description": "The permission that is missing."},
            "faults": {"type": "array", "description": "What is wrong, field by field.", "items": {"type": "object", "required": ["field", "code"], "additionalProperties": false, "properties": {
                "field": {"type": "string"},
                "code": {"type": "string"},
                "given": {"type": "string"}
            }}}
        }})
    }
}
impl<T: Schema> Schema for Option<T> {
    const OPTIONAL: bool = true;
    fn schema() -> Json {
        json!({"anyOf": [T::schema(), {"type": "null"}]})
    }
}
impl<T: Schema> Schema for Vec<T> {
    fn schema() -> Json {
        json!({"type": "array", "items": T::schema()})
    }
}
impl<T: Schema> Schema for Box<T> {
    const OPTIONAL: bool = T::OPTIONAL;
    fn schema() -> Json {
        T::schema()
    }
}
impl<T: Schema> Schema for std::collections::BTreeMap<String, T> {
    fn schema() -> Json {
        json!({"type": "object", "additionalProperties": T::schema()})
    }
}

/// What a text has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Uuid,
    Timestamp,
    Date,
    DateTime,
    Time,
    Currency,
    /// The name of a unit ([`roka_values::is_unit`]).
    Unit,
    /// An address mail can be sent to: something, an @ and a domain, without blanks. Whether it is there only a letter tells.
    Email,
}

impl Format {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "uuid" => Self::Uuid,
            "date-time" => Self::Timestamp,
            "date" => Self::Date,
            "local-date-time" => Self::DateTime,
            "local-time" => Self::Time,
            "currency" => Self::Currency,
            "unit" => Self::Unit,
            "email" => Self::Email,
            _ => return None,
        })
    }
    pub fn fits(self, text: &str) -> bool {
        match self {
            Self::Uuid => text.parse::<Uuid>().is_ok(),
            Self::Timestamp => text.parse::<Timestamp>().is_ok(),
            Self::Date => text.parse::<Date>().is_ok(),
            Self::DateTime => text.parse::<DateTime>().is_ok(),
            Self::Time => text.parse::<Time>().is_ok(),
            Self::Currency => text.len() == 3 && text.bytes().all(|b| b.is_ascii_uppercase()),
            Self::Unit => roka_values::is_unit(text),
            Self::Email => {
                let plain = !text
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "<>,;:\"()[]\\".contains(c));
                let parts = text.rsplit_once('@');
                plain
                    && text.len() <= 254
                    && parts.is_some_and(|(name, domain)| {
                        !name.is_empty()
                            && !name.contains('@')
                            && domain.contains('.')
                            && domain.split('.').all(|part| !part.is_empty())
                    })
            }
        }
    }
}

/// A schema made ready to check by: made once, when the program starts. It knows as much of JSON Schema as [`Schema`] says.
#[derive(Clone, Debug)]
pub enum Shape {
    Any,
    Null,
    Bool,
    Integer {
        least: Option<i64>,
        most: Option<i64>,
    },
    Number {
        least: Option<f64>,
        most: Option<f64>,
    },
    Text {
        least: usize,
        most: Option<usize>,
        format: Option<Format>,
        one_of: Vec<String>,
    },
    List {
        of: Box<Self>,
        least: usize,
        most: Option<usize>,
    },
    Map(Box<Self>),
    Object(Vec<Member>),
    Maybe(Box<Self>),
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub required: bool,
    pub shape: Shape,
}

impl Shape {
    /// What it does not understand is a mistake of who wrote the schema, told when the program starts.
    pub fn new(schema: &Json) -> Result<Self, String> {
        let number = |key: &str| schema.get(key).and_then(Json::as_i64);
        let count = |key: &str| {
            schema
                .get(key)
                .and_then(Json::as_u64)
                .and_then(|n| usize::try_from(n).ok())
        };
        if let Some(any) = schema.get("anyOf").and_then(Json::as_array) {
            return match any.as_slice() {
                [inner, null] if null.get("type") == Some(&json!("null")) => {
                    Ok(Self::Maybe(Box::new(Self::new(inner)?)))
                }
                _ => Err(format!("anyOf is only for what may be null: {schema}")),
            };
        }
        let Some(kind) = schema.get("type") else {
            return Ok(Self::Any);
        };
        Ok(match kind.as_str().unwrap_or_default() {
            "null" => Self::Null,
            "boolean" => Self::Bool,
            "integer" => Self::Integer {
                least: number("minimum"),
                most: number("maximum"),
            },
            "number" => Self::Number {
                least: schema.get("minimum").and_then(Json::as_f64),
                most: schema.get("maximum").and_then(Json::as_f64),
            },
            "string" => {
                let format = schema.get("format").and_then(Json::as_str);
                let known = format.and_then(Format::named);
                if let (Some(format), None) = (format, known) {
                    return Err(format!("there is no format {format:?}"));
                }
                let one_of = schema.get("enum").and_then(Json::as_array);
                let one_of = one_of.into_iter().flatten().filter_map(Json::as_str);
                Self::Text {
                    least: count("minLength").unwrap_or(0),
                    most: count("maxLength"),
                    format: known,
                    one_of: one_of.map(str::to_owned).collect(),
                }
            }
            "array" => Self::List {
                of: Box::new(Self::new(schema.get("items").unwrap_or(&Json::Null))?),
                least: count("minItems").unwrap_or(0),
                most: count("maxItems"),
            },
            "object" => match schema.get("properties").and_then(Json::as_object) {
                None => Self::Map(Box::new(Self::new(
                    schema.get("additionalProperties").unwrap_or(&Json::Null),
                )?)),
                Some(properties) => {
                    let required = schema.get("required").and_then(Json::as_array);
                    let needs =
                        |name: &str| required.is_some_and(|all| all.iter().any(|r| r == name));
                    let member = |(name, inner): (&String, &Json)| {
                        Ok(Member {
                            name: name.clone(),
                            required: needs(name),
                            shape: Self::new(inner).map_err(|e| format!("{name}: {e}"))?,
                        })
                    };
                    Self::Object(
                        properties
                            .iter()
                            .map(member)
                            .collect::<Result<_, String>>()?,
                    )
                }
            },
            other => return Err(format!("there is no type {other:?}")),
        })
    }

    /// All that is wrong with a value, each with the way to it.
    pub fn check(&self, value: &Json) -> Vec<Fault> {
        let mut faults = Vec::new();
        self.look(value, &mut String::new(), &mut faults);
        faults
    }

    fn look(&self, value: &Json, at: &mut String, faults: &mut Vec<Fault>) {
        /// One that sends a thousand things wrong needs no thousand answers.
        const MOST: usize = 50;
        if faults.len() >= MOST {
            return;
        }
        let mut wrong = |code: &str| faults.push(Fault::new(at.clone(), code));
        match (self, value) {
            (Self::Any, _)
            | (Self::Maybe(_) | Self::Null, Json::Null)
            | (Self::Bool, Json::Bool(_)) => {}
            (Self::Maybe(inner), _) => inner.look(value, at, faults),
            (Self::Integer { least, most }, Json::Number(n)) => match n.as_i64() {
                // Above what an i64 holds it is for a u64, whose limits are its own.
                None if n.is_u64() && most.is_none() => {}
                None => wrong("invalid"),
                Some(n) if least.is_some_and(|least| n < least) => wrong("too_small"),
                Some(n) if most.is_some_and(|most| n > most) => wrong("too_large"),
                Some(_) => {}
            },
            (Self::Number { least, most }, Json::Number(n)) => {
                let n = n.as_f64().unwrap_or(f64::NAN);
                if least.is_some_and(|least| n < least) {
                    wrong("too_small");
                } else if most.is_some_and(|most| n > most) {
                    wrong("too_large");
                }
            }
            (
                Self::Text {
                    least,
                    most,
                    format,
                    one_of,
                },
                Json::String(text),
            ) => {
                if text.contains('\0') || (!one_of.is_empty() && !one_of.contains(text)) {
                    wrong("invalid");
                } else if *least > 0 && text.trim().is_empty() {
                    wrong("required"); // blanks say nothing
                } else if format.is_some_and(|format| !format.fits(text)) {
                    wrong("invalid");
                } else {
                    // Bytes first: most texts are told by them alone.
                    let long =
                        most.is_some_and(|most| text.len() > most && text.chars().count() > most);
                    if long {
                        wrong("too_long");
                    } else if text.trim().chars().take(*least).count() < *least {
                        wrong("too_short");
                    }
                }
            }
            (Self::List { of, least, most }, Json::Array(all)) => {
                if all.len() < *least {
                    wrong(if all.is_empty() {
                        "required"
                    } else {
                        "too_short"
                    });
                } else if most.is_some_and(|most| all.len() > most) {
                    wrong("too_long");
                } else {
                    for (i, one) in all.iter().enumerate() {
                        within(at, &i.to_string(), |at| of.look(one, at, faults));
                    }
                }
            }
            (Self::Map(of), Json::Object(all)) => {
                for (name, one) in all {
                    within(at, name, |at| of.look(one, at, faults));
                }
            }
            (Self::Object(members), Json::Object(all)) => {
                for member in members {
                    within(at, &member.name, |at| match all.get(&member.name) {
                        Some(Json::Null)
                            if member.required
                                && !matches!(
                                    member.shape,
                                    Self::Maybe(_) | Self::Any | Self::Null
                                ) =>
                        {
                            faults.push(Fault::new(at.clone(), "required"));
                        }
                        Some(one) => member.shape.look(one, at, faults),
                        None if member.required => faults.push(Fault::new(at.clone(), "required")),
                        None => {}
                    });
                }
                // Mostly all that were sent are known: then their number says so.
                if all.len() > members.iter().filter(|m| all.contains_key(&m.name)).count() {
                    for name in all
                        .keys()
                        .filter(|name| !members.iter().any(|m| m.name == **name))
                    {
                        within(at, name, |at| {
                            faults.push(Fault::new(at.clone(), "unknown"))
                        });
                    }
                }
            }
            (
                Self::Null
                | Self::Bool
                | Self::Integer { .. }
                | Self::Number { .. }
                | Self::Text { .. }
                | Self::List { .. }
                | Self::Map(_)
                | Self::Object(_),
                _,
            ) => wrong("invalid"),
        }
    }

    /// What came as words (a query, a path) as the JSON it stands for: a number where one belongs. What fits nothing stays a
    /// text, and is told by [`Shape::check`].
    pub fn from_words(&self, words: &[(String, String)]) -> Json {
        let mut all = Map::new();
        let members = match self {
            Self::Object(members) => members.as_slice(),
            Self::Any
            | Self::Null
            | Self::Bool
            | Self::Integer { .. }
            | Self::Number { .. }
            | Self::Text { .. }
            | Self::List { .. }
            | Self::Map(_)
            | Self::Maybe(_) => &[],
        };
        for (name, word) in words {
            let shape = members.iter().find(|m| m.name == *name).map(|m| &m.shape);
            let value = shape.map_or_else(|| word.clone().into(), |s| s.from_word(word));
            all.insert(name.clone(), value);
        }
        Json::Object(all)
    }

    pub fn from_word(&self, word: &str) -> Json {
        let text = || Json::from(word);
        match self {
            Self::Maybe(inner) if !word.is_empty() => inner.from_word(word),
            Self::Maybe(_) => Json::Null,
            Self::Integer { .. } => word.parse::<i64>().map_or_else(|_| text(), Json::from),
            Self::Number { .. } => word.parse::<f64>().map_or_else(|_| text(), Json::from),
            Self::Bool => word.parse::<bool>().map_or_else(|_| text(), Json::from),
            Self::List { of, .. } => word.split(',').map(|w| of.from_word(w)).collect(),
            Self::Any | Self::Null | Self::Text { .. } | Self::Map(_) | Self::Object(_) => text(),
        }
    }
}

fn within(at: &mut String, name: &str, look: impl FnOnce(&mut String)) {
    let len = at.len();
    if len > 0 {
        at.push('.');
    }
    at.push_str(name);
    look(at);
    at.truncate(len);
}
