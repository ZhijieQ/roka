//! A route asked from within, not over HTTP: by a handler for whoever asks it, and as a tool of an assistant. It goes through the
//! same door and the same checks.

use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, header};
use bytes::Bytes;
use roka_core::{__private::in_place, Action, Caller, Once, Refusal, Result};
use serde_json::Value;

use crate::{Endpoint, Incoming, Server, Visit, door::Door, endpoint::with_if_match, route::Call};

/// What a route is asked with from within: what stands in the address, the query, and the body. What is only a body is made of it.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Asked {
    #[serde(default)]
    pub path: serde_json::Map<String, Value>,
    #[serde(default)]
    pub query: serde_json::Map<String, Value>,
    #[serde(default)]
    pub body: Option<Value>,
    /// The version of the record at the address it saw (`If-Match`).
    #[serde(default)]
    pub if_match: Option<i64>,
}

impl From<Value> for Asked {
    fn from(body: Value) -> Self {
        Self {
            body: Some(body),
            ..Self::default()
        }
    }
}

/// What came of a route asked from within.
#[derive(Clone, Debug)]
pub struct Came {
    pub status: u16,
    /// As it would be sent: JSON, or nothing.
    pub body: Bytes,
}

/// Another route, asked by a handler for whoever asks it ([`Visit::route`]), with all its checks.
#[derive(Clone)]
pub struct Another {
    pub(crate) server: Arc<Server>,
    pub(crate) endpoint: Arc<Endpoint>,
    pub(crate) caller: Caller,
}

impl Another {
    /// It changes something in one transaction, and the same again is known by its key.
    pub fn known_again(&self) -> bool {
        self.endpoint.needs_key()
    }
    /// It can be tried ([`Route::can_be_tried`]).
    pub fn can_be_tried(&self) -> bool {
        self.endpoint.options.tried
    }

    /// Does it as he would over HTTP; `key` is what the same is known again by (`Idempotency-Key`), which what is
    /// [`Self::known_again`] wants.
    pub async fn run(&self, asked: impl Into<Asked>, key: Option<&str>) -> Result<Came> {
        let caller = self.caller.clone();
        let asked = asked.into();
        self.endpoint.run(&self.server, caller, &asked, key).await
    }

    /// Says what would come of it, and leaves nothing behind: only of what [`Self::can_be_tried`].
    pub async fn tries(&self, asked: impl Into<Asked>) -> Result<()> {
        if !self.can_be_tried() {
            return Err(
                anyhow::anyhow!("{} is not tried: can_be_tried()", self.endpoint.name()).into(),
            );
        }
        let (visit, incoming, _) = self
            .endpoint
            .asked(&self.server, self.caller.clone(), &asked.into(), None, true)
            .await?;
        self.endpoint.call(visit, incoming, None).await?;
        Ok(())
    }
}

