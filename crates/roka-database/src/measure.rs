//! What the database is asked: each statement within a request or a piece of work a span,
//! with its text and never what is given to it; how long each takes, by what it does; how the connections stand.

use std::{sync::LazyLock, time::Instant};

use futures_util::future::BoxFuture;
use opentelemetry::{KeyValue, global, metrics::Histogram};
use tokio_postgres::{Error, Row, types::ToSql};
use tracing::{Instrument, Span, field::Empty};

use crate::{Connection, Pool, Status};

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    global::meter("app")
        .f64_histogram("app.db.duration")
        .with_unit("s")
        .with_description("how long a statement took, by what it does")
        .build()
});

/// What a statement does: its first word.
fn verb(sql: &str) -> &'static str {
    let first = sql.split_whitespace().next().unwrap_or_default();
    [
        "select", "insert", "update", "delete", "with", "begin", "commit",
    ]
    .into_iter()
    .find(|v| first.eq_ignore_ascii_case(v))
    .unwrap_or("other")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Whose {
    pub system: &'static str,
    pub source: Option<&'static str>,
}

pub(crate) const OWN: Whose = Whose {
    system: "postgresql",
    source: None,
};

pub async fn measured<O, E>(
    whose: Whose,
    sql: &str,
    work: impl Future<Output = Result<O, E>>,
) -> Result<O, E> {
    let verb = verb(sql);
    let span = if Span::current().is_none() {
        Span::none()
    } else {
        let name = match whose.source {
            None => format!("db {verb}"),
            Some(source) => format!("{source} {verb}"),
        };
        tracing::info_span!(target: "statement", "statement", otel.name = name, otel.kind = "client", db.system.name = whose.system, db.source = whose.source, db.query.text = sql, otel.status_code = Empty)
    };
    let begun = Instant::now();
    let done = work.instrument(span.clone()).await;
    if done.is_err() {
        span.record("otel.status_code", "ERROR");
    }
    let mut by = vec![
        KeyValue::new("operation", verb),
        KeyValue::new("failed", done.is_err()),
    ];
    by.extend(whose.source.map(|source| KeyValue::new("source", source)));
    TOOK.record(begun.elapsed().as_secs_f64(), &by);
    done
}

/// The rows of a query of one's own, on a connection: prepared once on each, and measured.
pub fn rows<'a>(
    db: &'a Connection,
    sql: &'a str,
    with: &'a [&'a (dyn ToSql + Sync)],
) -> BoxFuture<'a, Result<Vec<Row>, Error>> {
    Box::pin(async move {
        let asking = db.asking();
        let done = async {
            let prepared = db.prepared(sql).await?;
            db.trip();
            measured(db.whose, sql, db.query(&prepared, with)).await
        };
        let done = done.await;
        asking.answered();
        if let Err(error) = &done {
            db.went_wrong(sql, error);
        }
        done
    })
}

static TRIPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One more trip to the database and back, however many statements went in it.
pub(crate) fn trip() {
    TRIPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// How many trips to the database this process has made so far: what a test counts to know what a request costs. Statements
/// prepared for the first time on a connection are not among them.
pub fn trips() -> u64 {
    TRIPS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Measures how the connections of a pool stand, for as long as the program runs.
pub fn watch(pool: &Pool, name: &'static str) {
    let pool = pool.clone();
    watch_by(name, move || pool.status());
}

pub fn watch_by(name: &'static str, status: impl Fn() -> Status + Clone + Send + Sync + 'static) {
    let meter = global::meter("app");
    let gauge = |called: &'static str, what: &'static str, read: fn(Status) -> usize| {
        let status = status.clone();
        meter
            .u64_observable_gauge(called)
            .with_description(what)
            .with_callback(move |to| {
                to.observe(read(status()) as u64, &[KeyValue::new("pool", name)]);
            })
            .build();
    };
    gauge("app.db.connections.used", "connections in use", |s| s.used);
    gauge(
        "app.db.connections.idle",
        "connections open and idle",
        |s| s.idle,
    );
    gauge(
        "app.db.connections.max",
        "connections the pool may open",
        |s| s.most,
    );
    gauge(
        "app.db.connections.waiting",
        "who waits for a connection",
        |s| s.waiting,
    );
}
