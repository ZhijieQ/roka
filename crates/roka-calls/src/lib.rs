//! How the program calls other programs: outside systems, the Gears, and the modules split out one
//! day. One layer for all of them: each other side has a breaker that stops calling it while it is down, their trace goes along,
//! and retries within a call stay within a budget so that a fault is not multiplied. Where the address is not ours to choose, the call goes out through [`Outgoing`].

mod certificate;
mod outgoing;

/// The trace of what is going on, for the headers of whatever HTTP library a call goes by.
pub use certificate::{Good, certificate};
pub use opentelemetry::propagation::Injector;
pub use outgoing::{Answer, Outgoing, Refused, Request, inward};
pub use roka_telemetry::inject;

use std::{
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream::BoxStream};
use http_body_util::BodyExt;
use opentelemetry::{
    KeyValue, global,
    metrics::{Counter, Histogram},
};
use roka_guard::Breaker;
use tracing::{Instrument, field::Empty};
use url::Url;

/// How a call came to nothing.
#[derive(Debug)]
pub enum Failed<E> {
    /// Not made: the other side is down, and this one was let go to give it room. It is no failed try.
    Shut,
    /// It took longer than it may; whether it was done nobody knows.
    TooLong,
    /// The other side answered, and the answer is no: it refused, the input was wrong. It is up.
    Refused(E),
    /// It was not done, for sure: the other side was not reached, or said that it did not get to it.
    NotDone(E),
    /// It went out, and what became of it nobody knows: no answer, or none that says.
    Unknown(E),
}

impl<E> Failed<E> {
    /// Whether the other side may have done it all the same.
    pub fn may_be_done(&self) -> bool {
        matches!(self, Self::TooLong | Self::Unknown(_))
    }
}

impl<E: std::fmt::Display> std::fmt::Display for Failed<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shut => write!(f, "the other side is down; not called"),
            Self::TooLong => write!(f, "it took too long"),
            Self::Refused(e) => write!(f, "refused: {e}"),
            Self::NotDone(e) | Self::Unknown(e) => e.fmt(f),
        }
    }
}

/// How a call did not go well, as whoever made it reads it.
#[derive(Debug)]
pub enum No<E> {
    /// The other side says no: asking again is no better.
    Refused(E),
    /// It was not done, for sure: the other side was not reached, or said that it did not get to it.
    NotDone(E),
    /// It went out, and what became of it nobody knows: no answer, or none that says.
    Unknown(E),
}

impl<E> No<E> {
    pub fn map<F>(self, how: impl FnOnce(E) -> F) -> No<F> {
        match self {
            Self::Refused(e) => No::Refused(how(e)),
            Self::NotDone(e) => No::NotDone(how(e)),
            Self::Unknown(e) => No::Unknown(how(e)),
        }
    }
}

/// What it does to another side to be asked the same twice. Whoever asks has to say so: it decides whether something that went out
/// and was not answered is asked again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Twice<'a> {
    /// It knows it again by this key, and does it once: the number of the payment, of the parcel. It goes along as the
    /// Idempotency-Key.
    Known(&'a str),
    /// It knows it again by something the request says of itself: the number of the order in what is sent, a header of its own.
    InIt,
    /// Nothing worse than once: it only looks, or a second one is no harm.
    Harmless,
    /// It does it twice. Once it went out and what became of it is not known, it is not asked again by itself.
    Double,
}

/// Another program: its name, its breaker, and how long a call to it may take. Where it is, the call says.
pub struct Side {
    pub name: &'static str,
    pub timeout: Duration,
    breaker: Breaker,
    /// What is left for retrying, in tenths: one for each call that succeeded, ten for each retry, a hundred at most.
    budget: Mutex<u32>,
}

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    let what = "how long a call to another program took, by side and outcome";
    global::meter("app")
        .f64_histogram("app.calls.duration")
        .with_unit("s")
        .with_description(what)
        .build()
});
static LET_GO: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.calls.let_go")
        .with_unit("{call}")
        .with_description("calls not made because the other side is down")
        .build()
});
static RETRIED: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.calls.retried")
        .with_unit("{call}")
        .with_description("calls made again within the budget")
        .build()
});

