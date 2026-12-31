use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, bail, ensure};
use jiff::{
    civil::{Date, DateTime, Time},
    tz::TimeZone,
};
use mysql_async::{
    Column, Conn, Error, IoError, Opts, OptsBuilder, Params, SslOpts, Value,
    consts::{ColumnFlags, ColumnType},
    prelude::Queryable as _,
};
use roka_core::Refusal;
use roka_database::{Status, Whose, measured};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

use crate::{Cell, Rows, Values, error::Failure, source::About};

const LEAVES: Duration = Duration::from_secs(5);
const PREPARED: usize = 100;
const BINARY: u16 = 63;

#[derive(Clone)]
pub(crate) struct Pool(Arc<Connections>);

struct Connections {
    opts: Opts,
    about: About,
    places: Arc<Semaphore>,
    idle: Mutex<Vec<Conn>>,
    waiting: AtomicUsize,
}

pub(crate) struct Opened {
    pub pool: Pool,
    pub host: String,
    pub is_encrypted: bool,
}

struct Address {
    host: String,
    port: u16,
    login: String,
    password: String,
    database: String,
    is_encrypted: bool,
}

fn address(url: &str) -> anyhow::Result<Address> {
    let no = "not an address of MySQL: mysql://login:password@host:3306/database";
    let url = url::Url::parse(url).map_err(|_| anyhow::anyhow!(no))?;
    ensure!(url.scheme() == "mysql", no);
    let plain = |said: &str| {
        let said =
            url::form_urlencoded::parse(format!("x={}", said.replace('+', "%2B")).as_bytes())
                .next()
                .map(|(_, said)| said.into_owned());
        said.unwrap_or_default()
    };
    let database = plain(url.path().trim_start_matches('/'));
    let host = url.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    ensure!(
        !host.is_empty() && !database.is_empty() && !url.username().is_empty(),
        no
    );
    let mut is_encrypted = true;
    for (name, value) in url.query_pairs() {
        match (&*name, &*value) {
            ("tls", "off") => is_encrypted = false,
            _ => bail!("only tls=off can be said behind the address, not {name}"),
        }
    }
    Ok(Address {
        host: host.to_owned(),
        port: url.port().unwrap_or(3306),
        login: plain(url.username()),
        password: plain(url.password().unwrap_or_default()),
        database,
        is_encrypted,
    })
}

fn trusted_here() -> anyhow::Result<SslOpts> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let there = rustls_native_certs::load_native_certs();
    let mut store = rustls::RootCertStore::empty();
    let good = there.certs.into_iter();
    let good = good.filter(|one| store.add(one.clone()).is_ok());
    let good: Vec<_> = good.map(|one| one.to_vec().into()).collect();
    ensure!(
        !good.is_empty(),
        "the certificates this machine trusts are not found: {:?}",
        there.errors
    );
    Ok(SslOpts::default()
        .with_disable_built_in_roots(true)
        .with_root_certs(good))
}

pub(crate) fn open(about: &About, url: &str) -> anyhow::Result<Opened> {
    let at = address(url).with_context(|| about.setting)?;
    let tls = match at.is_encrypted {
        true => Some(trusted_here()?),
        false => None,
    };
    let opts = OptsBuilder::default()
        .ip_or_hostname(at.host.clone())
        .tcp_port(at.port)
        .user(Some(at.login))
        .pass(Some(at.password))
        .db_name(Some(at.database))
        .prefer_socket(false)
        .client_found_rows(true)
        .stmt_cache_size(PREPARED)
        .tcp_keepalive(Some(Duration::from_secs(4)))
        .ssl_opts(tls);
    Ok(Opened {
        pool: Pool(Arc::new(Connections {
            opts: opts.into(),
            about: *about,
            places: Arc::new(Semaphore::new(about.most)),
            idle: Mutex::default(),
            waiting: AtomicUsize::new(0),
        })),
        host: at.host,
        is_encrypted: at.is_encrypted,
    })
}

