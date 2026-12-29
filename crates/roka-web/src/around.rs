//! What goes around every request: its span and its line in the log, the headers of the answer, a place among those worked on at
//! once, and where it comes from.

use std::{
    net::SocketAddr,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version, header, request::Parts,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::FutureExt;
use opentelemetry::{
    KeyValue, global,
    metrics::{Counter, Histogram},
    propagation::Extractor,
};
use roka_core::{Error, Origin, Refusal, Result};
use roka_guard::What;
use tracing::{Instrument, field::Empty};

use crate::{Problem, Server, coming, problem::WithCause};

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    let what = "how long a request took, by method, route and status";
    global::meter("app")
        .f64_histogram("http.server.request.duration")
        .with_unit("s")
        .with_description(what)
        .build()
});
static SHED: LazyLock<Counter<u64>> = LazyLock::new(|| {
    let what = "requests answered 503 because too many were being worked on";
    global::meter("app")
        .u64_counter("app.http.shed")
        .with_unit("{request}")
        .with_description(what)
        .build()
});

/// How many requests this program answered since it was last asked, and how many of them it answered that it could not (5xx).
#[derive(Debug, Default)]
pub struct Answered {
    all: AtomicU32,
    failed: AtomicU32,
    ever: AtomicU64,
    under_way: AtomicU32,
}

struct UnderWay(Arc<Answered>);

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.0.under_way.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Answered {
    fn count(&self, status: StatusCode) {
        self.all.fetch_add(1, Ordering::Relaxed);
        self.ever.fetch_add(1, Ordering::Relaxed);
        if status.is_server_error() {
            self.failed.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub fn ever(&self) -> u64 {
        self.ever.load(Ordering::Relaxed)
    }
    pub fn under_way(&self) -> u32 {
        self.under_way.load(Ordering::Relaxed)
    }
    /// All, and those that failed; from here on it counts anew.
    pub fn take(&self) -> (u32, u32) {
        let failed = self.failed.swap(0, Ordering::Relaxed);
        (self.all.swap(0, Ordering::Relaxed), failed)
    }
}

/// What is not asked for anybody: whether the program is ready.
const HEALTH: [&str; 2] = ["/readyz", "/healthz"];

/// Where a request comes from, for the audit and the limits.
pub(crate) fn origin(server: &Server, parts: &Parts) -> Origin {
    let address = match &server.address_header {
        // What the proxy in front adds is the last: before it, whatever the client sent of its own. Unknown rather than the proxy's
        // own address where it is not there or not an address.
        Some(name) => parts
            .headers
            .get_all(name.as_str())
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()),
        None => parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|at| at.0.ip()),
    };
    let agent = parts.headers.get(header::USER_AGENT);
    let agent = agent.map(|v| String::from_utf8_lossy(v.as_bytes()).replace('\u{FFFD}', "?"));
    Origin {
        address,
        agent: agent.unwrap_or_default(),
        trace: roka_telemetry::trace_id(&tracing::Span::current()),
        languages: parts
            .headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .map(roka_core::asked_languages)
            .unwrap_or_default(),
    }
}

/// A cookie the request came with.
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok());
    all.flat_map(|v| v.split(';'))
        .find_map(|one| one.trim().strip_prefix(name)?.strip_prefix('='))
}

/// Stops a write from another site, by where the browser says it comes from.
pub(crate) fn same_site(headers: &HeaderMap) -> Result<()> {
    let said = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let ours = match (said("sec-fetch-site"), said("origin")) {
        (Some(site), _) => site == "same-origin" || site == "none",
        // No browser, or one too old to say.
        (None, None) => true,
        (None, Some(origin)) => origin
            .split_once("://")
            .is_some_and(|(_, host)| Some(host) == said("host")),
    };
    if ours {
        Ok(())
    } else {
        Err(Refusal::new(403, "cross_site").into())
    }
}

/// What a panic said.
pub(crate) fn said_by(panic: &(dyn std::any::Any + Send)) -> &str {
    let said = panic.downcast_ref::<String>().map(String::as_str);
    let said = said.or_else(|| panic.downcast_ref::<&str>().copied());
    said.unwrap_or_default()
}

struct Headers<'a>(&'a HeaderMap);
impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.to_str().ok()
    }
    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(HeaderName::as_str).collect()
    }
}

