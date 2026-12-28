use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{
        ConnectInfo, FromRequestParts, Request, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code},
    },
    http::{HeaderMap, HeaderValue, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{
    StreamExt,
    stream::{self, AbortHandle, Abortable, BoxStream, SelectAll},
};
use roka_core::Refusal;
use serde::Deserialize;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until};
use tower::ServiceExt;

use crate::{
    Problem, Server,
    around::same_site,
    live::{ForLine, Given, OnLine},
};

pub(crate) const AT: &str = "/api/live";
const BEATS: Duration = Duration::from_secs(15);
const TAKEN_FOR_GONE: Duration = Duration::from_secs(45);
const NOTHING_HEARD: Duration = Duration::from_secs(10);
const MOST_ON_ONE: usize = 200;
const ASKED_AGAIN: usize = 3;
const SOON: u64 = 3;
const LONGEST_MESSAGE: usize = 64 << 10;
const READ_BUFFER: usize = 4 << 10;

#[derive(Deserialize)]
#[serde(untagged)]
enum Said {
    Hear {
        hear: u32,
        at: String,
        #[serde(default)]
        has: Option<String>,
        #[serde(default)]
        headers: HashMap<String, String>,
    },
    Leave {
        leave: u32,
    },
}

#[derive(Clone)]
struct Line {
    server: Arc<Server>,
    asked: Router,
}

struct By {
    headers: HeaderMap,
    from: Option<ConnectInfo<SocketAddr>>,
}

pub(crate) fn router(server: &Arc<Server>, asked: Router) -> Router {
    let server = server.clone();
    Router::new()
        .route(AT, get(open))
        .with_state(Line { server, asked })
}

async fn open(State(line): State<Line>, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    if *line.server.draining.borrow() {
        return Problem::from(Refusal::new(503, "not_ready")).into_response();
    }
    let mut headers = parts.headers.clone();
    if line.server.lists(&headers) {
        headers.remove(header::COOKIE);
    } else if let Err(error) = same_site(&headers) {
        return Problem(error).into_response();
    }
    let Ok(upgrade) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
        return Problem::from(Refusal::new(400, "no_websocket")).into_response();
    };
    for of_the_line in [
        header::UPGRADE,
        header::CONNECTION,
        header::SEC_WEBSOCKET_KEY,
        header::SEC_WEBSOCKET_VERSION,
        header::SEC_WEBSOCKET_EXTENSIONS,
        header::SEC_WEBSOCKET_PROTOCOL,
    ] {
        headers.remove(of_the_line);
    }
    let from = parts.extensions.get().copied();
    upgrade
        .max_message_size(LONGEST_MESSAGE)
        .max_frame_size(LONGEST_MESSAGE)
        .read_buffer_size(READ_BUFFER)
        .write_buffer_size(0)
        .on_upgrade(move |socket| async move { line.goes_on(socket, By { headers, from }).await })
}

type Next = (u32, Option<Given>);

impl Line {
    async fn goes_on(self, mut socket: WebSocket, by: By) {
        let mut ends = self.server.ends();
        let stops = async move { ends.come().await };
        let mut stops = std::pin::pin!(stops);
        let mut hears: HashMap<u32, AbortHandle> = HashMap::new();
        let mut given: SelectAll<BoxStream<'static, Next>> = SelectAll::new();
        let (mut there, mut idle) = (Instant::now(), Instant::now() + NOTHING_HEARD);
        let mut beats = interval_at(Instant::now() + BEATS, BEATS);
        beats.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let sent = tokio::select! {
                biased;
                () = &mut stops => return bye(socket, close_code::AWAY).await,
                said = socket.recv() => {
                    let Some(Ok(said)) = said else {
                        return;
                    };
                    there = Instant::now();
                    let Message::Text(said) = said else {
                        continue;
                    };
                    match serde_json::from_str(&said) {
                        Ok(Said::Hear { hear, .. }) if hears.len() >= MOST_ON_ONE && !hears.contains_key(&hear) => {
                            let no = Problem::from(Refusal::new(429, "line_full"));
                            socket.send(of(hear, Given::End(no.json()))).await
                        }
                        Ok(Said::Hear { hear, at, has, headers }) => {
                            let (stop, stopped) = AbortHandle::new_pair();
                            let one = self.answers(&by, &at, has, &headers);
                            let one = one.map(Some).chain(stream::iter([None]));
                            given.push(Abortable::new(one.map(move |next| (hear, next)), stopped).boxed());
                            if let Some(before) = hears.insert(hear, stop) {
                                before.abort();
                            }
                            Ok(())
                        }
                        Ok(Said::Leave { leave }) => {
                            if let Some(one) = hears.remove(&leave) {
                                one.abort();
                            }
                            idle = Instant::now() + NOTHING_HEARD;
                            Ok(())
                        }
                        Err(_) => return bye(socket, close_code::INVALID).await,
                    }
                }
                _ = beats.tick() => {
                    if there.elapsed() > TAKEN_FOR_GONE {
                        return;
                    }
                    match socket.send(Message::Ping(Vec::new().into())).await {
                        Ok(()) => socket.send(Message::Text("".into())).await,
                        gone => gone,
                    }
                }
                () = sleep_until(idle), if hears.is_empty() => return bye(socket, close_code::NORMAL).await,
                Some((one, next)) = given.next(), if !given.is_empty() => {
                    let ends = !matches!(next, Some(Given::Now(..)));
                    if ends && hears.remove(&one).is_none() {
                        continue;
                    }
                    if ends {
                        idle = Instant::now() + NOTHING_HEARD;
                    }
                    let next = match next {
                        Some(next) => next,
                        None if *self.server.draining.borrow() => {
                            return bye(socket, close_code::AWAY).await;
                        }
                        None => Given::End(br#"{"status":500}"#.to_vec()),
                    };
                    socket.send(of(one, next)).await
                }
            };
            if sent.is_err() {
                return;
            }
        }
    }

