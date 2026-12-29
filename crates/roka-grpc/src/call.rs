//! One call: it becomes the request of the address it is of, goes through the same door as any other, and what comes back is told as
//! gRPC tells it.

use std::{
    collections::HashMap,
    convert::Infallible,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::{Body, BodyDataStream, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue, Method as Verb, Response, StatusCode, header},
};
use bytes::{Buf, Bytes, BytesMut};
use futures_util::{Stream, StreamExt, stream};
use http_body::Frame;
use http_body_util::StreamBody;
use prost::Message as _;
use roka_core::Refusal;
use roka_web::{LiveAnswers, Problem, Server, Waits};
use tokio::time::sleep;
use tower::ServiceExt;

use crate::{
    AT,
    shape::{Method, Shape},
    status::{Code, Ended, KIND, well},
    told::{Described, HEALTH, Health, HealthAsked, REFLECTION, Reflected},
    turn::{self, FRAME},
};

/// What stands in a call beside its body: where it goes, and little behind the question mark.
const BESIDE_THE_BODY: usize = 64 << 10;
/// What a tool asks when it wants to know what there is.
const LITTLE: usize = 64 << 10;
/// How often it is looked whether the program is still as ready as it was said.
const LOOKS: Duration = Duration::from_secs(1);

/// What a caller says of itself and gRPC has no use for, or what is of the message as it was sent.
const LEFT: [HeaderName; 9] = [
    header::ACCEPT,
    header::ACCEPT_ENCODING,
    header::CONTENT_ENCODING,
    header::CONTENT_LENGTH,
    header::CONTENT_TYPE,
    header::COOKIE,
    header::IF_NONE_MATCH,
    header::RANGE,
    header::TE,
];
/// What an address says beside its answer.
const TOLD: [&str; 5] = [
    "deprecation",
    "etag",
    "idempotent-replayed",
    "link",
    "sunset",
];
/// Said where there is no answer: what stands in its place says nothing.
const ANSWER: HeaderName = HeaderName::from_static("answer");

pub(crate) struct Calls {
    shape: Shape,
    described: Described,
    /// By the address of a method, `/shop.OrdersService/Refund`, with how much may be sent to it.
    methods: HashMap<String, (Method, usize)>,
    server: Arc<Server>,
    router: Router,
    system: String,
}

/// Whether a request is one of gRPC, by what it says it carries.
pub(crate) fn is_call(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).map(HeaderValue::as_bytes);
    let rest = kind.and_then(|kind| kind.strip_prefix(KIND.as_bytes()));
    rest.is_some_and(|rest| matches!(rest.first(), None | Some(b'+' | b';')))
}

type Answer = Result<Response<Body>, Ended>;

impl Calls {
    pub(crate) fn new(shape: Shape, server: Arc<Server>, router: Router, system: &str) -> Self {
        let most: HashMap<_, _> = server
            .endpoints()
            .iter()
            .map(|one| (one.name(), one.most_sent()))
            .collect();
        let methods = shape.services.iter().flat_map(|service| {
            service.methods.iter().map(|method| {
                let at = format!("/{}.{}/{}", shape.package, service.name, method.name);
                let most = most.get(method.of.as_str()).copied().unwrap_or(LITTLE);
                (at, (method.clone(), most))
            })
        });
        Self {
            methods: methods.collect(),
            described: Described::of(&shape),
            shape,
            system: system.to_owned(),
            server,
            router,
        }
    }

    pub(crate) async fn answer(self: Arc<Self>, request: Request) -> Response<Body> {
        let kind = request.headers().get(header::CONTENT_TYPE);
        let kind = kind.map(HeaderValue::as_bytes).unwrap_or_default();
        if kind.starts_with(b"application/grpc+") && !kind.starts_with(b"application/grpc+proto") {
            let mut other = Response::new(Body::empty());
            *other.status_mut() = StatusCode::UNSUPPORTED_MEDIA_TYPE;
            return other;
        }
        let packed = request.headers().get("grpc-encoding");
        if packed.is_some_and(|how| how != "identity") {
            let no = Ended::new(Code::Unimplemented, "nothing packed is taken").alone();
            let (mut parts, body) = no.into_parts();
            let none = HeaderValue::from_static("identity");
            parts.headers.insert("grpc-accept-encoding", none);
            return Response::from_parts(parts, body);
        }
        let answer = self.called(request).await;
        answer.unwrap_or_else(|ended| ended.alone())
    }

