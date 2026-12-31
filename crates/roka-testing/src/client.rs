use std::{net::IpAddr, sync::Arc};

use axum::{
    body::Body,
    http::{HeaderMap, Method},
};
use roka::{
    core::Events,
    visitor::{Answered, Asked, Visitor},
};
use serde_json::Value;

use crate::{TestApp, heard_by, on_heap, sessions::Sessions};

const SESSION: &str = "__Host-session";

/// Somebody who uses the system, as a browser or a program does: with the cookie he was given, or his key, from an address of his
/// own. Each request that changes something comes with a new `Idempotency-Key`.
#[derive(Clone)]
pub struct Client {
    by: Visitor,
    sessions: Arc<Sessions>,
    events: Events,
}

/// What came back.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Answer {
    fn of(answered: Answered) -> Self {
        Self {
            status: answered.status.as_u16(),
            body: answered.json(),
            headers: answered.headers,
        }
    }
    /// What came back, where it went well; else the test ends with what it was.
    #[track_caller]
    pub fn ok(self) -> Value {
        assert!(
            (200..300).contains(&self.status),
            "{} {}",
            self.status,
            self.body
        );
        self.body
    }
    /// The code of a refusal.
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or_default()
    }
    /// That it was refused so; else the test ends with what it was.
    #[track_caller]
    pub fn refused(&self, status: u16, code: &str) {
        assert_eq!((self.status, self.code()), (status, code), "{}", self.body);
    }
}

impl Client {
    pub(crate) fn new(app: &TestApp) -> Self {
        let n: [u8; 3] = rand_bytes();
        Self {
            by: Visitor::new(app.router(), IpAddr::from([10, n[0], n[1], n[2]])),
            sessions: app.sessions.clone(),
            events: app.context().events.clone(),
        }
    }

    /// The same at another key: a program.
    #[must_use]
    pub fn with_key(self, key: &str) -> Self {
        let by = self.by.with_key(key);
        Self { by, ..self }
    }

    /// The same, with a header a proxy in front adds to every request.
    #[must_use]
    pub fn with_header(self, name: &str, value: &str) -> Self {
        let by = self.by.with_header(name, value);
        Self { by, ..self }
    }

    /// Another browser with what this one keeps now: one that stole it.
    #[must_use]
    pub fn copied(&self) -> Self {
        Self {
            by: self.by.copied(),
            ..self.clone()
        }
    }

    /// The cookie of his session, as a browser sends it.
    pub fn cookie(&self) -> Option<String> {
        let kept = self.by.cookie(SESSION)?;
        Some(format!("{SESSION}={kept}"))
    }

    /// Signed in as whoever has this session ([`Client::session`]).
    #[must_use]
    pub fn in_session(self, session: &str) -> Self {
        self.by.keep(SESSION, session.to_owned());
        self
    }
    /// What his session goes by, for a test that begins where another left him ([`TestApp::begun`]).
    pub fn session(&self) -> String {
        self.by.cookie(SESSION).expect("he is not signed in")
    }

