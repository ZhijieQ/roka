use std::sync::Arc;

use axum::{
    body::to_bytes,
    extract::{FromRequestParts, RawPathParams, Request},
    http::{HeaderMap, HeaderValue, Method, header, request::Parts},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use roka_core::{Action, Caller, Once, Origin, Refusal, Result};
use serde_json::Value;

use crate::{
    Incoming, Problem, Reply, Route, Server, Visit,
    argument::Described,
    around::origin,
    coming::Coming,
    door::Door,
    live,
    route::{Call, Options},
};

const KEY: &str = "idempotency-key";

/// A route, ready to answer.
pub struct Endpoint {
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) action: Action,
    pub(crate) options: Options,
    pub(crate) described: Described,
    pub(crate) status: u16,
    pub(crate) answer: Option<Value>,
    pub(crate) maybe: bool,
    call: Call,
}

impl Endpoint {
    pub(crate) fn new(module: &str, route: Route) -> Result<Self, String> {
        let Route {
            method,
            path,
            access,
            name,
            options,
            prepare,
            needs: _, // looked at when the system starts
        } = route;
        if !path.starts_with('/') {
            return Err("an address begins with /".to_owned());
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        // `add`, or with the kind of record it is done to: `unit.add`.
        if !name
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(plain))
        {
            return Err(format!(
                "{name:?} is no name for what it does: give it one with .named(…)"
            ));
        }
        let names = path
            .split('/')
            .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'));
        let described = Described {
            names: names.map(str::to_owned).collect(),
            ..Described::default()
        };
        let prepared = prepare(described)?;
        if prepared.described.streamed && !options.repeatable && method != Method::GET {
            return Err(
                "a body taken as it comes cannot be known again: say repeatable(\"why\")"
                    .to_owned(),
            );
        }
        let changes = method == Method::POST || method == Method::PATCH;
        if changes && !options.repeatable && matches!(prepared.call, Call::Act { once: false, .. })
        {
            return Err("what takes a Visit works in more than one transaction, so the same request sent again is done again, whatever Idempotency-Key it brings: say repeatable(\"why\") where nothing is lost by it, or take a Tx".to_owned());
        }
        if options.live && method != Method::GET {
            return Err("only what a GET answers is sent live".to_owned());
        }
        if options.assistants.is_some() && (options.confirmed || prepared.described.streamed) {
            return Err("an assistant's tool neither asks the person to show anew that it is he nor takes a body as it comes: the person confirms what it changes in our pages".to_owned());
        }
        Ok(Self {
            action: Action {
                access,
                audited: options.audited,
                ..Action::new(format!("{module}.{name}"))
            },
            method,
            path,
            options,
            described: prepared.described,
            status: prepared.status,
            answer: prepared.answer,
            maybe: prepared.maybe,
            call: prepared.call,
        })
    }

    /// Whether the same request has to bring a key to be known by.
    pub(crate) fn needs_key(&self) -> bool {
        matches!(self.call, Call::Act { once: true, .. })
            && !self.options.repeatable
            && (self.method == Method::POST || self.method == Method::PATCH)
    }