    fn answers(
        &self,
        by: &By,
        at: &str,
        has: Option<String>,
        brings: &HashMap<String, String>,
    ) -> BoxStream<'static, Given> {
        let request = request(by, at, has, brings);
        let asked = self.asked.clone();
        let first = async move {
            let no = |code: &'static str, status| {
                let no = Problem::from(Refusal::new(status, code)).json();
                stream::iter([Given::End(no)]).boxed()
            };
            let Some(request) = request else {
                return no("not_found", 404);
            };
            let mut refused = 0;
            let answer = loop {
                let request = request.clone().map(|()| Body::empty());
                let Ok(answer) = asked.clone().oneshot(request).await;
                match has_room_in(&answer) {
                    Some(after) if refused < ASKED_AGAIN => {
                        refused += 1;
                        sleep(after + apart()).await;
                    }
                    _ => break answer,
                }
            };
            if let Some(given) = answer.extensions().get().and_then(ForLine::taken) {
                return stream::unfold(given, |mut given| async {
                    given.recv().await.map(|next| (next, given))
                })
                .boxed();
            }
            if answer.status().is_success() {
                return no("not_live", 406);
            }
            match to_bytes(answer.into_body(), usize::MAX).await {
                Ok(why) => stream::iter([Given::End(why.to_vec())]).boxed(),
                Err(_) => no("busy", 503),
            }
        };
        stream::once(first).flatten().boxed()
    }
}

fn apart() -> Duration {
    Duration::from_millis(RandomState::new().hash_one(()) % 1000)
}

fn has_room_in(answer: &Response) -> Option<Duration> {
    let after = answer.headers().get(header::RETRY_AFTER)?;
    let after = after.to_str().ok()?.parse().ok()?;
    (after <= SOON).then_some(Duration::from_secs(after))
}

fn request(
    by: &By,
    at: &str,
    has: Option<String>,
    brings: &HashMap<String, String>,
) -> Option<Request<()>> {
    let at: Uri = at.parse().ok()?;
    let mut request = Request::new(());
    *request.uri_mut() = at;
    *request.headers_mut() = by.headers.clone();
    for name in [header::AUTHORIZATION, header::ACCEPT_LANGUAGE] {
        if let Some(value) = brings.get(name.as_str()) {
            let value = HeaderValue::from_str(value).ok()?;
            request.headers_mut().insert(name, value);
        }
    }
    let extensions = request.extensions_mut();
    extensions.insert(OnLine(has));
    if let Some(from) = by.from {
        extensions.insert(from);
    }
    Some(request)
}

fn of(one: u32, given: Given) -> Message {
    let (head, body) = match given {
        Given::Now(answer, print) => (format!(r#"{{"of":{one},"print":"{print}","is":"#), answer),
        Given::End(why) => (format!(r#"{{"of":{one},"end":"#), why.into()),
    };
    let body = if body.is_empty() {
        "null".into()
    } else {
        String::from_utf8_lossy(&body)
    };
    Message::Text(format!("{head}{body}}}").into())
}

async fn bye(mut socket: WebSocket, code: u16) {
    let reason = "".into();
    let _ = socket
        .send(Message::Close(Some(CloseFrame { code, reason })))
        .await;
}
