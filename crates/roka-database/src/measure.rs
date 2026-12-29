//! What the database is asked: each statement within a request or a piece of work a span,
//! with its text and never what is given to it; how long each takes, by what it does; how the connections stand.

use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use futures_util::future::BoxFuture;
use opentelemetry::{KeyValue, global, metrics::Histogram};
use roka_telemetry::Call;
use tokio_postgres::{Error, Row, types::ToSql};

use crate::{Connection, Pool, Status};

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    global::meter("app")
        .f64_histogram("db.client.operation.duration")
        .with_unit("s")
        .with_description("how long a statement took, by what it does")
        .build()
});

const VERBS: [&str; 10] = [
    "SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "WITH", "BEGIN", "START", "COMMIT", "ROLLBACK",
];

fn verb_of(word: &str) -> Option<&'static str> {
    let mut all = VERBS.into_iter();
    all.find(|verb| word.eq_ignore_ascii_case(verb))
}

/// What a statement does: its first word.
fn verb(sql: &str) -> &'static str {
    let first = sql.split(|c: char| !c.is_ascii_alphabetic());
    let mut first = first.filter(|word| !word.is_empty());
    first.next().and_then(verb_of).unwrap_or("OTHER")
}

fn is_of_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'$') || !byte.is_ascii()
}

#[derive(Clone, Copy)]
pub(crate) struct Named {
    does: &'static str,
    table: (usize, usize),
}

impl Named {
    pub fn of(sql: &str) -> Self {
        let (does, begins, ends) = summary(sql);
        Self {
            does,
            table: (begins, ends),
        }
    }

    fn table(self, sql: &str) -> &str {
        sql.get(self.table.0..self.table.1).unwrap_or_default()
    }
}

fn summary(sql: &str) -> (&'static str, usize, usize) {
    let (mut does, mut within, mut names) = (None, 0_u32, false);
    let all = sql.as_bytes();
    let mut at = 0;
    while let Some(&first) = all.get(at) {
        let begins = at;
        at += 1;
        match first {
            b'(' => within += 1,
            b')' => within = within.saturating_sub(1),
            b'\'' | b'"' => {
                let rest = all.get(at..).unwrap_or_default();
                at += rest
                    .iter()
                    .position(|one| *one == first)
                    .unwrap_or(rest.len())
                    + 1;
            }
            _ if within == 0 && is_of_word(first) => {
                let rest = all.get(at..).unwrap_or_default();
                let more = rest.iter().position(|one| !is_of_word(*one));
                at += more.unwrap_or(rest.len());
                let word = sql.get(begins..at).unwrap_or_default();
                if names && word.contains('.') && !first.is_ascii_digit() {
                    return (does.unwrap_or("OTHER"), begins, at);
                }
                let is = |one: &str| word.eq_ignore_ascii_case(one);
                names = ["FROM", "INTO", "UPDATE", "JOIN"].into_iter().any(is);
                does = does.or_else(|| verb_of(word).filter(|verb| *verb != "WITH"));
            }
            _ => {}
        }
    }
    (does.unwrap_or("OTHER"), 0, 0)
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

struct Asked<'a> {
    whose: Whose,
    sql: &'a str,
    named: Option<Named>,
    verb: &'static str,
    begun: Instant,
    took: Option<Duration>,
    failed: Option<Option<String>>,
    call: Option<Call>,
}

impl Asked<'_> {
    fn kind(&self) -> Option<&str> {
        let code = self.failed.as_ref()?;
        Some(code.as_deref().unwrap_or("_OTHER"))
    }
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let Some(call) = self.call.take() else {
            return;
        };
        let named = self.named.unwrap_or_else(|| Named::of(self.sql));
        let mut said = [
            ("db.system.name", self.whose.system),
            ("db.operation.name", self.verb),
            ("db.query.text", self.sql),
            ("", ""),
            ("", ""),
            ("", ""),
        ];
        let code = self.failed.as_ref().and_then(Option::as_deref);
        let more = [
            ("app.source", self.whose.source),
            ("db.response.status_code", code),
            ("error.type", self.kind()),
        ];
        let more = more
            .into_iter()
            .filter_map(|(name, said)| Some((name, said?)));
        let mut many = 3;
        for (room, one) in said.iter_mut().skip(3).zip(more) {
            *room = one;
            many += 1;
        }
        call.over(
            self.took.unwrap_or_else(|| self.begun.elapsed()),
            [
                named.does,
                named.table(self.sql),
                self.whose.source.unwrap_or_default(),
            ],
            said.get(..many).unwrap_or_default(),
            self.failed.is_some(),
        );
    }
}