const MOST: u32 = 100;
const RETRY: u32 = 10;

impl Side {
    /// Another program, each call to it taking `timeout` at most.
    pub fn new(name: &'static str, timeout: Duration) -> Self {
        Self {
            name,
            timeout,
            breaker: Breaker::default(),
            budget: Mutex::new(MOST),
        }
    }

    /// Makes one call, as a span of its own whose trace goes along ([`inject`]). `left` is what is left
    /// to what it is part of: a call never takes longer.
    pub async fn call<O, E, A: Future<Output = Result<O, No<E>>>>(
        &self,
        left: Option<Duration>,
        ask: impl FnOnce() -> A,
    ) -> Result<O, Failed<E>> {
        let side = KeyValue::new("side", self.name);
        if !self.breaker.allow() {
            LET_GO.add(1, &[side]);
            return Err(Failed::Shut);
        }
        let span = tracing::info_span!(
            "call",
            otel.name = format!("call {}", self.name),
            otel.kind = "client",
            peer.service = self.name,
            error.type = Empty,
            otel.status_code = Empty
        );
        let (begun, wait) = (
            Instant::now(),
            left.map_or(self.timeout, |left| left.min(self.timeout)),
        );
        let done = tokio::time::timeout(wait, ask())
            .instrument(span.clone())
            .await;
        let slow = done.is_err();
        let (outcome, result) = match done {
            Ok(Ok(answer)) => ("done", Ok(answer)),
            Ok(Err(No::Refused(e))) => ("refused", Err(Failed::Refused(e))),
            Ok(Err(No::NotDone(e))) => ("failed", Err(Failed::NotDone(e))),
            Ok(Err(No::Unknown(e))) => ("failed", Err(Failed::Unknown(e))),
            Err(_) => ("failed", Err(Failed::TooLong)),
        };
        let answered = outcome != "failed";
        self.breaker.done(answered);
        if answered {
            let mut budget = self.budget.lock().unwrap_or_else(PoisonError::into_inner);
            *budget = (*budget + 1).min(MOST);
        } else {
            span.record("error.type", if slow { "timeout" } else { "_OTHER" });
            span.record("otel.status_code", "ERROR");
        }
        TOOK.record(
            begun.elapsed().as_secs_f64(),
            &[side, KeyValue::new("outcome", outcome)],
        );
        result
    }

    /// Makes a call, and makes it again up to `tries` times in all while `again` says the failure may pass and the budget lasts:
    /// retries stay within a tenth of the calls that succeed, so a side that fails is not called ten times as much. Only what may
    /// be done twice goes this way, and only this layer retries: what is under it (an SDK, the HTTP library) does not.
    pub async fn retry<O, E, A: Future<Output = Result<O, No<E>>>>(
        &self,
        left: Option<Duration>,
        tries: u32,
        again: impl Fn(&Failed<E>) -> bool,
        ask: impl Fn() -> A,
    ) -> Result<O, Failed<E>> {
        let begun = Instant::now();
        let mut made = 1;
        loop {
            let left = left.map(|left| left.saturating_sub(begun.elapsed()));
            match self.call(left, &ask).await {
                Err(failed)
                    if made < tries
                        && !matches!(failed, Failed::Shut)
                        && again(&failed)
                        && left != Some(Duration::ZERO)
                        && self.spend() =>
                {
                    made += 1;
                    RETRIED.add(1, &[KeyValue::new("side", self.name)]);
                }
                result => return result,
            }
        }
    }

    fn spend(&self) -> bool {
        let mut budget = self.budget.lock().unwrap_or_else(PoisonError::into_inner);
        let some = budget.checked_sub(RETRY);
        *budget = some.unwrap_or(*budget);
        some.is_some()
    }
}

/// The headers of a call, as the trace writes into them.
struct Headers<'a>(&'a mut http::HeaderMap);

