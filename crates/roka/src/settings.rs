//! The settings of a deployment: read once from the environment when the program starts, and from a file `.env` beside it in
//! development. All that is wrong is told at once.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use roka_accounts::Registration;
use roka_guard::Keys;
use roka_values::Clock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Environment {
    #[default]
    Development,
    Production,
}

/// A setting of the deployment a system adds to those of Roka: `EnvSetting::new("SHOP_SUPPORT_MAIL", "Where customers write to")`.
#[derive(Clone, Copy, Debug)]
pub struct EnvSetting {
    pub name: &'static str,
    pub about: &'static str,
    pub required: bool,
    /// It is not told to whoever looks at the settings.
    pub secret: bool,
}

impl EnvSetting {
    pub const fn new(name: &'static str, about: &'static str) -> Self {
        Self {
            name,
            about,
            required: true,
            secret: false,
        }
    }
    /// One of a part the program may be built without: with it, it has to be set.
    #[must_use]
    const fn needed(self, built: bool) -> Self {
        Self {
            required: built,
            ..self
        }
    }
    #[must_use]
    pub const fn optional(self) -> Self {
        Self {
            required: false,
            ..self
        }
    }
    #[must_use]
    pub const fn secret(self) -> Self {
        Self {
            secret: true,
            ..self
        }
    }
}

/// In the name of a setting that there is one of for each who vouches: his name, in capitals.
const NAME: &str = "<NAME>";

impl EnvSetting {
    /// What it is really called: once, or once for each of these who vouch.
    fn names(&self, logins: &[String]) -> Vec<String> {
        if !self.name.contains(NAME) {
            return vec![self.name.to_owned()];
        }
        let of = |login: &String| self.name.replace(NAME, &login.to_uppercase());
        logins.iter().map(of).collect()
    }
}

/// What a program is told of its part, where several share the work on machines of different kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub requests: bool,
    /// Rounds that are done again and again, by one instance at a time.
    pub rounds: bool,
    pub lanes: Vec<(roka_tasks::Lane, usize)>,
}

/// One who vouches for people here as OpenID Connect has it: the one login of a company, or Google's.
#[derive(Clone)]
pub struct Login {
    pub name: String,
    /// On its button.
    pub title: String,
    pub issuer: String,
    pub client: String,
    pub secret: String,
    /// Which of what it says of somebody is his login here.
    pub claim: String,
    /// The address it says is somebody's is taken for his: the first time he comes from there, he is the one with that address
    /// here. Otherwise he signs in here first, and ties himself to it.
    pub trusts_address: bool,
    /// Somebody it knows and this system does not gets an account, where anyone may sign up; refused, he does not.
    pub newcomers: bool,
}

/// All settings of a deployment, read.
#[derive(Clone)]
pub struct Settings {
    pub environment: Environment,
    /// As the running program reaches the database.
    pub database: String,
    /// A copy that follows it, for reports and exports, and how far behind it may be.
    pub database_reports: Option<String>,
    pub reports_wait: SignedDuration,
    /// As the program that migrates reaches it, which owns the tables; only `migrate` needs it.
    pub database_owner: Option<String>,
    /// A login that may make logins and databases; only `prepare` needs it.
    pub database_admin: Option<String>,
    pub connections: usize,
    pub listen: String,
    pub public_url: String,
    pub keys: Arc<Keys>,
    pub registration: Registration,
    pub session_idle: SignedDuration,
    pub session_longest: SignedDuration,
    pub second_factor: bool,
    /// Codes to sign in by go to telephone numbers that begin so, and how many a day.
    pub texts: Option<roka_accounts::Reach>,
    /// Those who vouch for people here as OpenID Connect has it, by the names APP_OIDC gives them.
    pub logins: Vec<Login>,
    pub mail: Option<(String, String)>,
    pub most_requests: usize,
    pub busy_wait: Duration,
    pub rate: (u32, u32),
    pub address_header: Option<String>,
    /// Sites of other addresses whose pages may call this one, with the token of a device: `https://app.example.com`.
    pub cors: Vec<String>,
    pub otlp: Option<String>,
    pub drain: Duration,
    pub pages: Option<PathBuf>,
    #[cfg(feature = "files")]
    pub files: String,
    pub cache: Option<String>,
    pub streams: Option<String>,
    /// Where profiles are given, at this machine or the inner network.
    pub admin_listen: Option<std::net::SocketAddr>,
    /// Hosts of the inner network that addresses given from outside may lead to all the same.
    pub outgoing_allow: Vec<String>,
    pub part: Part,
    pub clock: Clock,
    pub zone: jiff::tz::TimeZone,
    /// The language of what the program says to people who chose none and asked for none there are words in.
    /// None: that of the program.
    pub language: Option<String>,
    /// Those the system adds, as they were set.
    pub own: BTreeMap<&'static str, String>,
    /// All that were set, Roka's and the system's, as they may be shown: what is secret by its name alone.
    pub told: BTreeMap<String, String>,
}

