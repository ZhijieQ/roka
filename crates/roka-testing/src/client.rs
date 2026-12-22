use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Method, Request, header},
};
use serde_json::Value;
use tower::ServiceExt;

use crate::{TestApp, on_heap};

/// Somebody who uses the system, as a browser or a program does: with the cookie he was given, or his key, from an address of his
/// own. Each request that changes something comes with a new `Idempotency-Key`.
#[derive(Clone)]
pub struct Client {
    router: Router,
    /// What the browser keeps, by name.
    jar: Arc<Mutex<std::collections::BTreeMap<String, String>>>,
    key: Option<String>,
    from: IpAddr,
    /// Sent with every request besides: what a proxy in front adds.
    headers: Vec<(String, String)>,
}

/// What came back.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Answer {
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
            router: app.router(),
            jar: Arc::default(),
            key: None,
            headers: Vec::new(),
            from: IpAddr::from([10, n[0], n[1], n[2]]),
        }
    }

    /// The same at another key: a program.
    #[must_use]
    pub fn with_key(mut self, key: &str) -> Self {
        self.key = Some(key.to_owned());
        self
    }

    /// The same, with a header a proxy in front adds to every request.
    #[must_use]
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Another browser with what this one keeps now: one that stole it.
    #[must_use]
    pub fn copied(&self) -> Self {
        let jar = self
            .jar
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Self {
            jar: Arc::new(Mutex::new(jar)),
            ..self.clone()
        }
    }

    /// The cookie of his session, as a browser sends it.
    pub fn cookie(&self) -> Option<String> {
        let jar = self.jar.lock().unwrap_or_else(PoisonError::into_inner);
        jar.get("__Host-session")
            .map(|v| format!("__Host-session={v}"))
    }

    /// All he keeps, as a browser sends it.
    fn cookies(&self) -> Option<String> {
        let jar = self.jar.lock().unwrap_or_else(PoisonError::into_inner);
        (!jar.is_empty()).then(|| {
            jar.iter()
                .map(|(n, v)| format!("{n}={v}"))
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    /// Keeps what an answer has him keep.
    fn keep(&self, headers: &axum::http::HeaderMap) {
        let mut jar = self.jar.lock().unwrap_or_else(PoisonError::into_inner);
        for set in headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
        {
            let pair = set.split(';').next().unwrap_or_default();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if set.contains("Max-Age=0") || value.is_empty() {
                jar.remove(name);
            } else {
                jar.insert(name.to_owned(), value.to_owned());
            }
        }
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

    /// Asks for an answer that comes again whenever it has become another.
    pub async fn live(&self, path: &str) -> Live {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(path)
            .header(header::ACCEPT, "text/event-stream");
        if let Some(cookie) = self.cookies() {
            request = request.header(header::COOKIE, cookie);
        }
        let mut request = request.body(Body::empty()).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(self.from, 40000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), 200);
        Live {
            body: response.into_body().into_data_stream(),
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
        on_heap(|| self.raw_now(method, path, body, kind)).await
    }
    async fn raw_now(
        &self,
        method: Method,
        path: &str,
        body: Body,
        kind: &str,
    ) -> (Answer, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = self.cookies() {
            request = request.header(header::COOKIE, cookie);
        }
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if !kind.is_empty() {
            request = request.header(header::CONTENT_TYPE, kind);
        }
        let mut request = request.body(body).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(self.from, 40000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (
            Answer {
                status,
                headers,
                body,
            },
            bytes,
        )
    }

    /// A request as it is, with the cookie and the key of this one.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> Answer {
        on_heap(|| self.send_now(method, path, body, key)).await
    }
    async fn send_now(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        key: Option<&str>,
    ) -> Answer {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = self.cookies() {
            request = request.header(header::COOKIE, cookie);
        }
        if let Some(secret) = &self.key {
            request = request.header(header::AUTHORIZATION, format!("Bearer {secret}"));
        }
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(&body).unwrap())
            }
            None => Body::empty(),
        };
        let mut request = request.body(body).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(self.from, 40000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        self.keep(&headers);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        Answer {
            status,
            headers,
            body,
        }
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
    /// The kind and the data of the next event.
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
                    continue; // a beat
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
