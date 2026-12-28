//! What a test of a system needs: the system on a database of its own, people who use it over HTTP as a browser or a program does,
//! the mail that would have gone out, a clock to turn. Only for tests: what goes wrong ends the test with what it was.
#![allow(
    clippy::panic,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

mod client;
mod company;
mod database_of;

pub use database_of::{migrations_block_nobody, server};
pub use tokio_postgres::Client as DatabaseClient;
mod device;
mod receiver;
mod sessions;
mod source;
mod strangers;

pub use axum::{
    body::Body,
    http::{HeaderMap, Method},
};
pub use client::{Answer, Client, Live};
pub use company::Company;
pub use device::Device;
pub use jiff::SignedDuration;
pub use receiver::{Got, Receiver};
pub use roka::mail::Sent;
pub use serde_json::{Value, json};
pub use source::Source;
pub use strangers::Strangers;

use std::{
    pin::Pin,
    sync::{Arc, OnceLock},
};

use axum::Router;
use jiff::Timestamp;
use roka::{App, Program, Settings, core::Context, mail::Mailer};
use roka_values::Clock;

/// The password of everybody a test makes.
pub const PASSWORD: &str = "correct horse battery";

/// A system for one test, on a database of its own.
pub struct TestApp {
    pub program: Program,
    router: Router,
    made: Arc<database_of::Made>,
    /// The administrator, made when he is first asked for.
    admin: OnceLock<Client>,
    sessions: Arc<sessions::Sessions>,
    /// Whether he is there already: made in the system this one goes on from.
    has_admin: bool,
    settings_given: Vec<(String, String)>,
    /// Goes with it: what listens to a database that is gone would try again each second, and fill the log of the tests after it.
    listening: Listening,
}

/// A system as it stood when it was left ([`TestApp::leave`]): others begin there, each on a copy.
pub struct Left {
    made: database_of::Made,
    has_admin: bool,
    settings_given: Vec<(String, String)>,
    mails: Vec<Sent>,
}

/// What a test waits for, kept on the heap: unoptimised, a test's own function has room on its stack for each thing it waits for, all
/// of them at once, and a test that asks for much runs out of the two megabytes a thread has. Made in a function of its own, so that
/// its room is given back before it is waited for.
#[inline(never)]
fn on_heap<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}

fn system_of(settings: &[(&str, &str)]) -> roka::core::System {
    let system = settings.iter().find(|(name, _)| *name == "APP_SYSTEM");
    let system = system.and_then(|(_, value)| roka::core::System::of(value));
    system.unwrap_or_default()
}

impl Left {
    /// The system goes on from there, on a copy of its database and its files, with the clock standing where it stood and the mail
    /// nobody has looked at; `settings` are those that are others now. What it kept in memory is gone, as when a program starts
    /// anew; whoever was signed in signs in again.
    pub async fn again(&self, app: App, settings: &[(&str, &str)]) -> TestApp {
        let made = Arc::new(database_of::Made(database_of::copy(&self.made.0).await));
        copied(&self.made.files(), &made.files());
        let mut all = self.settings_given.clone();
        all.extend(places(&made));
        all.extend(given(settings));
        let mails = self.mails.clone();
        on_heap(|| TestApp::on(app, made, all, self.has_admin, mails)).await
    }
}

impl TestApp {
    /// Puts the system together on a new database that has all its tables, with the clock standing at the beginning of 2027 and
    /// the mail kept. `settings` are those of a deployment the test wants besides: `[("APP_REGISTRATION", "open")]`.
    pub async fn start(app: App, settings: &[(&str, &str)]) -> Self {
        let new = database_of::new(&app, system_of(settings)).await;
        Self::begin(app, settings, new).await
    }

    /// The same on a database that stood before a migration was written (`("roka_tasks", "20261228131410_until.sql")`), had in it what
    /// `filled` puts there, and was brought up to date: what an upgrade does to a system in use.
    pub async fn upgraded(
        app: App,
        settings: &[(&str, &str)],
        before: (&'static str, &'static str),
        filled: &str,
    ) -> Self {
        let new = database_of::upgraded(&app, system_of(settings), before, filled).await;
        Self::begin(app, settings, new).await
    }

