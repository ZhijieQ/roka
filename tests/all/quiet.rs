#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::time::Duration;

use axum::{Router, routing::post};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::Instant,
};

const SAVES: &[u8] = b"POST / HTTP/1.1\r\nhost: a\r\ncontent-length: 4\r\n\r\nsave";

async fn saves(line: &mut TcpStream) -> std::io::Result<bool> {
    line.write_all(SAVES).await?;
    let mut said = Vec::new();
    while !said.ends_with(b"saved") {
        if line.read_buf(&mut said).await? == 0 {
            return Ok(false);
        }
    }
    Ok(said.starts_with(b"HTTP/1.1 200"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_keeps_its_connections_loses_nothing_it_saves() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let (_stop, stops) = watch::channel(false);
    let saved = Router::new().route("/", post(async |_: String| "saved"));
    let last = Duration::from_secs(1);
    let comes = roka::web::Comes::default();
    tokio::spawn(roka::web::serve(listener, saved, stops, last, comes));

    let mut begun = TcpStream::connect(at).await.unwrap();
    begun.write_all(&SAVES[..20]).await.unwrap();
    let mut lines = Vec::new();
    for n in 0..60 {
        let mut line = TcpStream::connect(at).await.unwrap();
        // Some have never been used: whoever opens one more than he needs keeps it as well.
        if n % 3 > 0 {
            assert!(saves(&mut line).await.unwrap());
        }
        lines.push(line);
    }
    let since = Instant::now();
    let each = lines.into_iter().zip(0_u32..).map(|(mut line, n)| {
        tokio::spawn(async move {
            let at = Duration::from_millis(9_500) + n * Duration::from_millis(25);
            tokio::time::sleep_until(since + at).await;
            let saved = saves(&mut line).await;
            (!matches!(saved, Ok(true))).then(|| format!("{at:?}: {saved:?}"))
        })
    });
    let mut lost = Vec::new();
    for one in each.collect::<Vec<_>>() {
        lost.extend(one.await.unwrap());
    }
    assert!(lost.is_empty(), "{} are lost: {lost:?}", lost.len());

    let ended = tokio::time::timeout(Duration::from_secs(5), begun.read_u8()).await;
    assert!(ended.unwrap().is_err(), "a head that has begun is to end");
}
