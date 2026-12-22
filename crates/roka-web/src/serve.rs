use std::{net::SocketAddr, time::Duration};

use axum::{Router, extract::ConnectInfo};
use futures_util::FutureExt;
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    server::graceful::GracefulShutdown,
    service::TowerToHyperService,
};
use tokio::{net::TcpListener, sync::watch};
use tower::ServiceExt;

/// How long a client may take to send the head of a request, also the next one on the same connection.
const HEAD: Duration = Duration::from_secs(10);

/// Answers on a listener until `stop` says so; then takes no new connection, and gives those under way as long as `last` to
/// finish.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    mut stop: watch::Receiver<bool>,
    last: Duration,
) {
    let graceful = GracefulShutdown::new();
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new()).header_read_timeout(HEAD);
    loop {
        let taken = tokio::select! {
            taken = listener.accept() => taken,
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
        // An answer goes out at once, not when the next one fills the packet.
        let _ = stream.set_nodelay(true);
        let service = router.clone().map_request(
            move |mut request: hyper::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(ConnectInfo(from));
                request
            },
        );
        let connection =
            http.serve_connection(TokioIo::new(stream), TowerToHyperService::new(service));
        // What goes wrong with a connection is the client's: he went away, or sent what is no request.
        tokio::spawn(graceful.watch(connection).map(drop));
    }
    drop(listener);
    if tokio::time::timeout(last, graceful.shutdown())
        .await
        .is_err()
    {
        tracing::error!("requests under way did not finish in time");
    }
}
