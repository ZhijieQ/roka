use std::time::Duration;

use tokio_postgres::{
    AsyncMessage, Client, Config,
    config::{Host, SslMode},
};

use crate::{
    Doing, Error, Pool, Result,
    measure::{OWN, Whose},
    tls::Tls,
};

/// Nothing holds a lock or a transaction for long: what does is ended, and tried again by whoever asked. What a query finds by an
/// index it may keep whole: where it does not fit, each row of a page is looked at again, which took a search among three million
/// lists from a third of a second to twenty. Compiling a query costs more than it saves in any as short as ours.
const LIMITS: &str = "-c work_mem=32MB -c jit=off -c lock_timeout=10s -c idle_in_transaction_session_timeout=60s -c TimeZone=UTC";
/// How long one statement may take.
pub(crate) const STATEMENT: Duration = Duration::from_secs(30);
/// For a connection to be made, and for one to come free.
const WAIT: Duration = Duration::from_secs(10);

/// Connects with at most so many connections: all programs together keep below what the
/// database allows. None is made before it is asked for something.
pub fn open(url: &str, most: usize) -> Result<Pool> {
    pool(url, most, WAIT)
}

/// The same for a copy that follows the database, which reports read where it answers: not asked at the start, since the program
/// does without it, and given up on soon, since a report then reads the database itself.
pub fn open_copy(url: &str, most: usize) -> Result<Pool> {
    pool(url, most, COPY_WAIT)
}
/// How long a report waits for the copy before it reads the database itself.
const COPY_WAIT: Duration = Duration::from_secs(2);

fn pool(url: &str, most: usize, wait: Duration) -> Result<Pool> {
    let mut config = parse(url)?;
    config.options(format!(
        "{LIMITS} -c statement_timeout={}",
        STATEMENT.as_millis()
    ));
    Ok(Pool::new(config, Tls::of_this_machine()?, OWN, most, wait))
}

#[derive(Clone, Copy, Debug)]
pub struct Elsewhere {
    pub name: &'static str,
    pub most: usize,
    pub within: Duration,
    pub may_write: bool,
}

#[derive(Debug)]
pub struct OpenedElsewhere {
    pub pool: Pool,
    pub hosts: Vec<String>,
    pub is_encrypted: bool,
}

pub fn open_elsewhere(url: &str, how: Elsewhere) -> Result<OpenedElsewhere> {
    let mut config = parse(url)?;
    if config.get_ssl_mode() == SslMode::Prefer {
        config.ssl_mode(SslMode::Require);
    }
    let within = how.within.as_millis();
    let read_only = if how.may_write { "off" } else { "on" };
    config.options(format!(
        "-c statement_timeout={within} -c lock_timeout={within} -c idle_in_transaction_session_timeout=60s -c TimeZone=UTC -c default_transaction_read_only={read_only}"
    ));
    let hosts = config.get_hosts().iter().map(|host| match host {
        Host::Tcp(name) => name.clone(),
        Host::Unix(_) => "localhost".to_owned(),
    });
    let hosts = hosts.collect();
    let is_encrypted = config.get_ssl_mode() != SslMode::Disable;
    let whose = Whose {
        system: "postgresql",
        source: Some(how.name),
    };
    let tls = Tls::of_this_machine()?;
    Ok(OpenedElsewhere {
        pool: Pool::new(config, tls, whose, how.most, how.within),
        hosts,
        is_encrypted,
    })
}

/// One connection outside any pool and without the limits on time, for what is done once: the logins, the migrations.
pub async fn single(url: &str) -> Result<Client> {
    single_at(&parse(url)?).await
}

/// The same for an address that is read already.
pub async fn single_at(at: &Config) -> Result<Client> {
    let connected = at.connect(Tls::of_this_machine()?).await;
    let (client, connection) = connected.doing(|| "database".to_owned())?;
    // It ends with the client; what breaks it is told to whoever asks the client next.
    tokio::spawn(connection);
    Ok(client)
}

/// The login an address is of.
pub fn login_of(url: &str) -> Option<String> {
    parse(url).ok()?.get_user().map(str::to_owned)
}

/// Each machine of an address that names several is given so long to answer, before the next is asked: well below [`WAIT`].
const REACHED: Duration = Duration::from_secs(2);
/// What was sent to a machine that is gone is answered by nobody, and the system would send it again for a quarter of an hour:
/// after so long without a sign of it the connection is over. One where nothing is sent is looked after as often.
const SILENT: Duration = Duration::from_secs(8);
const LOOKED_AFTER: Duration = Duration::from_secs(4);

/// The address, with how long a machine that does not answer is waited for; what the address says of that itself stands.
pub(crate) fn parse(url: &str) -> Result<Config> {
    // The address holds a password: the error must not show it.
    let mut config = url
        .parse::<Config>()
        .map_err(|_| Error::Wrong("database: not an address of PostgreSQL".to_owned()))?;
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(REACHED);
    }
    if config.get_tcp_user_timeout().is_none() {
        config
            .tcp_user_timeout(SILENT)
            .keepalives_idle(LOOKED_AFTER)
            .keepalives_interval(LOOKED_AFTER / 2);
    }
    Ok(config)
}

/// Tells `hears` what is said on these channels (NOTIFY), until the connection is lost; that is what it gives back. As soon as
/// it listens it says an empty word on each: what was said before has not been heard.
pub async fn listen(url: &str, channel: &str, mut hears: impl FnMut(&str)) -> Error {
    let connect = async {
        let (client, mut connection) = parse(url)?
            .connect(Tls::of_this_machine()?)
            .await
            .doing(|| "listen".to_owned())?;
        let words = format!("LISTEN {}", quote(channel));
        let mut listen = std::pin::pin!(client.batch_execute(&words));
        let mut listening = false;
        loop {
            tokio::select! {
                said = std::future::poll_fn(|cx| connection.poll_message(cx)) => match said {
                    Some(Ok(AsyncMessage::Notification(n))) => hears(n.payload()),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e).doing(|| "listen".to_owned()),
                    None => return Err(Error::Wrong("listen: the connection is closed".to_owned())),
                },
                begun = &mut listen, if !listening => {
                    begun.doing(|| "listen".to_owned())?;
                    listening = true;
                    hears("");
                }
            }
        }
    };
    let ended: Result<std::convert::Infallible> = connect.await;
    match ended {
        Err(error) => error,
        Ok(never) => match never {},
    }
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