/// Each of Roka's own, with what it is. One without which nothing starts anywhere is required; the others say when they are needed.
pub(crate) const ALL: &[EnvSetting] = &[
    EnvSetting::new("APP_ENVIRONMENT", "development or production. Needed."),
    EnvSetting::new("APP_DATABASE_URL", "The database, as the running program reaches it: postgres://login:password@host/database. With a copy that may take its place, both: postgres://login:password@one,other/database?target_session_attrs=read-write. Needed.").secret(),
    EnvSetting::new("APP_DATABASE_URL_REPORTS", "A copy of the database that follows it, which reports and exports read where it answers. Left out, the database itself.").optional().secret(),
    EnvSetting::new("APP_REPORTS_WAIT", "How long a report waits for the copy above to have all that was committed when it was asked for, before it reads the database itself. 2s.").optional(),
    EnvSetting::new("APP_DATABASE_URL_OWNER", "The database as the login that owns its tables reaches it, for `migrate`. Left out in development, the one above.").optional().secret(),
    EnvSetting::new("APP_DATABASE_URL_ADMIN", "A login that may make logins and databases, for `prepare`: it makes the two above as their addresses say.").optional().secret(),
    EnvSetting::new("APP_DB_MAX_CONNS", "Connections each instance opens at most; all of them together stay below what the database allows. 10.").optional(),
    EnvSetting::new("APP_LISTEN", "Where it listens. :8080.").optional(),
    EnvSetting::new("APP_TIME_ZONE", "Whose calendar what is done at a time of the day goes by: Europe/Berlin. UTC.").optional(),
    EnvSetting::new("APP_LANGUAGE", "The language letters and notices are in for whoever chose none and whose browser asks for none there are words in: zh. That of the program's pages.").optional(),
    EnvSetting::new("APP_PUBLIC_URL", "Where people open it, for the links in letters: https://shop.example.com. Needed in production.").optional(),
    EnvSetting::new("APP_KEYS", "Seal what a copy of the database must not give away, and sign what is given out: name:key,name:key, a key from openssl rand -hex 32. The first is in use, the others only open what they sealed. Needed.").secret(),
    EnvSetting::new("APP_REGISTRATION", "How people come by an account: open (anybody signs up), invited, or closed (only those who manage accounts add them). closed.").optional(),
    EnvSetting::new("APP_SECOND_FACTOR", "required: who signs in by his password has to show a second factor too, and who has none sets one up first. Left out, it is each one's choice.").optional(),
    EnvSetting::new("APP_TEXT_SIGN_IN", "People may sign in by a code sent to their telephone number, where the system has a channel that sends texts: how the numbers begin that are sent to, +49,+43; + is any, and lets strangers send texts at your cost to the dearest countries there are. A code is the weakest thing to show: whoever talks the telephone company into it gets another's. Left out, nobody does.").optional(),
    EnvSetting::new("APP_TEXTS_A_DAY", "Such codes a day at most, in all. 500.").optional(),
    EnvSetting::new("APP_OIDC", "Who else vouches for people here, as OpenID Connect has it: the one login of the company, Google. Each by a name of small letters and digits, with the settings below for each, where <NAME> is that name in capitals: google,firm. Left out, nobody.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_ISSUER", "How it calls itself: https://accounts.google.com, https://login.example.com/realms/firm. Needed. There, {APP_PUBLIC_URL}/api/auth/with/<name>/callback is entered as the address people are sent back to.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_CLIENT_ID", "What the system is called there. Needed.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_CLIENT_SECRET", "Its secret there. Needed.").optional().secret(),
    EnvSetting::new("APP_OIDC_<NAME>_TITLE", "What it is called on the button. Its name.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_LOGIN", "Which of what it says of somebody is his login here. email.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_TRUST_ADDRESS", "yes: the first time somebody comes from there, he is the one here with the address it has seen to be his (email_verified), or, where anyone may sign up, somebody new. Only of one that lets nobody take another's address. Left out or no, he signs in here first and ties himself to it.").optional(),
    EnvSetting::new("APP_OIDC_<NAME>_NEWCOMERS", "refused: somebody it knows and this system does not gets no account here, even where anyone may sign up (customers sign up, staff come by the company's login). Left out, he does.").optional(),
    EnvSetting::new("APP_SESSION_IDLE", "How long a session lasts unused. 12h.").optional(),
    EnvSetting::new("APP_SESSION_LONGEST", "How long a session lasts at most. 168h.").optional(),
    EnvSetting::new("APP_SMTP_URL", "Where mail goes out: smtps://name:password@mail.example.com. Left out, in development it is written into the log; in production it waits.").optional().secret(),
    EnvSetting::new("APP_SMTP_FROM", "Whom mail is from: Shop <mail@shop.example.com>. Needed with the one above.").optional(),
    EnvSetting::new("APP_MAX_REQUESTS", "Requests worked on at once, more wait a little, then 503. Four to a connection.").optional(),
    EnvSetting::new("APP_BUSY_WAIT", "How long a request waits for a place when all are taken. 100ms.").optional(),
    EnvSetting::new("APP_RATE", "Requests a second each caller may make on average. 20.").optional(),
    EnvSetting::new("APP_BURST", "And at once. 100.").optional(),
    EnvSetting::new("APP_CORS_ORIGINS", "Sites of other addresses whose pages may call this one, with the token of a device, never a cookie: https://app.example.com,https://m.example.com. Left out, none.").optional(),
    EnvSetting::new("APP_CLIENT_IP_HEADER", "The header in which the proxy says where a request comes from. Left out, the other end of the connection.").optional(),
    EnvSetting::new("APP_OTLP_ENDPOINT", "Where spans and metrics go, an OTLP/HTTP collector: http://collector:4318, with no login in it. Left out, they are not sent.").optional(),
    EnvSetting::new("APP_DRAIN", "How long the program says it is not ready before it stops taking requests. 5s.").optional(),
    EnvSetting::new("APP_WEB_DIR", "The folder of the built pages. Left out, none.").optional(),
    EnvSetting::new("APP_FILES", "Where the files people send and the system makes are kept: a folder that is there, or a bucket as https://KEY:SECRET@host/bucket?region=eu-central-1. Needed, unless the program is built without the feature `files`.").needed(cfg!(feature = "files")).secret(),
    EnvSetting::new("APP_CACHE_URL", "A Redis or Valkey beside the instances, which they share what they keep for a while in: redis://:password@host:6379. Left out, each keeps its own.").optional().secret(),
    EnvSetting::new("APP_STREAMS_URL", "Where the system tells others and hears them: kafka://host:9092 or amqp://user:password@host:5672. Left out, nothing is told or heard.").optional().secret(),
    EnvSetting::new("APP_ADMIN_LISTEN", "Where what the program spends its time and memory on is given, apart from the program's own address: an address of this machine or the inner network with a port, 127.0.0.1:6060. Left out, nowhere.").optional(),
    EnvSetting::new("APP_OUTGOING_ALLOW", "Hosts of the inner network that an address a person typed may lead to all the same (a webhook to the company's own system): erp.local,10.0.0.7:8443, http://legacy.local:8080 for one without a certificate. Left out, only https on port 443 to the open internet.").optional(),
    EnvSetting::new("APP_DOES", "What this instance does: requests rounds io=8 memory=1 cpu=4 heavy=2. Left out, all of it.").optional(),
    EnvSetting::new("APP_CLOCK", "Only in development: the clock stands at this moment, such as 2026-12-16T10:00:00Z.").optional(),
];

