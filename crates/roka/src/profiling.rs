//! What the program spends its time and memory on, at an address of its own (APP_ADMIN_LISTEN), never at the program's: it shows
//! the inside, so it only listens at this machine or the inner network. Both are files for a viewer of pprof
//! (`go tool pprof -http : <file>`). Where too many requests wait for ten seconds on end, it looks where the program is by itself
//! and keeps that for `/debug/busy`. What holds memory is told only where the system runs on jemalloc with profiling
//! (`#[global_allocator] static MEMORY: roka::Allocator = roka::Allocator;`).

use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use axum::{
    Router,
    extract::Query,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use pprof::protos::Message;
use serde::Deserialize;
use tokio::{net::TcpListener, sync::watch};

/// The allocator that can say what holds the memory, for the system to put at `#[global_allocator]`.
pub use tikv_jemallocator::Jemalloc as Allocator;

/// How often a second it is looked where the program is: not a whole number of milliseconds, so as not to fall in step with it.
const OFTEN: i32 = 99;
/// How long requests wait on end before it is worth knowing why, and how long it is looked at then.
const BUSY: u32 = 10;

/// Where it may listen: an address by number of this machine or the inner network, with a port.
pub(crate) fn address(said: &str) -> Option<SocketAddr> {
    let at: SocketAddr = said.parse().ok()?;
    let inner = match at.ip() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.segments()[0] & 0xfe00 == 0xfc00,
    };
    inner.then_some(at)
}

#[derive(Deserialize)]
struct For {
    #[serde(default = "ten")]
    seconds: u64,
}
fn ten() -> u64 {
    10
}

/// Where the processor is, for so many seconds.
async fn processor(seconds: u64) -> Result<Vec<u8>> {
    let guard = pprof::ProfilerGuardBuilder::default()
        .frequency(OFTEN)
        .blocklist(&["libc", "libgcc", "pthread", "vdso"])
        .build()?;
    tokio::time::sleep(Duration::from_secs(seconds.clamp(1, 60))).await;
    Ok(guard.report().build()?.pprof()?.encode_to_vec())
}

/// What holds the memory that was asked for in these seconds and is still held.
async fn memory(seconds: u64) -> Result<Vec<u8>> {
    let control = jemalloc_pprof::PROF_CTL
        .as_ref()
        .context("the allocator was not built to say: roka::Allocator at #[global_allocator]")?;
    let mut control = control.lock().await;
    control.activate()?;
    tokio::time::sleep(Duration::from_secs(seconds.clamp(1, 600))).await;
    let held = control.dump_pprof();
    control.deactivate()?;
    held
}

fn file(made: Result<Vec<u8>>) -> Response {
    match made {
        Ok(file) => ([("content-type", "application/octet-stream")], file).into_response(),
        Err(why) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{why:#}\n")).into_response(),
    }
}

/// The last time too many waited for long, where the program was.
type Kept = Arc<Mutex<Option<Vec<u8>>>>;

/// Answers until `stop`; `waiting` is how many requests wait for a place.
pub(crate) async fn serve(
    at: SocketAddr,
    waiting: impl Fn() -> usize + Send + 'static,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let listener = TcpListener::bind(at)
        .await
        .with_context(|| format!("listen at {at}"))?;
    let kept = Kept::default();
    let last = kept.clone();
    let watch = async move {
        let mut busy = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            busy = if waiting() > 0 { busy + 1 } else { 0 };
            if busy == BUSY {
                tracing::warn!(
                    seconds = BUSY,
                    "requests wait: looking where the program is, at /debug/busy"
                );
                match processor(u64::from(BUSY)).await {
                    Ok(file) => *last.lock().unwrap_or_else(PoisonError::into_inner) = Some(file),
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), "where the program is")
                    }
                }
            }
        }
    };
    let busy = move || async move {
        let last = kept.lock().unwrap_or_else(PoisonError::into_inner).clone();
        file(last.ok_or_else(|| anyhow!("requests have not waited {BUSY} seconds on end")))
    };
    let router = Router::new()
        .route(
            "/debug/processor",
            get(async |Query(f): Query<For>| file(processor(f.seconds).await)),
        )
        .route(
            "/debug/memory",
            get(async |Query(f): Query<For>| file(memory(f.seconds).await)),
        )
        .route("/debug/busy", get(busy));
    tracing::info!(address = %at, "profiles");
    tokio::select! {
        served = axum::serve(listener, router).with_graceful_shutdown(async move { let _ = stop.wait_for(|s| *s).await; }) => Ok(served?),
        () = watch => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_listens_only_at_this_machine_or_the_inner_network() {
        for fine in [
            "127.0.0.1:6060",
            "10.0.0.5:6060",
            "192.168.1.2:1",
            "[::1]:6060",
            "[fd00::1]:6060",
        ] {
            assert!(address(fine).is_some(), "{fine}");
        }
        for wrong in [
            "0.0.0.0:6060",
            "8.8.8.8:6060",
            "[::]:6060",
            ":6060",
            "admin.example.com:6060",
            "127.0.0.1",
        ] {
            assert!(address(wrong).is_none(), "{wrong}");
        }
    }
}