    async fn begin(app: App, settings: &[(&str, &str)], new: String) -> Self {
        // What goes wrong inside is in the log, which the test shows where it fails.
        static LOG: OnceLock<()> = OnceLock::new();
        LOG.get_or_init(|| {
            if let Err(error) = roka_telemetry::start(None, "test", "test") {
                eprintln!("no log: {error}");
            }
        });
        roka::accounts::cost(Some(roka::accounts::Cost {
            memory: 64,
            passes: 1,
        }));
        let made = Arc::new(database_of::Made(new));
        std::fs::create_dir_all(made.files()).unwrap();
        let keys = format!("test:{}", "ab".repeat(32));
        let mut all = places(&made);
        all.extend(given(&[
            ("APP_ENVIRONMENT", "development"),
            ("APP_KEYS", &keys),
            ("APP_PUBLIC_URL", "https://example.test"),
            ("APP_CLOCK", "2027-01-04T09:00:00Z"),
            ("APP_DB_MAX_CONNS", "8"),
            ("APP_RATE", "1000"),
            ("APP_BURST", "1000"),
        ]));
        all.extend(given(settings));
        on_heap(|| Self::on(app, made, all, false, Vec::new())).await
    }

    /// The system on a database that is there, with these settings.
    async fn on(
        app: App,
        made: Arc<database_of::Made>,
        all: Vec<(String, String)>,
        has_admin: bool,
        mails: Vec<Sent>,
    ) -> Self {
        let program = program_of(app, &all, mails).await;
        let router = program.router().unwrap();
        let listening = listening(&program).await;
        // A daily one is due from now on, as in a running system: a test that turns the clock sees it done.
        program.know_rounds().await.unwrap();
        Self {
            program,
            router,
            sessions: Arc::new(sessions::Sessions::of(&made.0)),
            made,
            admin: OnceLock::new(),
            has_admin,
            settings_given: all,
            listening,
        }
    }

    /// Ends it, and keeps what it has come to for others to go on from: what many tries begin with alike is done once.
    pub async fn leave(self) -> Left {
        let (now, mails) = (self.now().to_string(), self.mails());
        let has_admin = self.has_admin || self.admin.get().is_some();
        let mut settings_given = self.settings_given;
        settings_given.push(("APP_CLOCK".to_owned(), now));
        drop((self.listening, self.program, self.router, self.admin));
        let made = Arc::into_inner(self.made).expect("another system is on this database");
        database_of::closed(&made.0).await;
        Left {
            made,
            has_admin,
            settings_given,
            mails,
        }
    }

    /// The settings it stands on, by the names they have in the environment: for the program itself, run beside it on the same
    /// database.
    pub fn settings(&self) -> &[(String, String)] {
        &self.settings_given
    }

    pub fn context(&self) -> &Context {
        &self.program.cx
    }
    /// The name of its database on the test server: for a copy that follows that server (`APP_DATABASE_URL_REPORTS` of another
    /// instance), which has the same databases by the same names.
    pub fn database(&self) -> &str {
        &self.made.0
    }
    pub fn clock(&self) -> &Clock {
        &self.program.cx.clock
    }
    /// The moment the clock stands at, which is the system's now.
    pub fn now(&self) -> Timestamp {
        self.program.cx.now()
    }
    /// Turns the clock on by so long. Nothing is done by it: [`TestApp::rounds`] and [`TestApp::work`] do what has come due.
    ///
    /// Whoever is signed in stays so, as one who is there all the while: what he showed lately, his password too, he has shown as lately as
    /// before, and what asks for it goes on without asking. [`TestApp::away`] is for what ends unused, and for what runs out.
    pub fn later(&self, by: jiff::SignedDuration) {
        self.away(by);
        self.sessions.fall_behind(by);
    }
    /// The same with nobody there: sessions end that are not used for so long, and who wants to do something that matters shows anew that
    /// it is he.
    pub fn away(&self, by: jiff::SignedDuration) {
        self.clock().turn(self.now() + by).unwrap();
    }
    /// All its routes, to be served at an address of its own.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Somebody who is not signed in, at an address of his own.
    pub fn anyone(&self) -> Client {
        Client::new(self)
    }