/// The settings of what a program may be built without, the feature of roka that gives it, and whether this one has it.
const PARTS: &[(&str, &str, bool)] = &[
    ("APP_ADMIN_LISTEN", "profiling", cfg!(feature = "profiling")),
    ("APP_CACHE_URL", "cache", cfg!(feature = "cache")),
    ("APP_FILES", "files", cfg!(feature = "files")),
    ("APP_OIDC", "oidc", cfg!(feature = "oidc")),
    ("APP_SMTP_URL", "mail", cfg!(feature = "mail")),
    (
        "APP_STREAMS_URL",
        "kafka or rabbitmq",
        cfg!(feature = "streams"),
    ),
];

/// A value as it may be shown: of a login (`name:password@…`), with or without a scheme before it, all up to the `@` is left out.
fn without_login(value: &str) -> String {
    match value.rsplit_once('@') {
        Some((login, rest)) if login.contains(':') => {
            let scheme = login.split_once("://").map(|(scheme, _)| scheme);
            let scheme = scheme.map_or(String::new(), |scheme| format!("{scheme}://"));
            format!("{scheme}(set)@{rest}")
        }
        _ => value.to_owned(),
    }
}

/// Reads settings and gathers all that is wrong with them.
struct Reader<'a> {
    get: &'a dyn Fn(&str) -> Option<String>,
    wrong: Vec<String>,
}