    /// His account.
    pub async fn account(&self) -> String {
        self.get("/api/me").await.ok()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Signs in; the session is his from now on.
    pub async fn signed_in(self, login: &str, password: &str) -> Self {
        let answer = self
            .post(
                "/api/auth/login",
                serde_json::json!({"login": login, "password": password}),
            )
            .await;
        answer.ok();
        self
    }

    pub async fn get(&self, path: &str) -> Answer {
        self.send(Method::GET, path, None, None).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Answer {
        self.send(Method::POST, path, Some(body), Some(&new_key()))
            .await
    }
    pub async fn patch(&self, path: &str, body: Value) -> Answer {
        self.send(Method::PATCH, path, Some(body), Some(&new_key()))
            .await
    }
    /// With the key given: the same request again.
    pub async fn post_with_key(&self, path: &str, body: Value, key: &str) -> Answer {
        self.send(Method::POST, path, Some(body), Some(key)).await
    }
    pub async fn put(&self, path: &str, body: Value) -> Answer {
        self.send(Method::PUT, path, Some(body), None).await
    }
    pub async fn delete(&self, path: &str) -> Answer {
        self.send(Method::DELETE, path, None, None).await
    }

    /// Asks for an answer that comes again whenever it has become another. What was changed before is no news to it: whether it had been
    /// told by then would hang on how quick the machine is.
    pub async fn live(&self, path: &str) -> Live {
        let asked = Asked {
            method: Method::GET,
            path,
            body: None,
            key: None,
            live: true,
        };
        self.sessions.keep_up().await;
        heard_by(&self.events, &self.events).await;
        let answer = self.by.open(asked).await.unwrap();
        assert_eq!(answer.status(), 200);

        Live {
            body: answer.into_body().into_data_stream(),
            left: String::new(),
        }
    }

    /// Sends a file, as a page does.
    pub async fn upload(&self, name: &str, bytes: Vec<u8>) -> Answer {
        let path = format!("/api/files?name={}", uuid_safe(name));
        self.raw(
            Method::POST,
            &path,
            Body::from(bytes),
            "application/octet-stream",
        )
        .await
        .0
    }

    /// The bytes of what an address gives, with its status.
    pub async fn bytes(&self, path: &str) -> (u16, Vec<u8>) {
        let (answer, bytes) = self.raw(Method::GET, path, Body::empty(), "").await;
        (answer.status, bytes)
    }

    /// Sends what is no JSON, as `kind` says it is: what came back, and its bytes.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Body,
        kind: &str,
    ) -> (Answer, Vec<u8>) {
        let answered = self.asked(method, path, Some((kind, body)), None).await;
        let bytes = answered.body.to_vec();
        (Answer::of(answered), bytes)
    }

    /// A request as it is, with the cookie and the key of this one.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> Answer {
        let body = body.map(|body| ("application/json", body.to_string().into()));
        Answer::of(self.asked(method, path, body, key).await)
    }
    async fn asked(
        &self,
        method: Method,
        path: &str,
        body: Option<(&str, Body)>,
        key: Option<&str>,
    ) -> Answered {
        let asked = Asked {
            method,
            path,
            body,
            key,
            live: false,
        };
        self.sessions.keep_up().await;
        on_heap(|| self.by.ask(asked)).await.unwrap()
    }
}

/// An answer that is sent again whenever it has become another.
pub struct Live {
    body: axum::body::BodyDataStream,
    left: String,
}

impl Live {
    /// The next answer, within so long.
    pub async fn next(&mut self, within: std::time::Duration) -> Option<Value> {
        match self.event(within).await? {
            (None, data) => serde_json::from_str(&data).ok(),
            (Some(_), _) => None,
        }
    }
    /// How it ended, within so long.
    pub async fn end(&mut self, within: std::time::Duration) -> Option<Value> {
        loop {
            match self.event(within).await? {
                (Some(kind), data) if kind == "end" => return serde_json::from_str(&data).ok(),
                (_, _) => {}
            }
        }
    }
    async fn event(&mut self, within: std::time::Duration) -> Option<(Option<String>, String)> {
        use futures_util::StreamExt;
        let ends = tokio::time::Instant::now() + within;
        loop {
            if let Some((event, rest)) = self.left.split_once("\n\n") {
                let (event, rest) = (event.to_owned(), rest.to_owned());
                self.left = rest;
                let (mut kind, mut data) = (None, String::new());
                for line in event.lines() {
                    if let Some(said) = line.strip_prefix("event:") {
                        kind = Some(said.trim().to_owned());
                    } else if let Some(said) = line.strip_prefix("data:") {
                        data.push_str(said.trim_start());
                    }
                }
                if kind.is_none() && data.is_empty() {
                    continue;
                }
                return Some((kind, data));
            }
            let chunk = tokio::time::timeout_at(ends, self.body.next())
                .await
                .ok()??
                .ok()?;
            self.left.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
}

fn uuid_safe(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        + ".png"
}

fn new_key() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn rand_bytes() -> [u8; 3] {
    let id = uuid::Uuid::new_v4().into_bytes();
    [id[0], id[1], id[2]]
}