    pub(crate) async fn answer(
        self: &Arc<Self>,
        server: &Arc<Server>,
        request: Request,
    ) -> Response {
        let (mut parts, body) = request.into_parts();
        let origin = origin(server, &parts);
        let if_none_match = parts.headers.get(header::IF_NONE_MATCH).cloned();
        let mut for_all = false;
        let packs = self.method == Method::GET
            && !self.options.shown_once
            && crate::around::asked_by_us(&parts.headers);
        let answered = async {
            let caller = self
                .let_in(server, &parts.headers, origin.clone(), true)
                .await?;
            // What anybody who is nobody gets is the same for all of them: it is known again by its print, and may be packed.
            for_all = self.method == Method::GET
                && self.action.access == roka_core::PUBLIC
                && caller.account.is_none();
            let path = path(&mut parts).await;
            let action = self.with_if_match(&parts.headers, &path)?;
            let query = query(parts.uri.query());
            let (body, stream) = if self.described.streamed {
                if let Some(coming) = parts.extensions.get::<Arc<Coming>>() {
                    coming.passed_on();
                }
                (Bytes::new(), Some(body))
            } else {
                let body = to_bytes(body, self.options.body_limit).await;
                (body.map_err(|_| Refusal::new(413, "body_too_large"))?, None)
            };
            let once = self.once(&caller, &parts, &body)?;
            let incoming = Arc::new(Incoming {
                path,
                query,
                headers: parts.headers,
                body,
                stream: Arc::new(std::sync::Mutex::new(stream)),
                shown_once: self.options.shown_once,
            });
            if self.options.live && live::wants(&incoming.headers) {
                for_all = false;
                return live::stream(self.clone(), server.clone(), incoming, origin);
            }
            let visit = Visit::new(server.cx.clone(), caller, action);
            Ok(self.call(visit, incoming, once).await?.into_response())
        };
        let mut response = answered
            .await
            .unwrap_or_else(|error| Problem(error).into_response());
        let json = |v: &HeaderValue| v.as_bytes().starts_with(b"application/json");
        if packs
            && response
                .headers()
                .get(header::CONTENT_TYPE)
                .is_some_and(json)
        {
            response.extensions_mut().insert(crate::around::MayPack);
        }
        if for_all && response.status() == axum::http::StatusCode::OK {
            return crate::around::for_all(response, if_none_match.as_ref()).await;
        }
        response
    }

    /// What is done, with the version the caller saw of the record at the address, where he says it (`If-Match: "3"`). Only
    /// what changes something is held to it: a read answers what there is. `*` asks only that the record is there, which
    /// whatever opens it asks too (RFC 9110, 13.1.1).
    fn with_if_match(&self, headers: &HeaderMap, path: &[(String, String)]) -> Result<Action> {
        let Some(said) = headers
            .get(header::IF_MATCH)
            .filter(|_| !matches!(self.method, Method::GET | Method::HEAD))
            .filter(|v| v.as_bytes().trim_ascii() != b"*")
        else {
            return Ok(self.action.clone());
        };
        let version = said
            .to_str()
            .ok()
            .map(|v| v.trim().trim_start_matches("W/").trim_matches('"'))
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(|| Refusal::new(400, "if_match_invalid"))?;
        let ids = path.iter().filter_map(|(_, v)| v.parse().ok()).collect();
        Ok(Action {
            if_match: Some(roka_core::IfMatch { ids, version }),
            ..self.action.clone()
        })
    }

    /// Who is calling, if he is let in.
    pub(crate) async fn let_in(
        &self,
        server: &Server,
        headers: &HeaderMap,
        origin: Origin,
        seen: bool,
    ) -> Result<Caller> {
        self.door(false).opens(server, headers, origin, seen).await
    }

    /// What is asked of whoever comes; `tool`: an assistant it was given to, on behalf of the person.
    fn door(&self, tool: bool) -> Door<'_> {
        Door {
            action: &self.action,
            reads: self.reads(),
            before_second_factor: self.options.before_second_factor,
            confirmed: self.options.confirmed,
            assistants: tool,
        }
    }

    fn once(&self, caller: &Caller, parts: &Parts, body: &[u8]) -> Result<Option<Once>> {
        // A body taken as it comes is not there to be known by: such a route is repeatable.
        if !matches!(self.call, Call::Act { once: true, .. }) || self.described.streamed {
            return Ok(None);
        }
        let key = parts
            .headers
            .get(KEY)
            .map(|key| key.to_str().unwrap_or_default());
        let Some(key) = key else {
            if self.needs_key() {
                return Err(Refusal::new(400, "idempotency_key_missing").into());
            }
            return Ok(None);
        };
        let uri = parts.uri.path_and_query().map_or("", |p| p.as_str());
        let content = [uri.as_bytes(), body];
        let once = Once::new(caller, &self.action.name, key, &content);
        Ok(Some(once.ok_or_else(|| {
            Refusal::new(400, "idempotency_key_invalid")
        })?))
    }

    async fn call(
        &self,
        visit: Visit,
        incoming: Arc<Incoming>,
        once: Option<Once>,
    ) -> Result<Reply> {
        let (cx, caller) = (visit.context().clone(), visit.caller().clone());
        match &self.call {
            Call::Look(look) => {
                let answered = look(visit, incoming).await;
                if let Err(error) = &answered {
                    cx.record_error(&caller, &self.action.name, false, error)
                        .await;
                }
                Ok(answered?.reply)
            }
            Call::Act { act, .. } => {
                let done = act(visit, incoming, once).await;
                // What a transaction refused is in the audit already; what a handler of its own refused is written here.
                if let Err(error) = &done {
                    cx.record_error(&caller, &self.action.name, true, error)
                        .await;
                }
                done
            }
        }
    }

    pub(crate) async fn look(
        &self,
        visit: Visit,
        incoming: Arc<Incoming>,
    ) -> Result<crate::handler::Answered> {
        match &self.call {
            Call::Look(look) => look(visit, incoming).await,
            Call::Act { .. } => Err(anyhow::anyhow!("only a GET is sent live").into()),
        }
    }
}

