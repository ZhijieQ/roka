use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    extract::ConnectInfo,
    http::{HeaderValue, Version, header::HOST},
};
#[cfg(feature = "http2")]
use bytes::Bytes;
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::Sleep,
};
use tower::ServiceExt;

use crate::quiet::{KEPT, Quiet};

/// How long what is sent may wait for whoever asked for it to take any of it.
const TAKES: Duration = Duration::from_secs(30);
/// How many connections there may be at once, where the system lets the program have so many; what else it opens has room beside them.
const MOST: usize = 20_000;
const BESIDE: usize = 200;

/// Who comes, and by what.
#[derive(Clone, Copy, Debug, Default)]
pub struct Comes {
    /// Those who ask come by themselves, so none of them gets more than a quarter of the connections there may be; behind a proxy all
    /// come from its one address.
    pub direct: bool,
    /// Also by HTTP/2 without TLS, as a proxy or a client begins it that knows of it: only where the feature `http2` is in.
    pub http2: bool,
}

/// Answers on a listener until `stop` says so; then takes no new connection, and gives those under way as long as `last` to
/// finish.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    mut stop: watch::Receiver<bool>,
    last: Duration,
    comes: Comes,
) {
    let mut http = http1::Builder::new();
    http.header_read_timeout(KEPT);
    let most = most();
    let room = Arc::new(Semaphore::new(most));
    let from_each = Arc::new(FromEach::default());
    // Held by every connection under way, so that it is known when the last is over.
    let (going, mut gone) = mpsc::channel::<()>(1);
    loop {
        // One more than there may be waits outside: those there are go on, and one that says nothing is over soon, as so few places are left.
        let taken = async {
            let place = room.clone().acquire_owned().await;
            (place.ok(), listener.accept().await)
        };
        let (place, taken) = tokio::select! {
            taken = taken => taken,
            _ = stop.wait_for(|stop| *stop) => break,
        };
        let (stream, from): (_, SocketAddr) = match taken {
            Ok(taken) => taken,
            Err(error) => {
                // Too many files open, mostly: the others go on, and this one is tried again.
                tracing::warn!(%error, "no connection taken");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let from_here = from_each.one_more(from.ip().to_canonical());
        if comes.direct && from_here.1 > most / 4 {
            continue;
        }
        // An answer goes out at once, not when the next one fills the packet.
        let _ = stream.set_nodelay(true);
        let service = router.clone().map_request(
            move |mut request: hyper::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(ConnectInfo(from));
                names_its_host(&mut request);
                request
            },
        );
        let quiet = Quiet::new(room.clone(), most);
        http.timer(quiet.clone());
        let line = Line {
            stream,
            quiet,
            #[cfg(feature = "http2")]
            begun: Bytes::new(),
            waits: None,
            _place: (place, from_here.0),
        };
        let service = TowerToHyperService::new(service);
        let (stop, going, http) = (stop.clone(), going.clone(), http.clone());
        tokio::spawn(async move {
            #[cfg(feature = "http2")]
            let line = if comes.http2 {
                match line.begins(stop.clone()).await {
                    None => return,
                    Some((line, false)) => line,
                    Some((line, true)) => {
                        let connection = second().serve_connection(TokioIo::new(line), service);
                        to_its_end(connection, |c| c.graceful_shutdown(), stop).await;
                        return drop(going);
                    }
                }
            } else {
                line
            };
            // What goes on as another (a WebSocket) goes on by the same line, with its place.
            let connection = http.serve_connection(TokioIo::new(line), service);
            let connection = connection.with_upgrades();
            to_its_end(connection, |c| c.graceful_shutdown(), stop).await;
            drop(going);
        });
    }
    drop((listener, going));
    if tokio::time::timeout(last, gone.recv()).await.is_err() {
        tracing::error!("requests under way did not finish in time");
    }
}

/// What goes wrong with a connection is the client's: he went away, or sent what is no request.
async fn to_its_end<C: Future>(
    connection: C,
    takes_no_more: fn(Pin<&mut C>),
    mut stop: watch::Receiver<bool>,
) {
    let mut connection = std::pin::pin!(connection);
    tokio::select! {
        _ = &mut connection => return,
        _ = stop.wait_for(|stop| *stop) => {}
    }
    takes_no_more(connection.as_mut());
    let _ = connection.await;
}

/// By HTTP/2 the host stands with the address: it is put where HTTP/1 has it.
fn names_its_host(request: &mut hyper::Request<hyper::body::Incoming>) {
    if request.version() == Version::HTTP_2
        && !request.headers().contains_key(HOST)
        && let Some(host) = request.uri().authority()
        && let Ok(host) = HeaderValue::from_str(host.as_str())
    {
        request.headers_mut().insert(HOST, host);
    }
}

#[cfg(feature = "http2")]
mod second {
    use hyper::{rt::Timer as _, server::conn::http2};
    use hyper_util::rt::{TokioExecutor, TokioTimer};

    use super::{Bytes, Duration, KEPT, Line, watch};

    /// What a connection by HTTP/2 begins with (RFC 9113, 3.4).
    const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    /// How many requests at once by one connection.
    const AT_ONCE: u32 = 100;
    /// Whoever says nothing is asked after so long whether he is there, and has as long to say so.
    const THERE: Duration = Duration::from_secs(20);

    pub(super) fn second() -> http2::Builder<TokioExecutor> {
        let mut http = http2::Builder::new(TokioExecutor::new());
        http.timer(TokioTimer::new())
            .max_concurrent_streams(AT_ONCE)
            .keep_alive_interval(THERE)
            .keep_alive_timeout(THERE);
        http
    }

    impl Line {
        /// Whether what comes begins as HTTP/2 does; none where nobody says anything, or not before the program stops.
        pub(super) async fn begins(
            mut self,
            mut stop: watch::Receiver<bool>,
        ) -> Option<(Self, bool)> {
            use tokio::io::AsyncReadExt as _;
            let mut first = [0; PREFACE.len()];
            let mut n = 0;
            let quiet = self.quiet.sleep(KEPT);
            let reads = async {
                while n < first.len() && PREFACE.starts_with(first.get(..n)?) {
                    let read = self.stream.read(first.get_mut(n..)?);
                    let read = tokio::select! {
                        biased;
                        read = read => read,
                        _ = stop.wait_for(|stop| *stop), if n == 0 => return None,
                    };
                    match read {
                        Ok(more) if more > 0 => {
                            n += more;
                            self.quiet.hears();
                        }
                        Ok(_) | Err(_) => return None,
                    }
                }
                Some(())
            };
            tokio::select! {
                biased;
                read = reads => read?,
                () = quiet => return None,
            }
            self.begun = Bytes::copy_from_slice(first.get(..n)?);
            let second = &*self.begun == PREFACE;
            Some((self, second))
        }
    }
}
#[cfg(feature = "http2")]
use second::second;

/// How many connections there may be: what the system lets the program open, less what it needs beside them.
fn most() -> usize {
    let limits = std::fs::read_to_string("/proc/self/limits").unwrap_or_default();
    let files = limits.lines().find_map(|line| {
        line.strip_prefix("Max open files")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    });
    files.map_or(MOST, |files: usize| {
        files.saturating_sub(BESIDE).clamp(BESIDE, MOST)
    })
}

/// How many connections there are from each address.
#[derive(Default)]
struct FromEach(Mutex<HashMap<std::net::IpAddr, usize>>);

struct FromHere(Arc<FromEach>, std::net::IpAddr);

impl FromEach {
    fn one_more(self: &Arc<Self>, at: std::net::IpAddr) -> (FromHere, usize) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let there = all.entry(at).or_default();
        *there += 1;
        (FromHere(self.clone(), at), *there)
    }
}