/// Writes a line for every request, without anything that came from a person, and turns a panic into a 500. Each request is a span
/// of its own, named by its route: one from outside that says it belongs to a trace is linked to it, not taken in. What changes
/// something is done in a task of its own, so it is finished though whoever asked has gone.
pub(crate) async fn logged(
    State((development, answered)): State<(bool, Arc<Answered>)>,
    request: Request,
    next: Next,
) -> Response {
    let route = request.extensions().get::<MatchedPath>().cloned();
    let route = route.as_ref().map(MatchedPath::as_str);
    // What the client calls its method is its own to choose: only those there are make a measure of their own.
    let named = match request.method().as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "_OTHER",
    };
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let name = route.map_or_else(|| named.to_owned(), |route| format!("{named} {route}"));
    let span = tracing::info_span!(parent: None, "request", otel.name = name, otel.kind = "server", http.request.method = named, http.route = route, url.path = path, http.response.status_code = Empty, error.type = Empty, otel.status_code = Empty);
    roka_telemetry::link(&span, &Headers(request.headers()));
    let begun = Instant::now();
    let reads = method == Method::GET || method == Method::HEAD;
    answered.under_way.fetch_add(1, Ordering::Relaxed);
    let under_way = UnderWay(answered.clone());
    let work = async move {
        let done = std::panic::AssertUnwindSafe(next.run(request))
            .catch_unwind()
            .await;
        done.unwrap_or_else(|panic| {
            let error = anyhow::anyhow!("panic: {}", said_by(&*panic));
            Problem(Error::Failed(error)).into_response()
        })
    }
    .instrument(span.clone());
    let work = async move {
        let done = work.await;
        drop(under_way);
        done
    };
    let mut response = if reads {
        work.await
    } else {
        let done = tokio::spawn(work).await;
        done.unwrap_or_else(|e| Problem(Error::Failed(e.into())).into_response())
    };
    if let Some(WithCause(body)) = response.extensions_mut().remove()
        && development
    {
        response.headers_mut().remove(header::CONTENT_LENGTH);
        *response.body_mut() = body.into();
    }
    let (status, took) = (response.status(), begun.elapsed());
    if !HEALTH.contains(&path.as_str()) {
        answered.count(status);
    }
    span.record("http.response.status_code", status.as_u16());
    let mut by = vec![
        KeyValue::new("http.request.method", named),
        KeyValue::new("http.response.status_code", i64::from(status.as_u16())),
    ];
    by.extend(route.map(|route| KeyValue::new("http.route", route.to_owned())));
    if status.is_server_error() {
        span.record("error.type", status.as_str());
        span.record("otel.status_code", "ERROR");
        by.push(KeyValue::new("error.type", status.as_str().to_owned()));
    }
    TOOK.record(took.as_secs_f64(), &by);
    span.in_scope(|| {
        let ms = (took.as_secs_f64() * 1e6).round() / 1000.0;
        tracing::info!(
            method = method.as_str(),
            path,
            status = status.as_u16(),
            ms,
            "request"
        );
    });
    response
}

const OF_DATA: &str =
    "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
/// A PDF is shown within one of our own pages: in it is nothing that could be pressed for somebody.
const OF_PDFS: &str =
    "default-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";
const OF_PAGES: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// The policy of the pages, which may also send to these origins.
pub(crate) fn of_pages(send_to: &[String]) -> Result<HeaderValue, header::InvalidHeaderValue> {
    let own = "connect-src 'self'";
    let all = send_to
        .iter()
        .fold(own.to_owned(), |all, one| all + " " + one);
    HeaderValue::from_str(&OF_PAGES.replace(own, &all))
}

/// While the program is about to stop, each answer says that its connection is not to be used again: closed later without a word, it
/// would take a request with it that was just sent.
pub(crate) async fn leaving(
    State(server): State<Arc<Server>>,
    request: Request,
    next: Next,
) -> Response {
    let by_lines = request.version() == Version::HTTP_11;
    let mut response = next.run(request).await;
    if by_lines && *server.draining.borrow() && response.status() != StatusCode::SWITCHING_PROTOCOLS
    {
        let close = HeaderValue::from_static("close");
        response.headers_mut().insert(header::CONNECTION, close);
    }
    response
}

/// The headers of every answer. What a handler has set itself stays. That something is still what he has says nothing of what may be done
/// with it: a browser would put that over what came with it, and refuse a page of ours the PDF it showed before.
pub(crate) async fn headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let kind = response.headers().get(header::CONTENT_TYPE);
    let (policy, framed) = match kind.and_then(|v| v.to_str().ok()) {
        Some(kind) if kind.starts_with("text/html") => (OF_PAGES, "DENY"),
        Some("application/pdf") => (OF_PDFS, "SAMEORIGIN"),
        _ => (OF_DATA, "DENY"),
    };
    let same_origin = HeaderValue::from_static("same-origin");
    let all = [
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (header::REFERRER_POLICY, same_origin.clone()),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            same_origin.clone(),
        ),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            same_origin,
        ),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static(framed)),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(policy),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    let same = response.status() == StatusCode::NOT_MODIFIED;
    let headers = response.headers_mut();
    for (name, value) in all {
        if same && [header::X_FRAME_OPTIONS, header::CONTENT_SECURITY_POLICY].contains(&name) {
            continue;
        }
        headers.entry(name).or_insert(value);
    }
    response
}

/// Marks an answer that may be packed for the way (gzip): one that is the same for everybody who asks it, or one for somebody that
/// no other site had his browser ask for ([`asked_by_us`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MayPack;