/// What a tool is asked with: what stands in the address, the query, and the body.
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

/// A route as a tool for an assistant.
impl Endpoint {
    /// Its name in the audit: `orders.list_order`.
    pub fn name(&self) -> &str {
        &self.action.name
    }
    /// It only reads.
    pub fn reads(&self) -> bool {
        self.method == Method::GET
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
            properties.insert("body".to_owned(), body.clone());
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

    /// It changes something in one transaction, and the same request again is known by its key: such can be done many times in a
    /// row, and tried ([`Self::tries`]).
    pub fn known_again(&self) -> bool {
        self.needs_key()
    }
    /// It is what a POST to this address does, where nothing in the address is to be filled in.
    pub fn is_post_to(&self, path: &str) -> bool {
        self.method == Method::POST && self.described.names.is_empty() && self.path == path
    }

    /// Does it for somebody, as he would over HTTP, with all its checks: `key` knows the same request again.
    pub async fn run(
        self: &Arc<Self>,
        server: &Arc<Server>,
        caller: Caller,
        asked: &Asked,
        key: Option<&str>,
    ) -> Result<(u16, Bytes)> {
        let (visit, incoming, once) = self.asked(server, caller, asked, key, false).await?;
        let reply = self.call(visit, incoming, once).await?;
        Ok((reply.status, reply.body))
    }

    /// Does it as [`Self::run`] does, says what came of it, and leaves nothing behind ([`Action::tried`]). Only of what is
    /// [`Self::known_again`]: any other may do something outside its transaction, which nothing undoes.
    pub async fn tries(
        self: &Arc<Self>,
        server: &Arc<Server>,
        caller: Caller,
        asked: &Asked,
    ) -> Result<()> {
        let Call::Act { act, .. } = &self.call else {
            return Err(anyhow::anyhow!("only what changes something is tried").into());
        };
        if !self.known_again() {
            return Err(anyhow::anyhow!("it cannot be undone, so it is not tried").into());
        }
        let (visit, incoming, _) = self.asked(server, caller, asked, None, true).await?;
        act(visit, incoming, None).await?;
        Ok(())
    }

    /// What it is asked by somebody within, as a request would bring it.
    async fn asked(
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
        door.lets_in(server, &caller).await?;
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
        let action = Action {
            tried,
            ..self.with_if_match(&headers, &path)?
        };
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
            Visit::new(server.cx.clone(), caller, action),
            incoming,
            once,
        ))
    }
}

async fn path(parts: &mut Parts) -> Vec<(String, String)> {
    match RawPathParams::from_request_parts(parts, &()).await {
        Ok(all) => all
            .iter()
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub(crate) fn query(raw: Option<&str>) -> Vec<(String, String)> {
    let plain = |s: &str| {
        let s = s.replace('+', " ");
        percent_encoding::percent_decode_str(&s)
            .decode_utf8_lossy()
            .into_owned()
    };
    let each = raw
        .unwrap_or_default()
        .split('&')
        .filter(|one| !one.is_empty());
    each.map(|one| {
        let (name, value) = one.split_once('=').unwrap_or((one, ""));
        (plain(name), plain(value))
    })
    .collect()
}
