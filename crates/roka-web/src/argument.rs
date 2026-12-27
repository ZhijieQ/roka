use axum::{
    Json,
    extract::{Path, Query},
    http::{HeaderMap, header},
};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Body;
use bytes::Bytes;
use roka_core::{Fault, ListQuery, Refusal, Result, Schema, Shape};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// A request, as the arguments of a handler are read from it.
#[derive(Clone, Debug, Default)]
pub struct Incoming {
    /// What stood in the address for `{id}`.
    pub path: Vec<(String, String)>,
    pub query: Vec<(String, String)>,
    pub headers: HeaderMap,
    pub body: Bytes,
    /// The body as it comes, where the route takes it so ([`Upload`]): it is not read into memory first.
    pub(crate) stream: Arc<Mutex<Option<Body>>>,
    /// The answer has something secret in it.
    pub(crate) shown_once: bool,
}

/// What is said of a route in the OpenAPI description, by its arguments.
#[derive(Clone, Debug, Default)]
pub struct Described {
    /// The names in braces in its address.
    pub names: Vec<String>,
    pub parameters: Vec<Value>,
    pub body: Option<Value>,
    /// The body is taken as it comes, not read whole first.
    pub streamed: bool,
    /// All of the answer can be had as a file too (`Accept: text/csv`).
    pub exported: bool,
    /// It lists by what is behind the question mark, page by page.
    pub lists: bool,
}

/// Something a handler takes out of a request. What it looks like is worked out once, when the program starts.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be taken out of a request",
    note = "after `Tx` or `Reader` a handler takes `Path<T>`, `Query<T>`, `Json<T>` or `ListQuery`, with `#[derive(Deserialize, Schema)]` on T"
)]
pub trait Argument: Send + Sized + 'static {
    type Plan: Send + Sync + 'static;
    fn plan(described: &mut Described) -> Result<Self::Plan, String>;
    fn take(plan: &Self::Plan, from: &Incoming) -> Result<Self>;
}

fn read<T: DeserializeOwned>(shape: &Shape, mut value: Value) -> Result<T> {
    let faults = shape.check(&value);
    if !faults.is_empty() {
        return Err(Refusal::invalid(faults).into());
    }
    shape.cut_times(&mut value);
    serde_json::from_value(value).map_err(|error| {
        // Only a type that reads itself more strictly than its schema says.
        tracing::debug!(%error, "input");
        Refusal::invalid(vec![Fault::new("", "invalid")]).into()
    })
}

/// The body.
impl<T: DeserializeOwned + Schema + Send + 'static> Argument for Json<T> {
    type Plan = Shape;

    fn plan(described: &mut Described) -> Result<Shape, String> {
        if described.body.is_some() {
            return Err("it takes the body twice".to_owned());
        }
        let schema = T::schema();
        let shape = Shape::new(&schema)?;
        described.body = Some(schema);
        Ok(shape)
    }

    fn take(shape: &Shape, from: &Incoming) -> Result<Self> {
        let kind = from.headers.get(header::CONTENT_TYPE);
        let kind = kind.and_then(|v| v.to_str().ok()).unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        if !kind.eq_ignore_ascii_case("application/json") {
            return Err(Refusal::new(415, "not_json").into());
        }
        let body = serde_json::from_slice(&from.body);
        let body = body.map_err(|_| Refusal::new(400, "malformed"))?;
        read(shape, body).map(Self)
    }
}

/// The parameters behind the question mark, each by its name.
impl<T: DeserializeOwned + Schema + Send + 'static> Argument for Query<T> {
    type Plan = Shape;

    fn plan(described: &mut Described) -> Result<Shape, String> {
        let schema = T::schema();
        let shape = Shape::new(&schema)?;
        let Shape::Object { members, .. } = &shape else {
            return Err("Query takes a struct".to_owned());
        };
        for member in members {
            described.parameters.push(json!({
                "name": member.name, "in": "query", "required": member.required, "schema": schema["properties"][&member.name]
            }));
        }
        Ok(shape)
    }

    fn take(shape: &Shape, from: &Incoming) -> Result<Self> {
        read(shape, shape.from_words(&from.query)).map(Self)
    }
}

