use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::{Router, extract::ConnectInfo};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::Sleep,
};
use tower::ServiceExt;

/// How long a client may take to send the head of a request, also the next one on the same connection.
const HEAD: Duration = Duration::from_secs(10);

/// How long what is sent may wait for whoever asked for it to take any of it.
const TAKES: Duration = Duration::from_secs(30);
/// How many connections there may be at once, where the system lets the program have so many; what else it opens has room beside them.
const MOST: usize = 20_000;
const BESIDE: usize = 200;

/// Answers on a listener until `stop` says so; then takes no new connection, and gives those under way as long as `last` to
/// finish. `direct`: those who ask come by themselves, so none of them gets more than a quarter of the connections there may be;
/// behind a proxy all come from its one address.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    mut stop: watch::Receiver<bool>,
    last: Duration,
    direct: bool,
) {
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new()).header_read_timeout(HEAD);
    let most = most();
    let room = Arc::new(Semaphore::new(most));
    let from_each = Arc::new(FromEach::default());
    // Held by every connection under way, so that it is known when the last is over.
    let (going, mut gone) = mpsc::channel::<()>(1);
    loop {
        // One more than there may be waits outside: those there are go on, and one that says nothing is over in [`HEAD`].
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
        if direct && from_here.1 > most / 4 {
            continue;
        }
        // An answer goes out at once, not when the next one fills the packet.
        let _ = stream.set_nodelay(true);
        let service = router.clone().map_request(
            move |mut request: hyper::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(ConnectInfo(from));
                request
            },
        );
        let line = Line {
            stream,
            waits: None,
            _place: (place, from_here.0),
        };
        // What goes on as another (a WebSocket) goes on by the same line, with its place.
        let connection = http
            .serve_connection(TokioIo::new(line), TowerToHyperService::new(service))
            .with_upgrades();
        let (mut stop, going) = (stop.clone(), going.clone());
        tokio::spawn(async move {
            let mut connection = std::pin::pin!(connection);
            // What goes wrong with a connection is the client's: he went away, or sent what is no request.
            tokio::select! {
                _ = &mut connection => return,
                _ = stop.wait_for(|stop| *stop) => {}
            }
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
            drop(going);
        });
    }
    drop((listener, going));
    if tokio::time::timeout(last, gone.recv()).await.is_err() {
        tracing::error!("requests under way did not finish in time");
    }
}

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
        Pin::new(&mut self.stream).poll_read(cx, into)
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