impl Injector for Headers<'_> {
    fn set(&mut self, key: &str, value: String) {
        if let (Ok(name), Ok(value)) = (
            http::HeaderName::from_bytes(key.as_bytes()),
            http::HeaderValue::from_str(&value),
        ) {
            self.0.insert(name, value);
        }
    }
}

/// How long it may take until the other side is reached: after that it was not, and what was to be sent did not go out.
const REACHED: Duration = Duration::from_secs(5);

/// The HTTP client of calls at addresses the deployment sets: it follows no redirect (only the Side tries again), and takes no
/// longer than the Side lets it.
#[derive(Clone)]
pub struct Http {
    first: reqwest::Client,
    /// For what is asked by HTTP/2 and by nothing else.
    #[cfg(feature = "http2")]
    second: reqwest::Client,
}

impl Default for Http {
    fn default() -> Self {
        Self::by_each(|client| client).unwrap_or_else(|_| Self {
            first: reqwest::Client::default(),
            #[cfg(feature = "http2")]
            second: reqwest::Client::default(),
        })
    }
}

impl Http {
    /// The same for a program on this machine that listens at a socket in a folder: every request goes there, whatever its address says.
    pub fn at_socket(socket: &std::path::Path) -> Result<Self, reqwest::Error> {
        Self::by_each(|client| client.unix_socket(socket))
    }

    fn by_each(
        with: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        let client = || {
            let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
            with(client.connect_timeout(REACHED))
        };
        Ok(Self {
            first: client().http1_only().build()?,
            #[cfg(feature = "http2")]
            second: client().http2_prior_knowledge().build()?,
        })
    }

    fn by(&self, version: http::Version) -> &reqwest::Client {
        match version {
            #[cfg(feature = "http2")]
            http::Version::HTTP_2 => &self.second,
            _ => &self.first,
        }
    }
}

/// What a request carries: bytes that are there already, or a stream that goes on as it comes, such as that of a kept file.
pub enum Body {
    Whole(Bytes),
    /// `size` is said to the other side where it is known; many take no body of which it is not.
    Stream {
        size: Option<u64>,
        coming: BoxStream<'static, std::io::Result<Bytes>>,
    },
}

impl Body {
    pub fn stream(
        size: Option<u64>,
        coming: impl Stream<Item = std::io::Result<Bytes>> + Send + 'static,
    ) -> Self {
        Self::Stream {
            size,
            coming: coming.boxed(),
        }
    }
}
impl From<()> for Body {
    fn from((): ()) -> Self {
        Self::Whole(Bytes::new())
    }
}
impl From<Bytes> for Body {
    fn from(all: Bytes) -> Self {
        Self::Whole(all)
    }
}
impl From<Vec<u8>> for Body {
    fn from(all: Vec<u8>) -> Self {
        Self::Whole(all.into())
    }
}
impl From<String> for Body {
    fn from(all: String) -> Self {
        Self::Whole(all.into())
    }
}

/// Where a request goes that somebody made for the side at `base`: there and nowhere else. It says a path, which stands behind that
/// of the base, or the whole address, which has to be one of the base's. None: it would go elsewhere.
pub fn within(base: &str, asked: &http::Uri) -> Option<Url> {
    let base = Url::parse(base).ok()?;
    let under = base.path().trim_end_matches('/').to_owned();
    let mut to = base.clone();
    if asked.host().is_some() {
        to = Url::parse(&asked.to_string()).ok()?;
        if to.origin() != base.origin() || !to.username().is_empty() || to.password().is_some() {
            return None;
        }
    } else {
        to.set_path(&format!("{under}{}", asked.path()));
        to.set_query(asked.query());
    }
    // As it is sent: what goes up (`..`) is gone up by now.
    let rest = to.path().strip_prefix(&under)?;
    (rest.is_empty() || rest.starts_with('/')).then_some(to)
}