impl Drop for FromHere {
    fn drop(&mut self) {
        let mut all = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(there) = all.get_mut(&self.1) {
            *there -= 1;
            if *there == 0 {
                all.remove(&self.1);
            }
        }
    }
}

/// A connection, with its place among them. Whoever takes nothing of what is sent to him for [`TAKES`] is not sent anything more:
/// it would be kept for him for ever.
struct Line {
    stream: TcpStream,
    quiet: Quiet,
    /// What was read of it to see how it begins.
    #[cfg(feature = "http2")]
    begun: Bytes,
    /// Since something waits for him to take it.
    waits: Option<Pin<Box<Sleep>>>,
    _place: (Option<OwnedSemaphorePermit>, FromHere),
}

impl Line {
    fn sent<T>(&mut self, cx: &mut Context<'_>, sent: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if sent.is_ready() {
            self.waits = None;
            return sent;
        }
        let waits = self
            .waits
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(TAKES)));
        std::task::ready!(waits.as_mut().poll(cx));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Line {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        #[cfg(feature = "http2")]
        if !self.begun.is_empty() {
            let n = self.begun.len().min(into.remaining());
            into.put_slice(&self.begun.split_to(n));
            self.quiet.hears();
            return Poll::Ready(Ok(()));
        }
        let before = into.filled().len();
        let read = Pin::new(&mut self.stream).poll_read(cx, into);
        if into.filled().len() > before {
            self.quiet.hears();
        }
        read
    }
}

impl AsyncWrite for Line {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let sent = Pin::new(&mut self.stream).poll_write(cx, bytes);
        self.sent(cx, sent)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let sent = Pin::new(&mut self.stream).poll_write_vectored(cx, bytes);
        self.sent(cx, sent)
    }
    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