impl Reader<'_> {
    fn maybe(&self, name: &str) -> Option<String> {
        (self.get)(name).filter(|v| !v.is_empty())
    }
    fn must(&mut self, name: &str) -> String {
        self.maybe(name).unwrap_or_else(|| {
            self.wrong
                .push(format!("{name} is not set; `env` says what it is"));
            String::new()
        })
    }
    fn or<T>(&mut self, name: &str, usual: T, what: &str, read: impl Fn(&str) -> Option<T>) -> T {
        let Some(said) = self.maybe(name) else {
            return usual;
        };
        read(&said).unwrap_or_else(|| {
            self.not(name, &said, what);
            usual
        })
    }
    /// What is set is not `what` it has to be. With an `@` in it, it may hold a password, and is not shown.
    fn not(&mut self, name: &str, said: &str, what: &str) {
        self.wrong.push(if said.contains('@') {
            format!("{name} is not {what}")
        } else {
            format!("{name} is {said:?}, not {what}")
        });
    }
    /// An address that begins with one of `schemes` and has no login in it: those are shown, and sent to others.
    fn address(&mut self, name: &str, schemes: &[&str], like: &str) -> Option<String> {
        let said = self.maybe(name)?;
        if said.contains('@') || !schemes.iter().any(|s| said.starts_with(s)) {
            self.not(
                name,
                &said,
                &format!("an address such as {like}, with no login in it"),
            );
        }
        Some(said)
    }
}

fn number(least: u32) -> impl Fn(&str) -> Option<u32> {
    move |said| said.parse().ok().filter(|n| *n >= least)
}
fn time(most: Duration) -> impl Fn(&str) -> Option<Duration> {
    move |said| {
        Duration::try_from(said.parse::<SignedDuration>().ok()?)
            .ok()
            .filter(|d| *d <= most)
    }
}

