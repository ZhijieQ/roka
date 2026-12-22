//! What goes around every request: its span and its line in the log, the headers of the answer, a place among those worked on at
//! once, how many one caller may make, and where it comes from.

use std::{
    net::{IpAddr, SocketAddr},
    num::NonZeroU32,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures_util::FutureExt;
use governor::{
    DefaultKeyedRateLimiter, Quota, RateLimiter,
    clock::{Clock, DefaultClock},
};
use opentelemetry::{
    KeyValue, global,
    metrics::{Counter, Histogram},
    propagation::Extractor,
};
use roka_core::{Caller, Error, Origin, Refusal, Result};
use roka_guard::What;
use tracing::{Instrument, field::Empty};

use crate::{Problem, Server, coming};

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    let what = "how long a request took, by route and status class";
    global::meter("app")
        .f64_histogram("app.http.duration")
        .with_unit("s")
        .with_description(what)
        .build()
});
static SHED: LazyLock<Counter<u64>> = LazyLock::new(|| {
    let what = "requests answered 503 because too many were being worked on";
    global::meter("app")
        .u64_counter("app.http.shed")
        .with_description(what)
        .build()
});

/// Whose requests are counted together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Who {
    Account([u8; 16]),
    /// Of IPv6 what one subscriber is given, the first 64 bits.
    Address(IpAddr),
}

/// So many requests a second each caller may make, and so many at once. Counted by each instance for itself, in memory: enough to
/// stop a script that runs away; it is no quota.
pub(crate) struct Limits {
    all: Arc<DefaultKeyedRateLimiter<Who>>,
    began: Instant,
    /// Seconds since then after which the next one clears up.
    tidy_at: AtomicU64,
}

/// How often those are let go that would be full again by now: nothing is lost by it. Looking for them goes over all there are, so
/// it is no request that does it: whoever comes from many addresses would make every one of them dear.
const TIDY: u64 = 10;

/// How many times as much an address may ask for that stands for a whole office.
const OFFICE: u32 = 5;