    async fn called(self: Arc<Self>, request: Request) -> Answer {
        let until = match request.headers().get("grpc-timeout") {
            Some(said) => {
                let within = within(said.as_bytes())
                    .ok_or_else(|| Ended::new(Code::InvalidArgument, "grpc-timeout"))?;
                Instant::now().checked_add(within)
            }
            None => None,
        };
        let at = request.uri().path();
        if !self.server.answers() && !at.starts_with(&format!("/{HEALTH}/")) {
            return Err(Ended::new(Code::Unavailable, "it takes no calls"));
        }
        if let Some((method, _)) = self.methods.get(at) {
            return if method.live {
                self.clone().live(request, until).await
            } else {
                self.once(request, until).await
            };
        }
        let (service, method) = at
            .strip_prefix('/')
            .and_then(|at| at.split_once('/'))
            .unwrap_or_default();
        match (service, method) {
            (HEALTH, "Check") => self.check(request).await,
            (HEALTH, "Watch") => self.watch(request).await,
            (one, "ServerReflectionInfo") if REFLECTION.contains(&one) => {
                self.reflect(request).await
            }
            _ => Err(Ended::new(Code::Unimplemented, "there is no such method")),
        }
    }

    fn no(&self, no: Refusal) -> Ended {
        Ended::of(no, &self.system)
    }

    fn failed(&self, error: roka_core::Error) -> Ended {
        Ended::of_problem(&Problem(error).json(), None, &self.system)
    }

    /// The one message a call brings.
    async fn message(&self, body: Body, most: usize) -> Result<Bytes, Ended> {
        let all = self.server.whole(body, most + FRAME).await;
        let mut all = all.map_err(|error| match error {
            roka_core::Error::Refused(no) => self.no(*no),
            other @ roka_core::Error::Failed(_) => self.failed(other),
        })?;
        let head = all.split_to(all.len().min(FRAME));
        match (framed(&head), all.len()) {
            (Some(Ok(says)), is) if says == is => Ok(all),
            (Some(Err(ended)), _) => Err(ended),
            _ => Err(Ended::new(Code::InvalidArgument, "it is no one message")),
        }
    }

    /// The request of the address this is a call of.
    async fn request(
        &self,
        request: Request,
        until: Option<Instant>,
    ) -> Result<(Request, usize), Ended> {
        let (mut parts, body) = request.into_parts();
        let Some((method, most)) = self.methods.get(parts.uri.path()) else {
            return Err(Ended::new(Code::Unimplemented, "there is no such method"));
        };
        let sent = self.message(body, most + BESIDE_THE_BODY).await?;
        let asked = turn::asked(&sent, method, &self.shape.messages).map_err(|no| self.no(*no))?;
        let internal = |_| Ended::new(Code::Internal, "it has no address");
        parts.uri = asked.address.parse().map_err(internal)?;
        parts.method = Verb::from_bytes(method.verb.as_bytes())
            .map_err(|_| Ended::new(Code::Internal, "it has no method"))?;
        for one in LEFT {
            parts.headers.remove(one);
        }
        let body = match asked.body {
            Some(body) => {
                let json = HeaderValue::from_static("application/json");
                parts.headers.insert(header::CONTENT_TYPE, json);
                Body::from(body)
            }
            None => Body::empty(),
        };
        if let Some(until) = until {
            let left = until.saturating_duration_since(Instant::now());
            parts.extensions.insert(Waits(left));
        }
        Ok((Request::from_parts(parts, body), method.gives))
    }