/// What stands in the address: one value, or a struct with a field for each.
impl<T: DeserializeOwned + Schema + Send + 'static> Argument for Path<T> {
    type Plan = Shape;

    fn plan(described: &mut Described) -> Result<Shape, String> {
        let schema = T::schema();
        let shape = Shape::new(&schema)?;
        let (mut taken, names) = (Vec::new(), described.names.clone());
        if let Shape::Object { members, .. } = &shape {
            for member in members {
                taken.push((
                    member.name.clone(),
                    schema["properties"][&member.name].clone(),
                ));
            }
        } else if let [one] = names.as_slice() {
            taken.push((one.clone(), schema));
        }
        if taken.len() != names.len() || taken.iter().any(|(name, _)| !names.contains(name)) {
            let names = names.join(", ");
            return Err(format!("Path does not take what the address has: {names}"));
        }
        let parameter = |(name, schema)| json!({"name": name, "in": "path", "required": true, "schema": schema});
        described
            .parameters
            .extend(taken.into_iter().map(parameter));
        Ok(shape)
    }

    fn take(shape: &Shape, from: &Incoming) -> Result<Self> {
        let value = match (shape, from.path.as_slice()) {
            (Shape::Object { .. }, words) => shape.from_words(words),
            (_, [(_, word)]) => shape.from_word(word),
            (_, _) => Value::Null,
        };
        // An address that cannot be is one that is not there.
        read(shape, value)
            .map(Self)
            .map_err(|_| Refusal::not_found().into())
    }
}

/// The body as it comes, not read into memory first: whoever takes it sets how much he takes at most.
#[derive(Debug)]
pub struct Streamed(pub Body);

impl Argument for Streamed {
    type Plan = ();
    fn plan(described: &mut Described) -> Result<(), String> {
        if described.body.is_some() {
            return Err("it takes the body twice".to_owned());
        }
        described.body = Some(json!({"type": "string", "format": "binary"}));
        described.streamed = true;
        Ok(())
    }
    fn take((): &(), from: &Incoming) -> Result<Self> {
        let body = from
            .stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Ok(Self(body.ok_or_else(|| {
            anyhow::anyhow!("the body was taken already")
        })?))
    }
}

/// A file as it is sent: the bytes as the body, its name in the address (`?name=photo.jpg`).
#[derive(Debug)]
pub struct Upload {
    pub name: String,
    /// The bytes as they come: whoever takes them sets how many he takes at most.
    pub body: Body,
}

impl Argument for Upload {
    type Plan = ();
    fn plan(described: &mut Described) -> Result<(), String> {
        described.parameters.push(json!({"name": "name", "in": "query", "required": true, "schema": {"type": "string", "maxLength": 200}}));
        Streamed::plan(described)
    }
    fn take((): &(), from: &Incoming) -> Result<Self> {
        let name = from
            .query
            .iter()
            .find(|(n, _)| n == "name")
            .map(|(_, v)| v.clone());
        let name = name
            .filter(|n| !n.is_empty())
            .ok_or_else(|| Refusal::invalid(vec![Fault::new("name", "required")]))?;
        let Streamed(body) = Streamed::take(&(), from)?;
        Ok(Self { name, body })
    }
}

/// Whether he asks for a file for a spreadsheet.
pub(crate) struct AsFile(pub bool);

impl Argument for AsFile {
    type Plan = ();
    fn plan(_: &mut Described) -> Result<(), String> {
        Ok(())
    }
    fn take((): &(), from: &Incoming) -> Result<Self> {
        let accepts = from.headers.get_all(header::ACCEPT).iter();
        let mut accepts = accepts
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','));
        let is_csv = |one: &str| {
            let kind = one.split(';').next().unwrap_or_default().trim();
            kind.eq_ignore_ascii_case("text/csv")
        };
        Ok(Self(accepts.any(is_csv)))
    }
}

/// For a handler that lists by itself: `db.list(&listing, &query)`.
impl Argument for ListQuery {
    type Plan = ();
    fn plan(described: &mut Described) -> Result<(), String> {
        described.lists = true;
        Ok(())
    }
    fn take((): &(), from: &Incoming) -> Result<Self> {
        Ok(Self(from.query.clone()))
    }
}