/// What went wrong on the way, by all that led to it (the name is not known, nobody listens there, its certificate): not done where
/// the other side was not reached, else not known. It does not show where it went, for the address may hold what the deployment is
/// known by there.
pub fn on_the_way(error: reqwest::Error) -> No<String> {
    let reached = !error.is_connect();
    let error = error.without_url();
    let mut said = error.to_string();
    let mut from = std::error::Error::source(&error);
    while let Some(error) = from {
        let more = error.to_string();
        if !said.contains(&more) {
            said = format!("{said}: {more}");
        }
        from = error.source();
    }
    if reached {
        No::Unknown(said)
    } else {
        No::NotDone(said)
    }
}

/// Sends one request as it is, with the trace, and gives what came back whatever its status: `most` bytes of it, more is as good as
/// no answer.
pub async fn send(
    http: &Http,
    to: Url,
    request: http::Request<Body>,
    most: usize,
) -> Result<http::Response<Bytes>, No<String>> {
    let (parts, body) = request.into_parts();
    let mut headers = parts.headers;
    inject(&mut Headers(&mut headers));
    let mut asked = http.by(parts.version).request(parts.method, to);
    match body {
        Body::Whole(all) => asked = asked.body(all),
        Body::Stream { size, coming } => {
            if let Some(size) = size {
                headers.insert(http::header::CONTENT_LENGTH, size.into());
            }
            asked = asked.body(reqwest::Body::wrap_stream(coming));
        }
    }
    let came = asked.headers(headers).send().await.map_err(on_the_way)?;
    read(came, most).await.map_err(|cut| match cut {
        Cut::Off(error) => on_the_way(error),
        Cut::TooLarge => No::Unknown(format!("the answer is larger than {most} bytes")),
    })
}

/// Why an answer was not read to its end.
enum Cut {
    TooLarge,
    Off(reqwest::Error),
}

/// Reads an answer: more than `most` bytes are not taken in, nor begun with where it says how long it is. What stands behind it
/// (trailers) is put with its headers.
async fn read(came: reqwest::Response, most: usize) -> Result<http::Response<Bytes>, Cut> {
    if came.content_length().is_some_and(|n| n > most as u64) {
        return Err(Cut::TooLarge);
    }
    let (mut parts, mut body) = http::Response::<reqwest::Body>::from(came).into_parts();
    let mut all = Vec::new();
    while let Some(frame) = body.frame().await {
        match frame.map_err(Cut::Off)?.into_data() {
            Ok(some) if all.len() + some.len() > most => return Err(Cut::TooLarge),
            Ok(some) => all.extend_from_slice(&some),
            Err(behind) => parts
                .headers
                .extend(behind.into_trailers().unwrap_or_default()),
        }
    }
    Ok(http::Response::from_parts(parts, all.into()))
}