struct Waits<'a>(&'a AtomicUsize);
impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Pool {
    pub(crate) fn status(&self) -> Status {
        let all = &self.0;
        let most = all.about.most;
        Status {
            most,
            used: most - all.places.available_permits().min(most),
            idle: self.idle().len(),
            waiting: all.waiting.load(Ordering::Acquire),
        }
    }

    fn idle(&self) -> MutexGuard<'_, Vec<Conn>> {
        self.0.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn place(&self) -> Result<OwnedSemaphorePermit, Failure> {
        let all = &self.0;
        all.waiting.fetch_add(1, Ordering::AcqRel);
        let _waits = Waits(&all.waiting);
        let place = all.places.clone().acquire_owned();
        let place = timeout(all.about.within, place).await;
        let place = place.map_err(|_| Failure::Away("no connection came free".to_owned()))?;
        place.map_err(|_| Failure::Away("the program lets go of it".to_owned()))
    }

    async fn connect(&self) -> Result<Conn, Failure> {
        let away = |error: Error| Failure::Away(format!("connect: {}", in_words(&error)));
        let mut conn = Conn::new(self.0.opts.clone()).await.map_err(away)?;
        let version: Option<String> = conn.query_first("SELECT version()").await.map_err(away)?;
        let is_maria = version.is_some_and(|said| said.contains("MariaDB"));
        let within = self.0.about.within;
        let limit = if is_maria {
            format!("max_statement_time = {}", within.as_secs_f64())
        } else {
            format!("max_execution_time = {}", within.as_millis())
        };
        let waits = within.as_secs().max(1);
        let writes = if self.0.about.may_write {
            "READ WRITE"
        } else {
            "READ ONLY"
        };
        let sets = format!(
            "SET SESSION time_zone = '+00:00', {limit}, innodb_lock_wait_timeout = {waits}, sql_mode = CONCAT_WS(',', NULLIF(@@sql_mode, ''), 'STRICT_ALL_TABLES'); SET SESSION TRANSACTION {writes}"
        );
        conn.query_drop(sets).await.map_err(away)?;
        Ok(conn)
    }

    async fn stop(&self, id: u32) {
        let stops = async {
            let mut conn = Conn::new(self.0.opts.clone()).await?;
            conn.query_drop(format!("KILL {id}")).await?;
            conn.disconnect().await
        };
        match timeout(LEAVES, stops).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::debug!(
                    source = self.0.about.name,
                    error = in_words(&error),
                    "not stopped there"
                );
            }
            Err(_) => tracing::debug!(source = self.0.about.name, "not stopped there in time"),
        }
    }

    fn whose(&self) -> Whose {
        Whose {
            system: "mysql",
            source: Some(self.0.about.name),
        }
    }
}

pub(crate) struct Trip {
    pool: Pool,
    conn: tokio::sync::Mutex<Option<Conn>>,
    place: Option<OwnedSemaphorePermit>,
    asking: AtomicBool,
    over: AtomicBool,
    looks: bool,
}

const LOOKS: &str = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY";
const WRITES: &str = "SET TRANSACTION ISOLATION LEVEL READ COMMITTED; START TRANSACTION READ WRITE";

impl Trip {
    pub(crate) async fn begin(pool: &Pool, writes: bool) -> Result<Self, Failure> {
        let place = pool.place().await?;
        let begins = if writes { WRITES } else { LOOKS };
        let whose = pool.whose();
        let mut kept = pool.idle().pop();
        let conn = loop {
            let (mut conn, is_new) = match kept.take() {
                Some(conn) => (conn, false),
                None => (pool.connect().await?, true),
            };
            match measured(whose, begins, code, conn.query_drop(begins)).await {
                Ok(()) => break conn,
                Err(error) if !is_new && error.is_fatal() => pool.idle().clear(),
                Err(error) => return Err(failure(&error, begins, false)),
            }
        };
        Ok(Self {
            pool: pool.clone(),
            conn: tokio::sync::Mutex::new(Some(conn)),
            place: Some(place),
            asking: AtomicBool::new(false),
            over: AtomicBool::new(false),
            looks: !writes,
        })
    }