    /// What an address says that comes to nothing.
    async fn refused(&self, answer: Response<Body>) -> Ended {
        let again = answer.headers().get(header::RETRY_AFTER);
        let again = again.and_then(|after| after.to_str().ok()?.parse().ok());
        let said = to_bytes(answer.into_body(), usize::MAX).await;
        Ended::of_problem(&said.unwrap_or_default(), again, &self.system)
    }

    fn told(&self, json: Option<&[u8]>, gives: usize) -> Result<Bytes, Ended> {
        let told = turn::out(json, gives, &self.shape.messages);
        told.map(Bytes::from).map_err(|error| {
            tracing::error!(%error, "an answer that cannot be told in gRPC");
            Ended::new(Code::Internal, "the answer is not as it is described")
        })
    }

    async fn once(&self, request: Request, until: Option<Instant>) -> Answer {
        let (request, gives) = self.request(request, until).await?;
        let Ok(answer) = self.router.clone().oneshot(request).await;
        if !answer.status().is_success() {
            return Err(self.refused(answer).await);
        }
        let (parts, body) = answer.into_parts();
        let json = to_bytes(body, usize::MAX).await;
        let json = json.map_err(|_| Ended::new(Code::Unavailable, "the answer broke off"))?;
        let json = Some(&*json).filter(|json| !json.is_empty());
        let frames = [
            Frame::data(self.told(json, gives)?),
            Frame::trailers(well()),
        ];
        let mut told = sent(stream::iter(frames));
        for name in TOLD {
            if let Some(value) = parts.headers.get(name) {
                told.headers_mut().insert(name, value.clone());
            }
        }
        if json.is_none() {
            told.headers_mut()
                .insert(ANSWER, HeaderValue::from_static("none"));
        }
        Ok(told)
    }

    async fn live(self: Arc<Self>, request: Request, until: Option<Instant>) -> Answer {
        let (mut request, gives) = self.request(request, until).await?;
        LiveAnswers::wanted(request.extensions_mut());
        let Ok(answer) = self.router.clone().oneshot(request).await;
        let Some(live) = LiveAnswers::of(&answer) else {
            return Err(self.refused(answer).await);
        };
        let all = stream::unfold(Some((self, live)), move |state| async move {
            let (calls, mut live) = state?;
            let runs_out = async {
                match until {
                    Some(until) => sleep(until.saturating_duration_since(Instant::now())).await,
                    None => std::future::pending().await,
                }
            };
            let ended = tokio::select! {
                next = live.next() => match next {
                    Some(Ok(json)) => match calls.told(Some(&json), gives) {
                        Ok(told) => return Some((Frame::data(told), Some((calls, live)))),
                        Err(ended) => ended,
                    },
                    Some(Err(why)) => Ended::of_problem(&why, None, &calls.system),
                    None => Ended::new(Code::Unavailable, "the program stops"),
                },
                () = runs_out => Ended::new(Code::DeadlineExceeded, "took_too_long"),
            };
            Some((Frame::trailers(ended.headers()), None))
        });
        Ok(sent(all))
    }

    fn health(&self) -> Health {
        let status = if self.server.answers() && self.server.is_ready() {
            1
        } else {
            2
        };
        Health { status }
    }

    async fn asked_health(&self, request: Request) -> Result<(), Ended> {
        let sent = self.message(request.into_body(), LITTLE).await?;
        let asked = HealthAsked::decode(sent);
        let asked = asked.map_err(|_| Ended::new(Code::InvalidArgument, "malformed"))?;
        if self.described.serves(&asked.service) {
            Ok(())
        } else {
            Err(Ended::new(Code::NotFound, "there is no such service"))
        }
    }

    async fn check(&self, request: Request) -> Answer {
        self.asked_health(request).await?;
        let frames = [message(&self.health()), Frame::trailers(well())];
        Ok(sent(stream::iter(frames)))
    }

    async fn watch(self: Arc<Self>, request: Request) -> Answer {
        self.asked_health(request).await?;
        let all = stream::unfold(None, move |before| {
            let calls = self.clone();
            async move {
                loop {
                    let now = calls.health();
                    if before != Some(now) {
                        return Some((message(&now), Some(now)));
                    }
                    sleep(LOOKS).await;
                }
            }
        });
        Ok(sent(all))
    }