/// What an answer is by its status, where the other side says no more by it than HTTP does: 2xx is one; 429 was not done; 408 and 5xx
/// say nothing of whether it was. Any other is a refusal, a redirect too: what is asked goes to one place, and asking it again is no
/// better.
pub fn usual(answer: http::Response<Bytes>) -> Result<http::Response<Bytes>, No<String>> {
    let status = answer.status();
    if status.is_success() {
        return Ok(answer);
    }
    let said = String::from_utf8_lossy(answer.body());
    let said: String = said.trim().chars().take(300).collect();
    let said = if said.is_empty() {
        status.to_string()
    } else {
        format!("{status}: {said}")
    };
    Err(if status == http::StatusCode::TOO_MANY_REQUESTS {
        No::NotDone(said)
    } else if status.is_server_error() || status == http::StatusCode::REQUEST_TIMEOUT {
        No::Unknown(said)
    } else {
        No::Refused(said)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, time::Duration};

    const SOON: Duration = Duration::from_secs(1);

    async fn fine() -> Result<(), No<&'static str>> {
        Ok(())
    }

    #[test]
    fn a_request_for_a_side_goes_nowhere_else() {
        let to = |base: &str, asked: &str| {
            within(base, &asked.parse().unwrap()).map(|url| url.to_string())
        };
        let base = "https://pay.example.com/v1/";
        for (asked, goes) in [
            (
                "/charges?limit=3",
                "https://pay.example.com/v1/charges?limit=3",
            ),
            ("/", "https://pay.example.com/v1/"),
            (
                "https://pay.example.com/v1/charges",
                "https://pay.example.com/v1/charges",
            ),
            (
                "//evil.example/x",
                "https://pay.example.com/v1//evil.example/x",
            ),
        ] {
            assert_eq!(to(base, asked).as_deref(), Some(goes), "{asked}");
        }
        for elsewhere in [
            "/../admin",
            "/%2e%2e/admin",
            "https://pay.example.com/v10",
            "https://pay.example.com:8443/v1/charges",
            "http://pay.example.com/v1/charges",
            "https://evil.example/v1/charges",
            "https://me@pay.example.com/v1/charges",
            "charges",
        ] {
            assert_eq!(to(base, elsewhere), None, "{elsewhere}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_takes_no_longer_than_it_may_nor_than_is_left() {
        let side = Side::new("slow", Duration::from_millis(50));
        let never = || std::future::pending::<Result<(), No<&str>>>();
        for (left, wait) in [(None, 50), (Some(Duration::from_millis(20)), 20)] {
            let begun = tokio::time::Instant::now();
            assert!(matches!(side.call(left, never).await, Err(Failed::TooLong)));
            assert_eq!(begun.elapsed().as_millis(), wait);
        }
    }

    #[tokio::test]
    async fn retries_stay_within_the_budget_and_a_no_is_an_answer() {
        let side = Side::new("flaky", SOON);
        let made = RefCell::new(0);
        let fails = || {
            *made.borrow_mut() += 1;
            std::future::ready(Err::<(), _>(No::Unknown("down")))
        };
        // The budget begins full: ten retries. The breaker stays open, for all of it is over within a second.
        for _ in 0..5 {
            let _ = side.retry(None, 4, |_| true, fails).await;
        }
        assert_eq!(*made.borrow(), 5 + 10);
        let side = Side::new("strict", SOON);
        for _ in 0..50 {
            assert!(matches!(
                side.call(None, async || Err::<(), _>(No::Refused("no")))
                    .await,
                Err(Failed::Refused("no"))
            ));
        }
        side.call(None, fine).await.unwrap();
    }

    #[test]
    fn an_answer_is_told_by_its_status() {
        let of = |status: u16| {
            let mut answer = http::Response::new(Bytes::from_static(b"because"));
            *answer.status_mut() = http::StatusCode::from_u16(status).unwrap();
            match usual(answer) {
                Ok(_) => "done",
                Err(No::Refused(said)) => {
                    assert!(said.ends_with(": because"), "{said}");
                    "refused"
                }
                Err(No::NotDone(_)) => "not done",
                Err(No::Unknown(_)) => "unknown",
            }
        };
        for (status, is) in [
            (204, "done"),
            (301, "refused"),
            (404, "refused"),
            (408, "unknown"),
            (429, "not done"),
            (500, "unknown"),
            (503, "unknown"),
        ] {
            assert_eq!(of(status), is, "{status}");
        }
    }

    #[tokio::test]
    async fn one_that_is_not_reached_was_not_asked_and_says_why() {
        // Bound and let go again: nobody listens there.
        let there = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = there.local_addr().unwrap();
        drop(there);
        let to = Url::parse(&format!("http://{at}/secret")).unwrap();
        let request = http::Request::post("/").body(().into()).unwrap();
        let Err(No::NotDone(said)) = send(&Http::default(), to, request, 100).await else {
            panic!("it was not reached")
        };
        assert!(
            said.contains("refused") && !said.contains("secret"),
            "{said}"
        );
        // Reached, and hung up on: it may have been done.
        let there = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = Url::parse(&format!("http://{}/", there.local_addr().unwrap())).unwrap();
        tokio::spawn(async move {
            let (mut one, _) = there.accept().await.unwrap();
            let mut some = [0; 100];
            tokio::io::AsyncReadExt::read(&mut one, &mut some)
                .await
                .unwrap();
        });
        let request = http::Request::post("/").body(().into()).unwrap();
        let got = send(&Http::default(), to, request, 100).await;
        assert!(matches!(got, Err(No::Unknown(_))), "{got:?}");
    }
}