    async fn ask(&self, sql: &str, with: Values) -> Result<(Rows, u64, Option<u64>), Failure> {
        let mut conn = self.conn.lock().await;
        let conn = conn
            .as_mut()
            .ok_or_else(|| Failure::Wrong("the transaction is over".to_owned()))?;
        let with = with.into_iter().map(value).collect::<Result<Vec<_>, _>>()?;
        let with = match with.is_empty() {
            true => Params::Empty,
            false => Params::Positional(with),
        };
        self.asking.store(true, Ordering::Release);
        let asked = async {
            let mut result = conn.exec_iter(sql, with).await?;
            let columns = result.columns();
            let rows: Vec<mysql_async::Row> = result.collect().await?;
            result.drop_result().await?;
            Ok::<_, Error>((columns, rows))
        };
        let done = measured(self.pool.whose(), sql, code, asked).await;
        self.asking.store(false, Ordering::Release);
        let (columns, all) = done.map_err(|error| failure(&error, sql, self.looks))?;
        let rows = rows(columns.as_deref().unwrap_or_default(), all)?;
        Ok((rows, conn.affected_rows(), conn.last_insert_id()))
    }

    pub(crate) async fn read(&self, all: Vec<(String, Values)>) -> Result<Vec<Rows>, Failure> {
        let mut got = Vec::with_capacity(all.len());
        for (sql, with) in all {
            got.push(self.ask(&sql, with).await?.0);
        }
        Ok(got)
    }

    pub(crate) async fn change(&self, sql: &str, with: Values) -> Result<u64, Failure> {
        self.ask(sql, with).await.map(|(_, changed, _)| changed)
    }

    pub(crate) async fn insert(&self, sql: &str, with: Values) -> Result<Option<Cell>, Failure> {
        let (_, _, id) = self.ask(sql, with).await?;
        let id = id
            .filter(|id| *id > 0)
            .and_then(|id| i64::try_from(id).ok());
        Ok(id.map(Cell::Int))
    }

    pub(crate) async fn commit(&self) -> Result<(), Failure> {
        self.ends("COMMIT").await.map_err(Failure::at_the_end)
    }

    async fn ends(&self, word: &'static str) -> Result<(), Failure> {
        let mut conn = self.conn.lock().await;
        let conn = conn
            .as_mut()
            .ok_or_else(|| Failure::Wrong("the transaction is over".to_owned()))?;
        self.asking.store(true, Ordering::Release);
        let done = measured(self.pool.whose(), word, code, conn.query_drop(word)).await;
        self.asking.store(false, Ordering::Release);
        self.over.store(true, Ordering::Release);
        done.map_err(|error| failure(&error, word, false))
    }
}

