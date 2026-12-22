//! Another system that is sent to: it keeps what comes, and answers as it is told.

use std::sync::{Arc, Mutex, PoisonError};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode},
};

/// What came to it.
#[derive(Clone, Debug)]
pub struct Got {
    pub method: Method,
    pub path: String,
    /// What stands behind the `?`; empty where nothing does.
    pub query: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Default)]
struct Inner {
    got: Mutex<Vec<Got>>,
    answer: Mutex<(StatusCode, Bytes)>,
}

/// Listens at an address of this machine: `http://127.0.0.1:<port>`, which APP_OUTGOING_ALLOW has to let through.
#[derive(Clone)]
pub struct Receiver {
    pub url: String,
    inner: Arc<Inner>,
}

impl Receiver {
    pub async fn start() -> Self {
        let inner = Arc::new(Inner {
            answer: Mutex::new((StatusCode::NO_CONTENT, Bytes::new())),
            ..Inner::default()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().fallback(take).with_state(inner.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { url, inner }
    }

    /// What it lets through: `[("APP_OUTGOING_ALLOW", receiver.allow())]`.
    pub fn allow(&self) -> String {
        self.url.clone()
    }

    /// How it answers from now on.
    pub fn answers(&self, status: u16) {
        self.answers_with(status, "");
    }

    /// The same, with what it says.
    pub fn answers_with(&self, status: u16, body: impl Into<Bytes>) {
        let status = StatusCode::from_u16(status).unwrap();
        *self
            .inner
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = (status, body.into());
    }

    /// How many came and are not taken yet.
    pub fn waiting(&self) -> usize {
        self.inner
            .got
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// What came since it was last asked.
    pub fn take(&self) -> Vec<Got> {
        std::mem::take(
            &mut *self
                .inner
                .got
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

async fn take(
    State(inner): State<Arc<Inner>>,
    method: Method,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Bytes) {
    inner
        .got
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Got {
            method,
            path: uri.path().to_owned(),
            query: uri.query().unwrap_or_default().to_owned(),
            headers,
            body,
        });
    inner
        .answer
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}