    /// The administrator: he may do all.
    pub async fn admin(&self) -> &Client {
        if let Some(admin) = self.admin.get() {
            return admin;
        }
        let (cx, login) = (self.context(), "admin@example.test");
        if !self.has_admin {
            on_heap(|| {
                roka::accounts::first_administrator(cx, login, PASSWORD, |tx, account| {
                    use roka::permissions::Permit;
                    Box::pin(tx.grant(
                        account,
                        &roka::permissions::ADMINISTRATOR,
                        roka::core::Scope::Everything,
                    ))
                })
            })
            .await
            .unwrap();
        }
        let client = self.anyone().signed_in(login, PASSWORD).await;
        self.admin.get_or_init(|| client)
    }

    /// Somebody who signs up by himself, as anybody does where everybody may: by the link in his mail.
    pub async fn sign_up(&self, email: &str) -> Client {
        let anyone = self.anyone();
        anyone
            .post("/api/auth/register", json!({"email": email}))
            .await
            .ok();
        self.work().await;
        let secret = self.link_to(email);
        let body = json!({"secret": secret, "password": PASSWORD});
        let answer = anyone.post("/api/auth/register/complete", body).await;
        answer.ok();
        anyone
    }

    /// An account added by the administrator, with a password, signed in. With an @ the login is an address.
    pub async fn person(&self, login: &str) -> Client {
        let kind = if login.contains('@') {
            "email"
        } else {
            "username"
        };
        let added = self
            .admin()
            .await
            .post("/api/accounts", json!({"kind": "person", kind: login}))
            .await
            .ok();
        let secret = match added["link"].as_str() {
            Some(link) => link.rsplit_once('#').unwrap().1.to_owned(),
            // It went to his address instead.
            None => {
                self.work().await;
                self.link_to(login)
            }
        };
        let anyone = self.anyone();
        let body = json!({"secret": secret, "password": PASSWORD});
        anyone.post("/api/auth/recover/complete", body).await.ok();
        anyone.signed_in(login, PASSWORD).await
    }

    /// A program with a key of its own, which holds this role in this place.
    pub async fn program(&self, name: &str) -> (Client, roka::core::Id<roka::core::Account>) {
        let admin = self.admin().await;
        let added = admin
            .post(
                "/api/accounts",
                json!({"kind": "program", "username": name}),
            )
            .await
            .ok();
        let account: roka::core::Id<roka::core::Account> =
            added["account"]["id"].as_str().unwrap().parse().unwrap();
        let until = self.now() + jiff::SignedDuration::from_hours(24 * 30);
        let key = admin
            .post(
                &format!("/api/accounts/{account}/keys"),
                json!({"name": name, "until": until}),
            )
            .await
            .ok();
        let secret = key["secret"].as_str().unwrap().to_owned();
        (self.anyone().with_key(&secret), account)
    }

    /// Does the rounds that are due by the clock, as a running system does; what they put in waits for
    /// [`TestApp::work`].
    pub async fn rounds(&self) {
        self.sessions.keep_up().await;
        self.program.run_rounds().await.unwrap();
    }