impl Drop for Trip {
    fn drop(&mut self) {
        let Some(mut conn) = self.conn.get_mut().take() else {
            return;
        };
        let asking = self.asking.load(Ordering::Acquire);
        if !asking && self.over.load(Ordering::Acquire) {
            self.pool.idle().push(conn);
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (pool, place) = (self.pool.clone(), self.place.take());
        runtime.spawn(async move {
            let _place = place;
            if asking {
                pool.stop(conn.id()).await;
                return;
            }
            if let Ok(Ok(())) = timeout(LEAVES, conn.query_drop("ROLLBACK")).await {
                pool.idle().push(conn);
            }
        });
    }
}

fn value(cell: Cell) -> Result<Value, Failure> {
    let time = |it: Time| (it.hour(), it.minute(), it.second(), it.subsec_nanosecond());
    let unsigned = |n: i8| u8::try_from(n).unwrap_or_default();
    let date = |it: DateTime| -> Result<Value, Failure> {
        let year = u16::try_from(it.year())
            .map_err(|_| Failure::Unfit(format!("{it} is no day it knows")))?;
        let (hour, minute, second, nanos) = time(it.time());
        Ok(Value::Date(
            year,
            unsigned(it.month()),
            unsigned(it.day()),
            unsigned(hour),
            unsigned(minute),
            unsigned(second),
            u32::try_from(nanos / 1000).unwrap_or_default(),
        ))
    };
    Ok(match cell {
        Cell::Null => Value::NULL,
        Cell::Truth(it) => Value::Int(it.into()),
        Cell::Int(it) => Value::Int(it),
        Cell::Decimal(it) => Value::Bytes(it.to_string().into_bytes()),
        Cell::Real(it) => Value::Double(it),
        Cell::Text(it) => Value::Bytes(it.into_bytes()),
        Cell::Bytes(it) => Value::Bytes(it),
        Cell::Uuid(it) => Value::Bytes(it.to_string().into_bytes()),
        Cell::Day(it) => date(it.to_datetime(Time::midnight()))?,
        Cell::Local(it) => date(it)?,
        Cell::Moment(it) => date(TimeZone::UTC.to_datetime(it))?,
        Cell::Clock(it) => {
            let (hour, minute, second, nanos) = time(it);
            Value::Time(
                false,
                0,
                unsigned(hour),
                unsigned(minute),
                unsigned(second),
                u32::try_from(nanos / 1000).unwrap_or_default(),
            )
        }
        Cell::Json(it) => Value::Bytes(it.to_string().into_bytes()),
        Cell::Many(_) => {
            return Err(Failure::Wrong(
                "several values at one mark: one mark for each".to_owned(),
            ));
        }
    })
}

fn rows(columns: &[Column], all: Vec<mysql_async::Row>) -> Result<Rows, Failure> {
    let read = |row: mysql_async::Row| {
        let cells = row.unwrap().into_iter().zip(columns);
        cells
            .map(|(value, column)| {
                cell(value, column).ok_or_else(|| {
                    let name = column.name_str();
                    Failure::Unfit(format!("the column {name} holds what is not read"))
                })
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(Rows {
        columns: columns
            .iter()
            .map(|one| one.name_str().into_owned())
            .collect(),
        rows: all.into_iter().map(read).collect::<Result<_, _>>()?,
    })
}

fn cell(value: Value, column: &Column) -> Option<Cell> {
    use ColumnType as Is;
    let part = |n: u8| i8::try_from(n).ok();
    let nanos = |micros: u32| i32::try_from(micros).ok()?.checked_mul(1000);
    Some(match value {
        Value::NULL => Cell::Null,
        Value::Int(it) => Cell::Int(it),
        Value::UInt(it) => Cell::Int(i64::try_from(it).ok()?),
        Value::Float(it) => Cell::Real(it.into()),
        Value::Double(it) => Cell::Real(it),
        Value::Date(0, ..) | Value::Date(_, 0, ..) | Value::Date(_, _, 0, ..) => Cell::Null,
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let day = Date::new(i16::try_from(year).ok()?, part(month)?, part(day)?).ok()?;
            let clock = Time::new(part(hour)?, part(minute)?, part(second)?, nanos(micros)?);
            let local = day.to_datetime(clock.ok()?);
            let of = column.column_type();
            if [Is::MYSQL_TYPE_DATE, Is::MYSQL_TYPE_NEWDATE].contains(&of) {
                Cell::Day(day)
            } else if [Is::MYSQL_TYPE_TIMESTAMP, Is::MYSQL_TYPE_TIMESTAMP2].contains(&of) {
                Cell::Moment(TimeZone::UTC.to_timestamp(local).ok()?)
            } else {
                Cell::Local(local)
            }
        }
        Value::Time(false, 0, hour, minute, second, micros) => {
            let clock = Time::new(part(hour)?, part(minute)?, part(second)?, nanos(micros)?);
            Cell::Clock(clock.ok()?)
        }
        Value::Time(..) => return None,
        Value::Bytes(raw) => bytes(raw, column)?,
    })
}

fn bytes(raw: Vec<u8>, column: &Column) -> Option<Cell> {
    use ColumnType as Is;
    let of = column.column_type();
    let binary =
        column.character_set() == BINARY && column.flags().contains(ColumnFlags::BINARY_FLAG);
    Some(
        if [Is::MYSQL_TYPE_DECIMAL, Is::MYSQL_TYPE_NEWDECIMAL].contains(&of) {
            Cell::Decimal(std::str::from_utf8(&raw).ok()?.parse().ok()?)
        } else if of == Is::MYSQL_TYPE_JSON {
            Cell::Json(serde_json::from_slice(&raw).ok()?)
        } else if of == Is::MYSQL_TYPE_BIT {
            let whole = raw.iter().try_fold(0_i64, |all, byte| {
                all.checked_mul(256)?.checked_add(i64::from(*byte))
            });
            Cell::Int(whole?)
        } else if of == Is::MYSQL_TYPE_GEOMETRY || binary {
            Cell::Bytes(raw)
        } else {
            Cell::Text(String::from_utf8(raw).ok()?)
        },
    )
}

fn in_words(error: &Error) -> String {
    if let Error::Io(IoError::Io(error)) = error {
        return error.to_string();
    }
    if let Error::Server(said) = error {
        return format!("{} ({})", said.message, said.code);
    }
    error.to_string()
}

fn code(error: &Error) -> Option<String> {
    let Error::Server(said) = error else {
        return None;
    };
    Some(said.code.to_string())
}

fn failure(error: &Error, sql: &str, looks: bool) -> Failure {
    let said = match sql {
        "" => in_words(error),
        sql => format!("{sql}: {}", in_words(error)),
    };
    let closed = matches!(
        error,
        Error::Io(_) | Error::Driver(mysql_async::DriverError::ConnectionClosed)
    );
    if closed {
        return Failure::Away(said);
    }
    let Error::Server(server) = error else {
        return Failure::Wrong(said);
    };
    match server.code {
        1213 | 1020 => Failure::Again(said),
        1062 | 1586 => Refusal::conflict("already_exists").into(),
        1216 | 1217 | 1451 | 1452 => Refusal::new(422, "reference_unknown").into(),
        1264 | 1265 | 1292 | 1366 | 1406 | 3819 | 4025 => {
            Refusal::new(422, "input_invalid").as_said(said).into()
        }
        1044 | 1045 | 1048 | 1054 | 1142 | 1143 | 1146 | 1227 | 1305 | 1364 | 1370 => {
            Failure::Unfit(said)
        }
        1792 if looks => Failure::Wrong(format!("{}: {sql}", roka_database::ONLY_LOOKED)),
        1040 | 1053 | 1203 | 1205 | 1226 | 1290 | 1317 | 1792 | 1836 | 1927 | 1969 | 3024 => {
            Failure::Away(said)
        }
        _ => Failure::Wrong(said),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_says_where_who_and_whether_it_is_encrypted() {
        let at = address("mysql://firm%40x:a%2Bb%2F+c@db.example/ware%20house").unwrap();
        assert_eq!(at.host, "db.example");
        assert_eq!((at.port, at.is_encrypted), (3306, true));
        assert_eq!((&*at.login, &*at.password), ("firm@x", "a+b/+c"));
        assert_eq!(at.database, "ware house");
        assert!(!address("mysql://a:b@h:1/d?tls=off").unwrap().is_encrypted);
        for wrong in [
            "postgres://a:b@h/d",
            "mysql://a:b@h",
            "mysql://h/d",
            "mysql://a:b@h/d?ssl=1",
            "nothing",
        ] {
            assert!(address(wrong).is_err(), "{wrong}");
        }
    }
}