    /// Told to whom the description of the interface is, as the file is: by the same door.
    async fn reflect(self: Arc<Self>, request: Request) -> Answer {
        let (parts, body) = request.into_parts();
        let mut asks = Request::new(Body::empty());
        *asks.uri_mut() = axum::http::Uri::from_static(AT);
        *asks.headers_mut() = parts.headers;
        *asks.extensions_mut() = parts.extensions;
        for one in LEFT {
            asks.headers_mut().remove(one);
        }
        let Ok(may) = self.router.clone().oneshot(asks).await;
        match may.status() {
            StatusCode::NOT_FOUND => {
                return Err(Ended::new(Code::Unimplemented, "what there is is not told"));
            }
            status if !status.is_success() => return Err(self.refused(may).await),
            _ => {}
        }
        let asked = Messages {
            body: body.into_data_stream(),
            left: BytesMut::new(),
        };
        let all = stream::unfold(Some((self, asked)), |state| async move {
            let (calls, mut asked) = state?;
            let next = asked.next().await.and_then(|next| {
                let next = next.map(Reflected::decode).transpose();
                next.map_err(|_| Ended::new(Code::InvalidArgument, "malformed"))
            });
            Some(match next {
                Ok(Some(one)) => {
                    let told = message(&calls.described.answer(one));
                    (told, Some((calls, asked)))
                }
                Ok(None) => (Frame::trailers(well()), None),
                Err(ended) => (Frame::trailers(ended.headers()), None),
            })
        });
        Ok(sent(all))
    }
}

/// How long a message is that begins so; none where that is no beginning.
fn framed(head: &[u8]) -> Option<Result<usize, Ended>> {
    let (packed, size) = head.split_first()?;
    if *packed != 0 {
        let no = Ended::new(Code::Unimplemented, "nothing packed is taken");
        return Some(Err(no));
    }
    let size = u32::from_be_bytes(size.try_into().ok()?);
    usize::try_from(size).ok().map(Ok)
}

/// The messages of a call that brings one after the other.
struct Messages {
    body: BodyDataStream,
    left: BytesMut,
}

impl Messages {
    async fn next(&mut self) -> Result<Option<Bytes>, Ended> {
        loop {
            if let Some(size) = self.left.get(..FRAME).and_then(framed) {
                let size = size?;
                if size > LITTLE {
                    return Err(Ended::new(Code::InvalidArgument, "body_too_large"));
                }
                if self.left.len() >= FRAME + size {
                    self.left.advance(FRAME);
                    return Ok(Some(self.left.split_to(size).freeze()));
                }
            }
            match self.body.next().await {
                Some(Ok(some)) => self.left.extend_from_slice(&some),
                Some(Err(_)) => return Err(Ended::new(Code::Unavailable, "it broke off")),
                None => return Ok(None),
            }
        }
    }
}

fn message(one: &impl prost::Message) -> Frame<Bytes> {
    let mut out = vec![0; FRAME];
    // It fails only where there is no room, and a vector makes some.
    let _ = one.encode(&mut out);
    Frame::data(turn::framed(out).into())
}

fn sent(all: impl Stream<Item = Frame<Bytes>> + Send + 'static) -> Response<Body> {
    let all = StreamBody::new(all.map(Ok::<_, Infallible>));
    let mut answer = Response::new(Body::new(all));
    answer.headers_mut().insert(header::CONTENT_TYPE, KIND);
    answer
}

/// `250m` is a quarter of a second.
fn within(said: &[u8]) -> Option<Duration> {
    let (unit, n) = said.split_last()?;
    if n.is_empty() || n.len() > 8 || !n.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n: u64 = std::str::from_utf8(n).ok()?.parse().ok()?;
    Some(match unit {
        b'H' => Duration::from_secs(n * 3600),
        b'M' => Duration::from_secs(n * 60),
        b'S' => Duration::from_secs(n),
        b'm' => Duration::from_millis(n),
        b'u' => Duration::from_micros(n),
        b'n' => Duration::from_nanos(n),
        _ => return None,
    })
}