    /// Does one round now, due or not, and the work it puts in, until `done` says what was waited for is there or five seconds
    /// are over: for what waits on other transactions of the same server to end (the changes others are told of).
    pub async fn round_until(&self, name: &str, done: impl Fn() -> bool) {
        self.sessions.keep_up().await;
        for _ in 0..100 {
            self.program.run_round(name).await.unwrap();
            self.work().await;
            if done() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("{name} did not bring what was waited for in five seconds");
    }

    /// Does all tasks that are due, one after the other.
    pub async fn work(&self) -> usize {
        self.sessions.keep_up().await;
        on_heap(|| self.program.queue.work(&self.program.cx))
            .await
            .unwrap()
    }

    /// The mail that would have gone out since it was last asked.
    pub fn mails(&self) -> Vec<Sent> {
        let mailer: Arc<Mailer> = self.context().shared().unwrap();
        mailer.take()
    }

    /// The secret of the last link that went to an address, out of the mail that would have gone out.
    pub fn link_to(&self, address: &str) -> String {
        let mail = self.mails().into_iter().rev().find(|m| m.to == address);
        let mail = mail.unwrap_or_else(|| panic!("no mail went to {address}"));
        let link = mail.text.split_whitespace().find(|w| w.contains('#'));
        let link =
            link.unwrap_or_else(|| panic!("no link in the mail to {address}: {}", mail.text));
        link.rsplit_once('#').unwrap().1.to_owned()
    }

    /// Gives somebody a role, as the administrator: over everything, or in a place (`Some(("store", id))`).
    pub async fn grant(&self, account: &str, role: &str, place: Option<(&str, &str)>) {
        let (scope, kind, id) = match place {
            None => ("everything", None, None),
            Some((kind, id)) => ("place", Some(kind), Some(id)),
        };
        let body = json!({"account_id": account, "role": role, "scope": scope, "place_kind": kind, "place_id": id});
        self.admin().await.post("/api/grants", body).await.ok();
    }

    /// Takes a role from somebody again, wherever he holds it, as the administrator.
    pub async fn revoke(&self, account: &str, role: &str) {
        let admin = self.admin().await;
        let his = admin
            .get(&format!("/api/grants?account={account}"))
            .await
            .ok();
        let all = his["data"].as_array().into_iter().flatten();
        let these = all.filter(|one| one["role"] == role);
        for id in these.filter_map(|one| one["id"].as_str()) {
            admin.delete(&format!("/api/grants/{id}")).await.ok();
        }
    }

    /// Where the files people send are kept: a folder of the test's own.
    pub fn files(&self) -> std::path::PathBuf {
        self.made.files()
    }

    /// A database nobody has made any table in, which goes with what is given back: where a backup is put back.
    pub async fn blank(&self) -> Blank {
        let name = database_of::blank().await;
        Blank {
            owner: database_of::address(database_of::OWNS, &name),
            runs: database_of::address(database_of::RUNS, &name),
            name,
        }
    }

    /// Trips to the database this process has made so far.
    pub fn trips(&self) -> u64 {
        roka_database::trips()
    }

    /// Another system on the same database, with other settings of the deployment: what it is to start a program anew. The database
    /// stays as long as one of the two does.
    pub async fn again(&self, app: App, settings: &[(&str, &str)]) -> Self {
        let mut all = self.settings_given.clone();
        all.extend(given(settings));
        let program = program_of(app, &all, Vec::new()).await;
        let router = program.router().unwrap();
        let listening = listening(&program).await;
        Self {
            program,
            router,
            sessions: self.sessions.clone(),
            made: self.made.clone(),
            admin: OnceLock::new(),
            has_admin: self.has_admin || self.admin.get().is_some(),
            settings_given: all,
            listening,
        }
    }

    /// Waits until this instance has heard all that `other` (it may be this one) has changed so far, and forgotten what it keeps of
    /// it: what is asked here from then on is answered as it is now, and what is kept from then on stays kept.
    pub async fn hears(&self, other: &Self) {
        let mut heard = self.context().events.listen();
        // It is told behind all that is gathered: topics go in the order of their names.
        let mark = roka::core::Topic::new(format!("~{}", uuid::Uuid::new_v4()));
        let mark = std::collections::BTreeSet::from([mark]);
        other.context().events.tell(mark.clone());
        let hears = async { while !heard.recv().await.unwrap().is_about(&mark) {} };
        tokio::time::timeout(std::time::Duration::from_secs(10), hears)
            .await
            .expect("what the instance tells is not heard");
    }

    /// A query as the owner of the tables, beside the system.
    pub async fn sql<T: for<'a> tokio_postgres::types::FromSql<'a>>(
        &self,
        sql: &str,
        with: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Vec<T> {
        let db = roka_database::single(&database_of::address(database_of::OWNS, &self.made.0))
            .await
            .unwrap();
        let rows = db
            .query(sql, with)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
        rows.iter().map(|row| row.get(0)).collect()
    }

    /// A connection of its own as the owner of the tables, beside the system: for a transaction that stays open while the system
    /// works.
    pub async fn owner_connection(&self) -> tokio_postgres::Client {
        roka_database::single(&database_of::address(database_of::OWNS, &self.made.0))
            .await
            .unwrap()
    }
}

fn given(settings: &[(&str, &str)]) -> Vec<(String, String)> {
    let one = |(n, v): &(&str, &str)| ((*n).to_owned(), (*v).to_owned());
    settings.iter().map(one).collect()
}

/// Where a system keeps what it has: its database and its files.
fn places(made: &database_of::Made) -> Vec<(String, String)> {
    given(&[
        (
            "APP_DATABASE_URL",
            &database_of::address(database_of::RUNS, &made.0),
        ),
        (
            "APP_DATABASE_URL_OWNER",
            &database_of::address(database_of::OWNS, &made.0),
        ),
        ("APP_FILES", &made.files().display().to_string()),
    ])
}

fn copied(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for one in std::fs::read_dir(from).unwrap() {
        let one = one.unwrap();
        let there = to.join(one.file_name());
        if one.file_type().unwrap().is_dir() {
            copied(&one.path(), &there);
        } else {
            std::fs::copy(one.path(), there).unwrap();
        }
    }
}

/// The system on settings given as they would be in the environment, the last of a name counting, with the mail that waits to be
/// looked at.
async fn program_of(app: App, all: &[(String, String)], mails: Vec<Sent>) -> Program {
    let get = |name: &str| {
        all.iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    let read = Settings::read(&get, &app_settings(&app));
    let read = read.unwrap_or_else(|wrong| panic!("the settings of the test: {wrong}"));
    // Many tests share one database server and one disk: what those are short of is nothing the system under test is to tell anybody of.
    let app = app
        .usual(&roka::CONNECTIONS, 100)
        .usual(&roka::DISK_LEFT, 1)
        .usual(&roka::DISK_DAYS, 1);
    let program = Program::new(app.mailer(Mailer::kept(mails)), read).await;
    let program = program.unwrap_or_else(|e| panic!("the system does not go together: {e:#}"));
    let known = program.know_simulated().await;
    known.unwrap_or_else(|e| panic!("what is simulated is not written down: {e:#}"));
    program
        .check_tables()
        .await
        .unwrap_or_else(|e| panic!("the tables do not go with the system: {e:#}"));
    program
        .permissions
        .bring_up_to_date(&program.cx.write)
        .await
        .unwrap();
    program
}

/// The settings the system adds, out of the app; they are read like Roka's own.
fn app_settings(app: &App) -> Vec<roka::EnvSetting> {
    app.own_settings().to_vec()
}

/// Hears what instances tell from when it is listening: before, what is said at the start would come in the middle of a test.
async fn listening(program: &roka::Program) -> Listening {
    let mut heard = program.cx.events.listen();
    let listening = Listening(program.spawn_events());
    let begun = async {
        while heard
            .recv()
            .await
            .is_ok_and(|said| said != roka::core::Said::Anything)
        {}
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), begun)
        .await
        .expect("the database is not listened to");
    listening
}

/// What hears what other instances tell, until it is dropped.
struct Listening(Vec<tokio::task::JoinHandle<()>>);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.iter().for_each(tokio::task::JoinHandle::abort);
    }
}

/// A database of a test's own without tables: as the login that owns the tables and the one that runs the system reach it.
pub struct Blank {
    pub name: String,
    pub owner: String,
    pub runs: String,
}

impl Drop for Blank {
    fn drop(&mut self) {
        database_of::gone(self.name.clone());
    }
}