/// Whether one of our own pages asked, as the browser says, or a program that shows a token: no other site makes a browser do
/// either. What another site has asked again and again, with something of its own in it, would tell by its packed size what else
/// is in it (BREACH).
pub(crate) fn asked_by_us(headers: &HeaderMap) -> bool {
    headers.contains_key(header::AUTHORIZATION)
        || headers
            .get("sec-fetch-site")
            .is_some_and(|from| from == "same-origin")
}

pub(crate) fn print(answer: &[u8]) -> String {
    hex::encode(&<sha2::Sha256 as sha2::Digest>::digest(answer)[..16])
}

/// An answer that is the same for all who are nobody: known again by a print of what is in it (`ETag`), "not modified" where the
/// asker has it already, kept by him only as long as he asks whether it is still the same (`no-cache`), and packed for the way.
pub(crate) async fn for_all(response: Response, if_none_match: Option<&HeaderValue>) -> Response {
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        let broken = anyhow::anyhow!("an answer that is the same for all broke off");
        return Problem::from(roka_core::Error::from(broken)).into_response();
    };
    let print = format!("\"{}\"", print(&bytes));
    let has = if_none_match
        .and_then(|v| v.to_str().ok())
        .is_some_and(|said| {
            said.split(',').any(|one| {
                let one = one.trim();
                one == "*" || one.trim_start_matches("W/") == print
            })
        });
    let headers = &mut parts.headers;
    if let Ok(print) = HeaderValue::from_str(&print) {
        headers.insert(header::ETAG, print);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    if has {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(header::CONTENT_TYPE);
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, axum::body::Body::empty());
    }
    parts.extensions.insert(MayPack);
    Response::from_parts(parts, axum::body::Body::from(bytes))
}

/// Packs what may be: [`MayPack`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WhereItMay;

impl tower_http::compression::Predicate for WhereItMay {
    fn should_compress<B: axum::body::HttpBody>(&self, response: &axum::http::Response<B>) -> bool {
        response.extensions().get::<MayPack>().is_some()
    }
}

/// A browser asks whether a page of another site may ask at all (a preflight).
pub(crate) fn is_before(method: &Method, headers: &HeaderMap) -> bool {
    method == Method::OPTIONS && headers.contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
}

/// The page of any site may read it: nobody is known there by what a browser sends by itself.
pub(crate) fn from_any_site(mut response: Response) -> Response {
    let headers = response.headers_mut();
    let all = [
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST"),
        (
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "authorization, content-type",
        ),
        (header::ACCESS_CONTROL_MAX_AGE, "600"),
    ];
    for (name, value) in all {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// Lets the pages of the sites listed call here, with the token of a device: they are told so before they ask (a preflight), and
/// with each answer. No cookie is taken from them: what a cookie lets in, only our own pages may ask.
pub(crate) async fn cors(
    State(sites): State<Arc<Vec<String>>>,
    request: Request,
    next: Next,
) -> Response {
    let site = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .filter(|o| sites.iter().any(|s| s == o))
        .and_then(|o| HeaderValue::from_str(o).ok());
    let Some(site) = site else {
        return next.run(request).await;
    };
    let before = is_before(request.method(), request.headers());
    let mut response = if before {
        let mut asked = StatusCode::NO_CONTENT.into_response();
        let headers = asked.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("authorization, content-type, idempotency-key, if-match, try"),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        asked
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, site);
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("retry-after, idempotent-replayed, etag, in-bin"),
    );
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    response
}

/// A place among the requests worked on at once. Who changes something goes before who only looks.
pub(crate) async fn place(
    State(server): State<Arc<Server>>,
    request: Request,
    next: Next,
) -> Response {
    let what = if [Method::GET, Method::HEAD].contains(request.method()) {
        What::Look
    } else {
        What::Act
    };
    coming::worked_on(&server.gate, &server.kept, what, request, |r| next.run(r)).await
}

/// One request more was answered 503.
pub(crate) fn shed() {
    SHED.add(1, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_comes_from_our_own_pages_or_no_browser() {
        let from = |all: &[(&'static str, &'static str)]| {
            let headers = all
                .iter()
                .map(|(n, v)| (HeaderName::from_static(n), HeaderValue::from_static(v)))
                .collect();
            same_site(&headers).is_ok()
        };
        assert!(from(&[]));
        assert!(from(&[
            ("sec-fetch-site", "same-origin"),
            ("origin", "https://whatever")
        ]));
        assert!(!from(&[("sec-fetch-site", "cross-site")]));
        assert!(!from(&[("sec-fetch-site", "same-site")]));
        assert!(from(&[
            ("origin", "https://shop.example.com"),
            ("host", "shop.example.com")
        ]));
        assert!(!from(&[
            ("origin", "https://evil.example.com"),
            ("host", "shop.example.com")
        ]));
        assert!(!from(&[("origin", "null"), ("host", "shop.example.com")]));
    }
}