impl Settings {
    /// Reads them from what `get` gives; `own` are those the system adds.
    pub fn read(get: &dyn Fn(&str) -> Option<String>, own: &[EnvSetting]) -> Result<Self, String> {
        let mut r = Reader {
            get,
            wrong: Vec::new(),
        };
        let environment = match r.must("APP_ENVIRONMENT").as_str() {
            "" | "development" => Environment::Development,
            "production" => Environment::Production,
            other => {
                r.not("APP_ENVIRONMENT", other, "development or production");
                Environment::Development
            }
        };
        let production = environment == Environment::Production;
        let keys = r.must("APP_KEYS");
        let keys = Keys::read(&keys).unwrap_or_else(|wrong| {
            if !keys.is_empty() {
                r.wrong.push(format!("APP_KEYS: {wrong}"));
            }
            Keys::default()
        });
        let database = r.must("APP_DATABASE_URL");
        let database_owner = r
            .maybe("APP_DATABASE_URL_OWNER")
            .or_else(|| (!production).then(|| database.clone()));
        let connections = r.or("APP_DB_MAX_CONNS", 10, "a number from 2 up", number(2));
        let open: &[&str] = if production {
            &["https://"]
        } else {
            &["https://", "http://"]
        };
        let public_url = match r.address("APP_PUBLIC_URL", open, "https://shop.example.com") {
            Some(url) => url,
            None if production => r.must("APP_PUBLIC_URL"),
            None => "http://localhost:8080".to_owned(),
        };
        let registration = r.or(
            "APP_REGISTRATION",
            Registration::Closed,
            "open, invited or closed",
            |said| said.parse().ok(),
        );
        let hours = |most: i64| {
            move |said: &str| {
                said.parse::<SignedDuration>()
                    .ok()
                    .filter(|d| d.is_positive() && *d <= SignedDuration::from_hours(most))
            }
        };
        let second_factor = r.or(
            "APP_SECOND_FACTOR",
            false,
            "required, or left out",
            |said| (said == "required").then_some(true),
        );
        let to = r.or(
            "APP_TEXT_SIGN_IN",
            Vec::new(),
            "how numbers begin, such as +49,+43, or + for any",
            |said| {
                said.split(',')
                    .map(|one| {
                        let digits = one.trim().strip_prefix('+')?;
                        let fits = digits.len() <= 14
                            && !digits.starts_with('0')
                            && digits.bytes().all(|b| b.is_ascii_digit());
                        fits.then(|| format!("+{digits}"))
                    })
                    .collect()
            },
        );
        let a_day = r.or("APP_TEXTS_A_DAY", 500, "a number from 1 up", number(1));
        let texts = (!to.is_empty()).then(|| roka_accounts::Reach {
            to,
            a_day: i64::from(a_day),
        });
        let names = r.or(
            "APP_OIDC",
            Vec::new(),
            "names of small letters and digits, each once, such as google,firm",
            names,
        );
        let logins = names.iter().map(|name| login(&mut r, name)).collect();
        let mail = r
            .maybe("APP_SMTP_URL")
            .map(|url| (url, r.must("APP_SMTP_FROM")));
        let clock = match r.maybe("APP_CLOCK") {
            None => Clock::default(),
            Some(_) if production => {
                r.wrong
                    .push("APP_CLOCK is set: production goes by the clock on the wall".to_owned());
                Clock::default()
            }
            Some(at) => match at.parse::<Timestamp>() {
                Ok(at) => Clock::at(at),
                Err(e) => {
                    r.wrong.push(format!(
                        "APP_CLOCK is not a moment such as 2026-12-16T10:00:00Z: {e}"
                    ));
                    Clock::default()
                }
            },
        };
        let zone = r.or(
            "APP_TIME_ZONE",
            jiff::tz::TimeZone::UTC,
            "a time zone such as Europe/Berlin",
            |said| jiff::tz::TimeZone::get(said).ok(),
        );
        let language = r.or(
            "APP_LANGUAGE",
            None,
            "a language such as en or zh",
            |said| roka_core::is_language(said).then(|| Some(said.to_owned())),
        );
        let otlp = r.address(
            "APP_OTLP_ENDPOINT",
            &["https://", "http://"],
            "http://collector:4318",
        );
        let part = r.or(
            "APP_DOES",
            Part::all(),
            "some of requests, rounds, io=, memory=, cpu=, heavy=, each once",
            Part::read,
        );
        for (name, part, built) in PARTS {
            if !built && r.maybe(name).is_some() {
                r.wrong.push(format!(
                    "{name} is set, but this program is built without the part `{part}` that gives it: build it with the feature \
                     `{part}` of roka, or leave {name} out"
                ));
            }
        }
        let each = ALL.iter().chain(own);
        let each =
            each.flat_map(|setting| setting.names(&names).into_iter().map(move |n| (setting, n)));
        let told = each.filter_map(|(setting, name)| {
            let value = r.maybe(&name)?;
            let shown = if setting.secret {
                "(set)".to_owned()
            } else {
                without_login(&value)
            };
            Some((name, shown))
        });
        let told = told.collect();
        let mut own_set = BTreeMap::new();
        for setting in own {
            match r.maybe(setting.name) {
                Some(value) => {
                    own_set.insert(setting.name, value);
                }
                None if setting.required => r
                    .wrong
                    .push(format!("{} is not set: {}", setting.name, setting.about)),
                None => {}
            }
        }
        let settings = Self {
            environment,
            database_reports: r.maybe("APP_DATABASE_URL_REPORTS"),
            reports_wait: r.or(
                "APP_REPORTS_WAIT",
                SignedDuration::from_secs(2),
                "a time such as 2s, up to 20s",
                |said: &str| {
                    said.parse::<SignedDuration>()
                        .ok()
                        .filter(|d| d.is_positive() && *d <= SignedDuration::from_secs(20))
                },
            ),
            database_owner,
            database_admin: r.maybe("APP_DATABASE_URL_ADMIN"),
            database,
            connections: connections as usize,
            listen: r.maybe("APP_LISTEN").unwrap_or_else(|| ":8080".to_owned()),
            public_url,
            keys: Arc::new(keys),
            registration,
            session_idle: r.or(
                "APP_SESSION_IDLE",
                SignedDuration::from_hours(12),
                "a time such as 12h",
                hours(24 * 90),
            ),
            session_longest: r.or(
                "APP_SESSION_LONGEST",
                SignedDuration::from_hours(7 * 24),
                "a time such as 168h",
                hours(24 * 366),
            ),
            mail,
            second_factor,
            texts,
            logins,
            most_requests: r.or(
                "APP_MAX_REQUESTS",
                4 * connections,
                "a number from 1 up",
                number(1),
            ) as usize,
            busy_wait: r.or(
                "APP_BUSY_WAIT",
                Duration::from_millis(100),
                "a time from 0s to 10s such as 100ms",
                time(Duration::from_secs(10)),
            ),
            rate: (
                r.or("APP_RATE", 20, "a number from 1 up", number(1)),
                r.or("APP_BURST", 100, "a number from 1 up", number(1)),
            ),
            address_header: r.maybe("APP_CLIENT_IP_HEADER"),
            cors: r.or(
                "APP_CORS_ORIGINS",
                Vec::new(),
                "sites such as https://app.example.com, apart by commas",
                |said| {
                    said.split(',')
                        .map(|one| {
                            let one = one.trim();
                            let (scheme, host) = one.split_once("://")?;
                            let fits = matches!(scheme, "https" | "http")
                                && !host.is_empty()
                                && !host.contains('/');
                            fits.then(|| one.to_owned())
                        })
                        .collect()
                },
            ),
            otlp,
            drain: r.or(
                "APP_DRAIN",
                Duration::from_secs(5),
                "a time from 0s to 1m such as 5s",
                time(Duration::from_mins(1)),
            ),
            pages: r.maybe("APP_WEB_DIR").map(Into::into),
            #[cfg(feature = "files")]
            files: r.must("APP_FILES"),
            cache: r.maybe("APP_CACHE_URL"),
            streams: r.maybe("APP_STREAMS_URL"),
            admin_listen: admin_listen(&mut r),
            outgoing_allow: r.maybe("APP_OUTGOING_ALLOW").map_or_else(Vec::new, |said| {
                said.split(',')
                    .map(|one| one.trim().to_owned())
                    .filter(|one| !one.is_empty())
                    .collect()
            }),
            part,
            clock,
            zone,
            language,
            own: own_set,
            told,
        };
        if r.wrong.is_empty() {
            Ok(settings)
        } else {
            Err(r.wrong.join("\n"))
        }
    }

