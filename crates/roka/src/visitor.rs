//! Somebody who uses the system by its interface, from within the program: no network lies between, and all else is as it is for
//! anybody. A seed fills a database so, and a test asks so.

use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Method, Request, Response, StatusCode, header},
};
use serde_json::Value;
use tower::ServiceExt as _;

/// A browser with the cookies it keeps, or a program with its key. A copy of one ([`Clone`]) keeps them with it.
#[derive(Clone, Debug)]
pub struct Visitor {
    router: Router,
    jar: Arc<Mutex<BTreeMap<String, String>>>,
    key: Option<String>,
    headers: Vec<(String, String)>,
    from: IpAddr,
}

/// What is asked.
#[derive(Debug)]
pub struct Asked<'a> {
    pub method: Method,
    pub path: &'a str,
    /// What is sent, and of which type it is; an empty one is not said.
    pub body: Option<(&'a str, Body)>,
    /// By which the same request is known when it comes again.
    pub key: Option<&'a str>,
    /// An answer that comes again whenever it has become another.
    pub live: bool,
}

/// What came back.
#[derive(Clone, Debug)]
pub struct Answered {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Answered {
    /// As JSON; as a text where it is none.
    pub fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&self.body).into_owned()))
    }
}

impl Visitor {
    /// Somebody at this address, not signed in.
    pub fn new(router: Router, from: IpAddr) -> Self {
        Self {
            router,
            jar: Arc::default(),
            key: None,
            headers: Vec::new(),
            from,
        }
    }
    /// With the key of a program.
    #[must_use]
    pub fn with_key(mut self, key: &str) -> Self {
        self.key = Some(key.to_owned());
        self
    }
    /// With a header that a proxy in front adds to every request.
    #[must_use]
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
    /// Another browser that keeps what this one keeps now, and goes on by itself.
    #[must_use]
    pub fn copied(&self) -> Self {
        let jar = Arc::new(Mutex::new(self.jar().clone()));
        Self {
            jar,
            ..self.clone()
        }
    }

    fn jar(&self) -> MutexGuard<'_, BTreeMap<String, String>> {
        self.jar.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// A cookie it keeps.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.jar().get(name).cloned()
    }
    pub(crate) fn keep(&self, name: &str, value: String) {
        self.jar().insert(name.to_owned(), value);
    }
    /// Keeps what an answer has it keep.
    fn keep_all(&self, headers: &HeaderMap) {
        let all = headers.get_all(header::SET_COOKIE).iter();
        for set in all.filter_map(|v| v.to_str().ok()) {
            let pair = set.split(';').next().unwrap_or_default();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if set.contains("Max-Age=0") || value.is_empty() {
                self.jar().remove(name);
            } else {
                self.keep(name, value.to_owned());
            }
        }
    }

    /// Asks, and reads all of the answer.
    pub async fn ask(&self, asked: Asked<'_>) -> anyhow::Result<Answered> {
        let (head, body) = self.open(asked).await?.into_parts();
        Ok(Answered {
            status: head.status,
            headers: head.headers,
            body: to_bytes(body, usize::MAX).await?,
        })
    }
    /// Asks; what comes back is read by whoever asked.
    pub async fn open(&self, asked: Asked<'_>) -> anyhow::Result<Response<Body>> {
        let mut request = Request::builder().method(asked.method).uri(asked.path);
        let cookies: Vec<_> = self.jar().iter().map(|(n, v)| format!("{n}={v}")).collect();
        if !cookies.is_empty() {
            request = request.header(header::COOKIE, cookies.join("; "));
        }
        if let Some(secret) = &self.key {
            request = request.header(header::AUTHORIZATION, format!("Bearer {secret}"));
        }
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if let Some(key) = asked.key {
            request = request.header("idempotency-key", key);
        }
        if asked.live {
            request = request.header(header::ACCEPT, "text/event-stream");
        }
        let body = match asked.body {
            Some((kind, body)) => {
                if !kind.is_empty() {
                    request = request.header(header::CONTENT_TYPE, kind);
                }
                body
            }
            None => Body::empty(),
        };
        let mut request = request.body(body)?;
        let from = ConnectInfo(SocketAddr::new(self.from, 40000));
        request.extensions_mut().insert(from);
        let Ok(answer) = self.router.clone().oneshot(request).await;
        self.keep_all(answer.headers());
        Ok(answer)
    }
}