/// `code` is the number the database gives what went wrong: what it said may have in it what somebody typed.
pub async fn measured<O, E>(
    whose: Whose,
    sql: &str,
    code: impl FnOnce(&E) -> Option<String>,
    work: impl Future<Output = Result<O, E>>,
) -> Result<O, E> {
    known(whose, sql, None, code, work).await
}

pub(crate) async fn known<O, E>(
    whose: Whose,
    sql: &str,
    named: Option<Named>,
    code: impl FnOnce(&E) -> Option<String>,
    work: impl Future<Output = Result<O, E>>,
) -> Result<O, E> {
    let mut asked = Asked {
        whose,
        sql,
        named,
        verb: verb(sql),
        begun: Instant::now(),
        took: None,
        failed: None,
        call: Call::begins(),
    };
    let done = work.await;
    let took = asked.begun.elapsed();
    asked.took = Some(took);
    asked.failed = done.as_ref().err().map(code);
    let system = KeyValue::new("db.system.name", whose.system);
    let does = KeyValue::new("db.operation.name", asked.verb);
    let source = whose
        .source
        .map(|source| KeyValue::new("app.source", source));
    let kind = asked
        .kind()
        .map(|kind| KeyValue::new("error.type", kind.to_owned()));
    if source.is_none() && kind.is_none() {
        TOOK.record(took.as_secs_f64(), &[system, does]);
    } else {
        let by: Vec<_> = [system, does]
            .into_iter()
            .chain(source)
            .chain(kind)
            .collect();
        TOOK.record(took.as_secs_f64(), &by);
    }
    done
}

pub(crate) fn code(error: &Error) -> Option<String> {
    error.code().map(|code| code.code().to_owned())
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
            let asked = db.query(&prepared.statement, with);
            known(db.whose, sql, Some(prepared.named), code, asked).await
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
    let pool = move |state: Option<&'static str>| {
        let state = state.map(|state| KeyValue::new("db.client.connection.state", state));
        let name = KeyValue::new("db.client.connection.pool.name", name);
        [name].into_iter().chain(state).collect::<Vec<_>>()
    };
    let number = |called: &'static str, unit: &'static str, what: &'static str| {
        let all = meter.i64_observable_up_down_counter(called);
        all.with_unit(unit).with_description(what)
    };
    let as_i64 = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    let now = status.clone();
    number(
        "db.client.connection.count",
        "{connection}",
        "connections there are, in use or idle",
    )
    .with_callback(move |to| {
        let now = now();
        to.observe(as_i64(now.used), &pool(Some("used")));
        to.observe(as_i64(now.idle), &pool(Some("idle")));
    })
    .build();
    let now = status.clone();
    number(
        "db.client.connection.max",
        "{connection}",
        "connections the pool may open",
    )
    .with_callback(move |to| to.observe(as_i64(now().most), &pool(None)))
    .build();
    number(
        "db.client.connection.pending_requests",
        "{request}",
        "who waits for a connection",
    )
    .with_callback(move |to| to.observe(as_i64(status().waiting), &pool(None)))
    .build();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_is_called_by_what_it_does_and_to_which_table() {
        for (sql, first, does, table) in [
            (
                "SELECT id FROM shop.orders WHERE id = $1",
                "SELECT",
                "SELECT",
                "shop.orders",
            ),
            (
                "select extract(epoch FROM t.at) FROM shop.orders t",
                "SELECT",
                "SELECT",
                "shop.orders",
            ),
            (
                "INSERT INTO shop.orders (id) VALUES ($1)",
                "INSERT",
                "INSERT",
                "shop.orders",
            ),
            (
                "WITH a AS (SELECT 1 FROM x.y) UPDATE shop.orders SET a = 'from b.c'",
                "WITH",
                "UPDATE",
                "shop.orders",
            ),
            (
                "WITH a AS (DELETE FROM x.y RETURNING id) SELECT * FROM a",
                "WITH",
                "SELECT",
                "",
            ),
            (
                "SELECT 'it''s (' FROM shop.orders",
                "SELECT",
                "SELECT",
                "shop.orders",
            ),
            ("SELECT 'left open", "SELECT", "SELECT", ""),
            (
                "SELECT '\u{e9}' FROM shop.orders",
                "SELECT",
                "SELECT",
                "shop.orders",
            ),
            ("COMMIT", "COMMIT", "COMMIT", ""),
            ("LISTEN roka", "OTHER", "OTHER", ""),
            ("", "OTHER", "OTHER", ""),
        ] {
            assert_eq!(verb(sql), first, "{sql}");
            let named = Named::of(sql);
            assert_eq!((named.does, named.table(sql)), (does, table), "{sql}");
        }
    }
}