    /// Those of the environment, and in development those of `.env` beneath them. A name that begins as Roka's and is none of them
    /// is a slip of who wrote it: it would do nothing.
    pub fn from_env(own: &[EnvSetting]) -> Result<Self, String> {
        let file = dot_env();
        let get = |name: &str| std::env::var(name).ok().or_else(|| file.get(name).cloned());
        let names: BTreeSet<String> = std::env::vars()
            .map(|(n, _)| n)
            .chain(file.keys().cloned())
            .collect();
        let logins = get("APP_OIDC").and_then(|said| self::names(&said));
        let logins = logins.unwrap_or_default();
        let known: BTreeSet<String> = ALL
            .iter()
            .chain(own)
            .flat_map(|setting| setting.names(&logins))
            .collect();
        let unknown: Vec<String> = names
            .iter()
            .filter(|n| n.starts_with("APP_") && !known.contains(*n))
            .map(|n| format!("{n} is no setting; `env` lists them all"))
            .collect();
        let read = Self::read(&get, own);
        let production = get("APP_ENVIRONMENT").as_deref() == Some("production");
        if production && !file.is_empty() {
            return Err("a .env is read only in development: in production the settings come from the environment".to_owned());
        }
        match (read, unknown.is_empty()) {
            (Ok(settings), true) => Ok(settings),
            (Ok(_), false) => Err(unknown.join("\n")),
            (Err(wrong), _) => Err(unknown
                .into_iter()
                .chain([wrong])
                .collect::<Vec<_>>()
                .join("\n")),
        }
    }

    /// One the system added.
    pub fn get(&self, setting: &EnvSetting) -> Option<&str> {
        self.own.get(setting.name).map(String::as_str)
    }
}

/// `google,firm`: each a name, and none twice.
fn names(said: &str) -> Option<Vec<String>> {
    let names: Vec<String> = said.split(',').map(|one| one.trim().to_owned()).collect();
    let fits =
        |(i, name): (usize, &String)| roka_accounts::is_name(name) && !names[..i].contains(name);
    names.iter().enumerate().all(fits).then_some(names)
}

/// The settings of one who vouches.
fn login(r: &mut Reader, name: &str) -> Login {
    let of = |what: &str| format!("APP_OIDC_{}_{what}", name.to_uppercase());
    let issuer = r.address(
        &of("ISSUER"),
        &["https://", "http://"],
        "https://login.example.com/realms/firm",
    );
    Login {
        name: name.to_owned(),
        title: r.maybe(&of("TITLE")).unwrap_or_else(|| name.to_owned()),
        issuer: issuer.unwrap_or_else(|| r.must(&of("ISSUER"))),
        client: r.must(&of("CLIENT_ID")),
        secret: r.must(&of("CLIENT_SECRET")),
        claim: r.maybe(&of("LOGIN")).unwrap_or_else(|| "email".to_owned()),
        trusts_address: r.or(
            &of("TRUST_ADDRESS"),
            false,
            "yes or no",
            |said| match said {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            },
        ),
        newcomers: r.or(&of("NEWCOMERS"), true, "refused, or left out", |said| {
            (said == "refused").then_some(false)
        }),
    }
}

/// Where what the program spends its time and memory on is given.
fn admin_listen(r: &mut Reader) -> Option<std::net::SocketAddr> {
    #[cfg(feature = "profiling")]
    return r.or(
        "APP_ADMIN_LISTEN",
        None,
        "an address of this machine or the inner network with a port, such as 127.0.0.1:6060",
        |said| crate::profiling::address(said).map(Some),
    );
    #[cfg(not(feature = "profiling"))]
    {
        let _ = r;
        None
    }
}

/// `NAME=value` a line, of `.env` in the folder it runs in; `#` begins what is said of it.
fn dot_env() -> BTreeMap<String, String> {
    let Ok(all) = std::fs::read_to_string(".env") else {
        return BTreeMap::new();
    };
    let lines = all
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let pairs = lines.filter_map(|line| {
        let (name, value) = line
            .strip_prefix("export ")
            .unwrap_or(line)
            .split_once('=')?;
        let value = value.trim().trim_matches('"').trim_matches('\'');
        Some((name.trim().to_owned(), value.to_owned()))
    });
    pairs.collect()
}

