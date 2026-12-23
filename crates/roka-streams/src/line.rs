//! The connection to a RabbitMQ, made by us: TLS as everywhere else in the program, against the certificates this machine trusts.
//! What lapin brings for it would read certificates and keys in every old form there is, by some forty crates more.

use std::{
    future::Future,
    io::{self, Read, Write},
    net::SocketAddr,
    os::fd::{AsFd, AsRawFd},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::{Duration, Instant},
};

use async_rs::{
    Runtime, Tokio,
    traits::{Executor, Reactor, RuntimeKit},
    util::Task,
};
use futures_util::{
    Stream,
    io::{AsyncRead, AsyncWrite},
};
use lapin::{
    AsyncTcpStream, Connection, ConnectionProperties,
    uri::{AMQPScheme, AMQPUri},
};
use rustls::pki_types::ServerName;
use tokio::{
    io::{AsyncRead as _, AsyncWrite as _, ReadBuf},
    net::TcpStream,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

/// Connects to an address, over TLS where it is `amqps`.
pub(crate) async fn connect(url: &str) -> anyhow::Result<Connection> {
    let uri: AMQPUri = url
        .parse()
        .map_err(|_| anyhow::anyhow!("streams: not an address of a RabbitMQ"))?;
    let runtime = Runtime::new(Kit(Tokio::current()));
    let made = Connection::connector(uri, runtime, line, ConnectionProperties::default());
    Ok(made.await?)
}

async fn line(uri: AMQPUri, _: Runtime<Kit>) -> lapin::Result<AsyncTcpStream<Line>> {
    let host = uri.authority.host;
    let tcp = TcpStream::connect((host.as_str(), uri.authority.port)).await?;
    tcp.set_nodelay(true)?;
    let line = match uri.scheme {
        AMQPScheme::AMQP => Line::Plain(tcp),
        AMQPScheme::AMQPS => {
            let of = ServerName::try_from(host).map_err(io::Error::other)?;
            let tls = Arc::new(crate::tls().map_err(io::Error::other)?);
            Line::Tls(Box::new(TlsConnector::from(tls).connect(of, tcp).await?))
        }
    };
    Ok(AsyncTcpStream::Plain(line))
}

pub(crate) enum Line {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

/// The same of either.
macro_rules! either {
    ($line:expr, $one:ident => $does:expr) => {
        match $line.get_mut() {
            Line::Plain(one) => {
                let $one = Pin::new(one);
                $does
            }
            Line::Tls(one) => {
                let $one = Pin::new(one.as_mut());
                $does
            }
        }
    };
}

impl AsyncRead for Line {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        into: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut into = ReadBuf::new(into);
        let read = either!(self, one => one.poll_read(cx, &mut into));
        read.map_ok(|()| into.filled().len())
    }
}

impl AsyncWrite for Line {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        from: &[u8],
    ) -> Poll<io::Result<usize>> {
        either!(self, one => one.poll_write(cx, from))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        either!(self, one => one.poll_flush(cx))
    }
    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        either!(self, one => one.poll_shutdown(cx))
    }
}

/// What lapin runs on: tokio, but that its connections are ours.
#[derive(Clone, Debug)]
pub(crate) struct Kit(Tokio);

impl RuntimeKit for Kit {}

impl Executor for Kit {
    type Task<T: Send + 'static> = <Tokio as Executor>::Task<T>;

    fn block_on<T, F: Future<Output = T>>(&self, f: F) -> T {
        self.0.block_on(f)
    }
    fn spawn<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &self,
        f: F,
    ) -> Task<Self::Task<T>> {
        self.0.spawn(f)
    }
    fn spawn_blocking<T: Send + 'static, F: FnOnce() -> T + Send + 'static>(
        &self,
        f: F,
    ) -> Task<Self::Task<T>> {
        self.0.spawn_blocking(f)
    }
}

impl Reactor for Kit {
    type TcpStream = Line;
    type Sleep = <Tokio as Reactor>::Sleep;

    fn register<H: Read + Write + AsFd + AsRawFd + Send + 'static>(
        &self,
        socket: H,
    ) -> io::Result<impl AsyncRead + AsyncWrite + Send + Unpin + 'static> {
        self.0.register(socket)
    }
    fn sleep(&self, dur: Duration) -> Self::Sleep {
        self.0.sleep(dur)
    }
    fn interval(&self, dur: Duration) -> impl Stream<Item = Instant> + Send + 'static {
        self.0.interval(dur)
    }
    #[allow(
        clippy::manual_async_fn,
        reason = "what an async fn gives would hold on to self, and it is asked for without"
    )]
    fn tcp_connect_addr(
        &self,
        addr: SocketAddr,
    ) -> impl Future<Output = io::Result<Line>> + Send + 'static {
        async move { TcpStream::connect(addr).await.map(Line::Plain) }
    }
}