impl Limits {
    pub fn new((rate, burst): (u32, u32)) -> Self {
        let some = |n: u32| NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN);
        let quota = Quota::per_second(some(rate * OFFICE)).allow_burst(some(burst * OFFICE));
        Self {
            all: Arc::new(RateLimiter::keyed(quota)),
            began: Instant::now(),
            tidy_at: AtomicU64::new(TIDY),
        }
    }

    /// Has those let go that are full again, where it is time and nobody else has.
    fn tidy(&self, now: Instant) {
        let now = now.duration_since(self.began).as_secs();
        let next = |at| (now >= at).then_some(now + TIDY);
        let mine = self
            .tidy_at
            .try_update(Ordering::Relaxed, Ordering::Relaxed, next);
        if mine.is_err() {
            return;
        }
        let all = self.all.clone();
        tokio::task::spawn_blocking(move || {
            all.retain_recent();
            all.shrink_to_fit();
        });
    }

    /// Counts one request; 429 where there are too many, with when there is room again.
    pub fn take(&self, caller: &Caller) -> Result<()> {
        self.tidy(Instant::now());
        // Somebody by himself uses up his share faster than an office does.
        let (who, weight) = match (caller.key, caller.account) {
            (Some(key), _) => (Who::Account(key.into_bytes()), OFFICE),
            (None, Some(account)) => (Who::Account(account.uuid().into_bytes()), OFFICE),
            (None, None) => (Who::Address(caller.origin.network()), 1),
        };
        let weight = NonZeroU32::new(weight).unwrap_or(NonZeroU32::MIN);
        match self.all.check_key_n(&who, weight) {
            Ok(Ok(())) | Err(_) => Ok(()),
            Ok(Err(not)) => {
                let after = not.wait_time_from(DefaultClock::default().now());
                Err(Refusal::new(429, "too_many_requests")
                    .again_in(after)
                    .into())
            }
        }
    }
}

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
pub(crate) async fn logged(request: Request, next: Next) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("unknown", MatchedPath::as_str);
    let (method, path, route) = (
        request.method().clone(),
        request.uri().path().to_owned(),
        format!("{} {route}", request.method()),
    );
    let span = tracing::info_span!(parent: None, "request", otel.name = route, otel.kind = "server", http.response.status_code = Empty, otel.status_code = Empty);
    roka_telemetry::link(&span, &Headers(request.headers()));
    let begun = Instant::now();
    let reads = method == Method::GET || method == Method::HEAD;
    let work = async move {
        let done = std::panic::AssertUnwindSafe(next.run(request))
            .catch_unwind()
            .await;
        done.unwrap_or_else(|_| Problem(Error::Failed(anyhow::anyhow!("panic"))).into_response())
    }
    .instrument(span.clone());
    let response = if reads {
        work.await
    } else {
        let done = tokio::spawn(work).await;
        done.unwrap_or_else(|e| Problem(Error::Failed(e.into())).into_response())
    };
    let (status, took) = (response.status(), begun.elapsed());
    span.record("http.response.status_code", status.as_u16());
    if status.is_server_error() {
        span.record("otel.status_code", "ERROR");
    }
    let class = format!("{}xx", status.as_u16() / 100);
    TOOK.record(
        took.as_secs_f64(),
        &[
            KeyValue::new("route", route),
            KeyValue::new("status", class),
        ],
    );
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
pub(crate) const OF_PAGES: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// The headers of every answer. What a handler has set itself stays.
pub(crate) async fn headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let page = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|kind| kind.starts_with("text/html"));
    let same_origin = HeaderValue::from_static("same-origin");
    let policy = if page { OF_PAGES } else { OF_DATA };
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
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(policy),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    let headers = response.headers_mut();
    for (name, value) in all {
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

/// An answer that is the same for all who are nobody: known again by a print of what is in it (`ETag`), "not modified" where the
/// asker has it already, kept by him only as long as he asks whether it is still the same (`no-cache`), and packed for the way.
pub(crate) async fn for_all(response: Response, if_none_match: Option<&HeaderValue>) -> Response {
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return Problem::from(Refusal::new(500, "answer_lost")).into_response();
    };
    let print = format!(
        "\"{}\"",
        hex::encode(
            &sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix(&bytes))[..16]
        )
    );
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
        parts.status = axum::http::StatusCode::NOT_MODIFIED;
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
    let before = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = if before {
        let mut asked = axum::http::StatusCode::NO_CONTENT.into_response();
        let headers = asked.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("authorization, content-type, idempotency-key, if-match"),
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
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    response
}

/// A place among the requests worked on at once. Who changes something goes before who only looks.
pub(crate) async fn place(
    State(server): State<Arc<Server>>,
    request: Request,
    next: Next,
) -> Response {
    let what = if request.method() == Method::GET {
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

    fn from(n: u32) -> Caller {
        let address = IpAddr::from(std::net::Ipv4Addr::from(n));
        Caller::anonymous(Origin {
            address: Some(address),
            ..Origin::default()
        })
    }

    #[tokio::test]
    async fn those_whose_share_is_whole_again_are_let_go_of_from_time_to_time() {
        let limits = Limits::new((1_000_000, 1));
        for n in 0..1000 {
            limits.take(&from(n)).unwrap();
        }
        assert_eq!(limits.all.len(), 1000, "no request looks through them");
        limits.tidy(limits.began + std::time::Duration::from_secs(TIDY));
        let gone = async {
            while !limits.all.is_empty() {
                tokio::task::yield_now().await;
            }
        };
        let within = std::time::Duration::from_secs(5);
        tokio::time::timeout(within, gone).await.unwrap();
        // The next time is so much later.
        assert_eq!(limits.tidy_at.load(Ordering::Relaxed), 2 * TIDY);
    }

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