impl Part {
    /// All of it, as one instance alone does: half of the cores at most for reckoning, so that requests are answered meanwhile.
    fn all() -> Self {
        use roka_tasks::Lane;
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            requests: true,
            rounds: true,
            lanes: vec![
                (Lane::Io, 8),
                (Lane::Memory, 1),
                (Lane::Cpu, (cores / 2).max(1)),
                (Lane::Heavy, 2),
            ],
        }
    }

    /// Words such as `requests rounds io=8 cpu=4`.
    fn read(said: &str) -> Option<Self> {
        let mut part = Self {
            requests: false,
            rounds: false,
            lanes: Vec::new(),
        };
        for word in said.split_whitespace() {
            match word.split_once('=') {
                None if word == "requests" => part.requests = true,
                None if word == "rounds" => part.rounds = true,
                Some((lane, most)) => {
                    let lane = *roka_tasks::Lane::ALL.iter().find(|l| l.as_str() == lane)?;
                    if part.lanes.iter().any(|(l, _)| *l == lane) {
                        return None;
                    }
                    part.lanes
                        .push((lane, most.parse().ok().filter(|n| (1..=1000).contains(n))?));
                }
                None => return None,
            }
        }
        (part.requests || part.rounds || !part.lanes.is_empty()).then_some(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever is read is among those `env` lists and `from_env` takes: one that is read and not listed would be refused.
    #[test]
    fn every_setting_read_is_listed() {
        let asked = std::sync::Mutex::new(BTreeSet::new());
        let get = |name: &str| {
            asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(name.to_owned());
            (name == "APP_OIDC").then(|| "firm".to_owned())
        };
        let _ = Settings::read(&get, &[]);
        let asked = asked
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let logins = ["firm".to_owned()];
        let known: BTreeSet<String> = ALL.iter().flat_map(|s| s.names(&logins)).collect();
        assert!(asked.contains("APP_OIDC_FIRM_ISSUER"), "{asked:?}");
        let missing: Vec<&String> = asked.difference(&known).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    const KEYS: &str = "dev:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// Built with profiling, an address is taken and one said wrongly is told as such.
    #[cfg(feature = "profiling")]
    #[test]
    fn an_admin_address_with_profiling_is_read() {
        assert!(read(&[("APP_ADMIN_LISTEN", "127.0.0.1:6060")]).is_ok());
        let wrong = read(&[("APP_ADMIN_LISTEN", "soon")])
            .err()
            .unwrap_or_default();
        assert!(wrong.contains("APP_ADMIN_LISTEN is \"soon\""), "{wrong}");
    }

    /// Asked for what the program was built without, it says that instead of doing nothing. Runs in full where roka is built
    /// alone with less (`cargo nextest run -p roka --no-default-features`): in the workspace all of it is built in.
    #[test]
    fn what_is_asked_of_a_part_not_built_in_is_refused() {
        for (name, part, built) in PARTS {
            let told = read(&[(name, "https://shop.example.com")])
                .err()
                .unwrap_or_default();
            let refused = told.contains(&format!(
                "{name} is set, but this program is built without the part `{part}`"
            ));
            assert_eq!(refused, !built, "{name}: {told}");
        }
    }

    /// Whatever holds a password, rightly or wrongly written, neither an error nor what is told of the settings shows it.
    #[test]
    fn no_password_is_shown() {
        const PASSWORD: &str = "hunter2";
        let own = [EnvSetting::new("SHOP_CARRIER", "Where the carrier is called").optional()];
        let logins = ["firm".to_owned()];
        for name in ALL.iter().chain(&own).flat_map(|s| s.names(&logins)) {
            for value in [
                "https://shop:hunter2@host/x",
                "s3://shop:hunter2@host/x",
                "redis://:hunter2@host:6379",
                "https://shop:hunter2/,x@host",
                "shop:hunter2@host",
            ] {
                let get = |asked: &str| match asked {
                    _ if asked == name => Some(value.to_owned()),
                    "APP_ENVIRONMENT" => Some("development".to_owned()),
                    "APP_DATABASE_URL" => Some("postgres://app:x@db/shop".to_owned()),
                    "APP_KEYS" => Some(KEYS.to_owned()),
                    "APP_FILES" => Some("files".to_owned()),
                    _ if !name.starts_with("APP_OIDC_") => None,
                    "APP_OIDC" => Some("firm".to_owned()),
                    "APP_OIDC_FIRM_ISSUER" => Some("https://login.example.com".to_owned()),
                    "APP_OIDC_FIRM_CLIENT_ID" | "APP_OIDC_FIRM_CLIENT_SECRET" => {
                        Some("us".to_owned())
                    }
                    _ => None,
                };
                let said = match Settings::read(&get, &own) {
                    Ok(settings) => format!("{:?}", settings.told),
                    Err(wrong) => wrong,
                };
                assert!(!said.contains(PASSWORD), "{name}: {said}");
            }
        }
    }

    fn read(more: &[(&str, &str)]) -> Result<Settings, String> {
        let usual = [
            ("APP_ENVIRONMENT", "production"),
            ("APP_DATABASE_URL", "postgres://app:x@db/shop"),
            ("APP_PUBLIC_URL", "https://shop.example.com"),
            ("APP_KEYS", KEYS),
            ("APP_FILES", "/files"),
        ];
        let mut all: std::collections::HashMap<_, _> = usual.iter().chain(more).copied().collect();
        if !cfg!(feature = "files") && !more.iter().any(|(name, _)| *name == "APP_FILES") {
            all.remove("APP_FILES");
        }
        Settings::read(
            &|name| all.get(name).map(|v| (*v).to_owned()),
            &[EnvSetting::new("SHOP_X", "x").optional()],
        )
    }

    #[test]
    fn what_is_left_out_has_its_usual_value() {
        let s = read(&[]).unwrap();
        assert_eq!(
            (s.connections, s.most_requests, s.listen.as_str()),
            (10, 40, ":8080")
        );
        assert_eq!(
            (s.registration, s.database_owner),
            (Registration::Closed, None)
        );
        assert!(s.part.requests && s.part.rounds && s.part.lanes.len() == 4);
    }

    /// Several vouch, each with settings of its own; what one lacks is told by its name.
    #[cfg(feature = "oidc")]
    #[test]
    fn each_who_vouches_has_settings_of_its_own() {
        let google = [
            ("APP_OIDC", "google, firm"),
            ("APP_OIDC_GOOGLE_ISSUER", "https://accounts.google.com"),
            ("APP_OIDC_GOOGLE_CLIENT_ID", "us"),
            ("APP_OIDC_GOOGLE_CLIENT_SECRET", "s"),
            ("APP_OIDC_GOOGLE_TITLE", "Google"),
            ("APP_OIDC_GOOGLE_TRUST_ADDRESS", "yes"),
        ];
        let wrong = read(&google).err().unwrap_or_default();
        assert!(
            wrong.contains("APP_OIDC_FIRM_ISSUER") && !wrong.contains("GOOGLE"),
            "{wrong}"
        );
        let firm = [
            ("APP_OIDC_FIRM_ISSUER", "https://login.firm.example"),
            ("APP_OIDC_FIRM_CLIENT_ID", "us"),
            ("APP_OIDC_FIRM_CLIENT_SECRET", "s"),
            ("APP_OIDC_FIRM_NEWCOMERS", "refused"),
        ];
        let all: Vec<_> = google.iter().chain(&firm).copied().collect();
        let set = read(&all).unwrap();
        let told = |l: &Login| {
            (
                l.name.clone(),
                l.title.clone(),
                l.trusts_address,
                l.newcomers,
            )
        };
        assert_eq!(
            set.logins.iter().map(told).collect::<Vec<_>>(),
            [
                ("google".to_owned(), "Google".to_owned(), true, true),
                ("firm".to_owned(), "firm".to_owned(), false, false),
            ]
        );
        assert_eq!(set.told["APP_OIDC_FIRM_CLIENT_SECRET"], "(set)");
        for names in ["google,google", "Google", "1st", "a-b", "google,"] {
            let wrong = read(&[("APP_OIDC", names)]).err().unwrap_or_default();
            assert!(wrong.contains("APP_OIDC is"), "{names}: {wrong}");
        }
    }

    #[test]
    fn all_that_is_wrong_is_told_at_once() {
        let wrong = [
            ("APP_DB_MAX_CONNS", "1"),
            ("APP_CLOCK", "2026-12-16T10:00:00Z"),
            ("APP_KEYS", "1:0123"),
            ("APP_PUBLIC_URL", "http://shop.example.com"),
            ("APP_REGISTRATION", "sometimes"),
            ("APP_DOES", "cpu=2 cpu=3"),
        ];
        let Err(told) = read(&wrong) else {
            panic!("taken")
        };
        for (name, _) in wrong {
            assert!(told.contains(name), "{name}: {told}");
        }
    }

    /// A program that keeps files does not start until it is told where: nobody is to learn of it by sending one.
    #[cfg(feature = "files")]
    #[test]
    fn where_files_are_kept_has_to_be_said() {
        let wrong = read(&[("APP_FILES", "")]).err().unwrap_or_default();
        assert_eq!(wrong, "APP_FILES is not set; `env` says what it is");
        assert_eq!(read(&[]).unwrap().files, "/files");
    }

    #[test]
    fn every_setting_says_what_it_is() {
        for EnvSetting { name, about, .. } in ALL {
            assert!(name.starts_with("APP_") && about.len() > 10, "{name}");
        }
    }
}