/// A route as a tool for an assistant.
impl Endpoint {
    /// Its name in the audit: `orders.list_order`.
    pub fn name(&self) -> &str {
        &self.action.name
    }
    /// It only reads.
    pub fn reads(&self) -> bool {
        matches!(self.call, Call::Look { .. })
    }
    /// It is done too while the system may only be looked at.
    pub fn is_always(&self) -> bool {
        self.options.always
    }
    /// What it is for and when to use it, where it is a tool.
    pub fn for_assistants(&self) -> Option<&'static str> {
        self.options.assistants
    }
    /// What it is asked with, as JSON Schema: `path`, `query`, `body`.
    pub fn input_schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        let in_ = |place: &str| -> Vec<&Value> {
            self.described
                .parameters
                .iter()
                .filter(|p| p.get("in").and_then(Value::as_str) == Some(place))
                .collect()
        };
        for (name, place) in [("path", "path"), ("query", "query")] {
            let all = in_(place);
            if all.is_empty() {
                continue;
            }
            let mut each = serde_json::Map::new();
            let mut required = Vec::new();
            for p in all {
                let Some(n) = p.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let mut schema = p
                    .get("schema")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                if let (Some(said), Some(schema)) = (p.get("description"), schema.as_object_mut()) {
                    schema.insert("description".to_owned(), said.clone());
                }
                each.insert(n.to_owned(), schema);
                if p.get("required") == Some(&Value::Bool(true)) {
                    required.push(n);
                }
            }
            properties.insert(
                name.to_owned(),
                serde_json::json!({"type": "object", "properties": each, "required": required}),
            );
        }
        let mut required = vec!["path"];
        required.retain(|r| properties.contains_key(*r));
        if let Some(body) = &self.described.body {
            let mut body = body.clone();
            in_place(&mut body);
            properties.insert("body".to_owned(), body);
            required.push("body");
        }
        if self.reads() {
            serde_json::json!({"type": "object", "properties": properties, "required": required})
        } else {
            properties.insert(
                "if_match".to_owned(),
                serde_json::json!({"type": "integer", "description": "The version of the record at the address it saw, where it has one."}),
            );
            serde_json::json!({"type": "object", "properties": properties, "required": required})
        }
    }

    /// Does it for somebody, as he would over HTTP, with all its checks: `key` knows the same request again.
    pub async fn run(
        self: &Arc<Self>,
        server: &Arc<Server>,
        caller: Caller,
        asked: &Asked,
        key: Option<&str>,
    ) -> Result<Came> {
        if key.is_none() && self.needs_key() {
            return Err(Refusal::new(400, "idempotency_key_missing").into());
        }
        let (visit, incoming, once) = self.asked(server, caller, asked, key, false).await?;
        let reply = self.call(visit, incoming, once).await?;
        Ok(Came {
            status: reply.status,
            body: reply.body,
        })
    }

    /// What it is asked by somebody within, as a request would bring it.
    pub(crate) async fn asked(
        self: &Arc<Self>,
        server: &Arc<Server>,
        caller: Caller,
        asked: &Asked,
        key: Option<&str>,
        tried: bool,
    ) -> Result<(Visit, Arc<Incoming>, Option<Once>)> {
        let action = Action {
            tried,
            ..self.action.clone()
        };
        let door = Door {
            action: &action,
            ..self.door(true)
        };
        door.lets_in(server, &caller, self.reads()).await?;
        let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
        let path: Vec<(String, String)> = asked
            .path
            .iter()
            .map(|(n, v)| (n.clone(), text(v)))
            .collect();
        for name in &self.described.names {
            if !path.iter().any(|(n, _)| n == name) {
                return Err(Refusal::invalid(vec![roka_core::Fault::new(
                    format!("path.{name}"),
                    "required",
                )])
                .into());
            }
        }
        let query = asked
            .query
            .iter()
            .map(|(n, v)| (n.clone(), text(v)))
            .collect();
        let body: Bytes = match &asked.body {
            Some(body) => serde_json::to_vec(body)?.into(),
            None => Bytes::new(),
        };
        let mut headers = HeaderMap::new();
        if asked.body.is_some() {
            let json = HeaderValue::from_static("application/json");
            headers.insert(header::CONTENT_TYPE, json);
        }
        if let Some(version) = asked.if_match
            && let Ok(v) = HeaderValue::from_str(&format!("\"{version}\""))
        {
            headers.insert(header::IF_MATCH, v);
        }
        let action = with_if_match(action, &self.method, &headers, &path)?;
        let once = match (key, &self.call) {
            (Some(key), Call::Act { once: true, .. }) => {
                let content = [self.path.as_bytes(), &body];
                Some(
                    Once::new(&caller, &self.action.name, key, &content)
                        .ok_or_else(|| Refusal::new(400, "idempotency_key_invalid"))?,
                )
            }
            _ => None,
        };
        let incoming = Arc::new(Incoming {
            path,
            query,
            headers,
            body,
            stream: Arc::new(std::sync::Mutex::new(None)),
            shown_once: self.options.shown_once,
        });
        Ok((
            Visit::new(None, server.cx.clone(), caller, action),
            incoming,
            once,
        ))
    }
}
