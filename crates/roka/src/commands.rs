//! The command line of a system.

use std::{
    io::{BufRead, IsTerminal},
    sync::{Arc, OnceLock},
};

use anyhow::{Context as _, anyhow, bail, ensure};
use roka_accounts::first_administrator;
use roka_core::{Account, Action, Caller, Context, Events, Id, Reader, Scope, System};
use roka_database::{Pool, Set};
use roka_permissions::{ADMINISTRATOR, Permit};
use tokio::signal::unix::{SignalKind, signal};

use crate::{
    App, EnvSetting, Program, Settings,
    clock::Does,
    settings::{ALL, Part},
};

const HELP: &str = "what there is to do:
  serve                 answer requests and do what is due (what is done where nothing is said); SIGTERM: stop, SIGUSR1: another is there and takes over, so finish all that is under way and stop
  serve --tried         only answer: to see whether it stands, before it takes the place of another. It is not among the machines, and does nothing by itself
  prepare               make the logins and the database as the addresses say, with APP_DATABASE_URL_ADMIN
  migrate               bring the tables to what this program needs, with APP_DATABASE_URL_OWNER
  migrate --try         the same on a copy of the tables with nothing in them, and write of each file, one line of JSON each, what it would keep others waiting for
  fits                  write as JSON how this program would do with the tables as they are, which may be a later one's: what is wrong, what it cannot read, what waits
  admin <login>         make the first administrator, with the password on stdin; a login with an @ is an address
  seed <name>           fill the database of a system for trying (APP_SYSTEM=develop) by a seed of it. No name: which there are
  reset [--yes]         say what goes when a system for trying is reset and what stays, or do it: what was done in it goes, what is made up is put in anew
  database              write which system the database says it is of, and then the migrations that ran on it, one a line
  reset --stays         write the tables that stay, one a line: what a database made anew is given of the one before, and then reset --yes
  check                 read the settings, and look whether the database is as this program needs it
  check --settings      only read the settings, as at the start; no database is asked: what a new version says to them before it takes the place of the one that runs
  files try [<setting>]    do once all that is asked of the place APP_FILES names, or of that of another setting, or of the ClamAV of APP_FILES_CLAMAV, and say what to change; no database is needed
  files copy <setting>  copy all that is in the place a setting names to another, whose address is on stdin, while the system goes on; run again, it goes on where it was, and copies what came since. Nothing is taken away
  files clear <setting> [--yes]    say what is still in the place <setting>_WAS names, or take it away
  tables [<kind>]       write the tables of a kind of record, or of all, as a migration would make them: a draft to go through
  openapi               write the description of the interface (OpenAPI 3.1)
  openapi --since <released.json>    what of it was taken away, renamed or made required since that one was written: any fails
  proto                 write what can be called in gRPC (App::grpc), with the numbers the file of the project keeps
  proto <file>          write it into that file, with the numbers that stand there, and say what of it breaks a client made of the one before
  proto --since <released.proto>     what of it was taken away or is another thing since that one was written: any fails
  client                write the interface as a client in TypeScript, one file with all its types
  client roka           write only what is Roka's of it, with what sends
  client <module> <others> <roka>    write only what is that module's: the others are at <others>, their name for its `*`, Roka's at <roka>
  parts                 write what the system is made of, as JSON: operations and who may, records, settings, notices, rounds, tasks
  env                   write all settings with what they are, and new keys: the beginning of a .env
  keys rewrap           seal anew by the first key of APP_KEYS what older ones sealed
  keys renew-signing    sign from now on by another key who somebody is, for the systems people sign in to from here, and have none before known: where one got out
  audit check [--from <day>]    read all of the audit that is proved, from the beginning or a day, and say the first place that was altered; it fails where there is one
  audit restored        say that the database was put back to an earlier day: what was joined since is then not taken for lost
  watch                 how the system is: what is watched, what is wrong with it, and whether somebody is told; it fails where something is wrong
  rounds                list what is done by the clock: when each is due, and how it last went
  rounds now|pause|resume|skip <name> <who> <why>    have one done now, have it wait, let it go on, pass over the time that is due
  tasks                 list the tasks that wait for a person
  tasks retry <id> <who> <why>    try one again, from the last part of it that was done; with the name of a kind, all of it
  tasks drop <id> <who> <why>     give one up, or all of a kind
  tasks kinds           how it stands with each kind of task: due, for later, under way, failing, given up, and whether it waits
  tasks pause|resume <kind> <who> <why>    have a kind wait on all instances, let it go on
  machines [<name>=<what it begins with, as APP_DOES>]... [--without <name>...]    write as JSON how it would be with these begun and those gone: which of all are there now, what somebody altered of them, and what of it nobody would do any more
  ready [<url>]         whether the running program says it is ready: by default the one listening here (a health check)";

/// The commands every system has.
pub(crate) fn names() -> std::collections::BTreeSet<&'static str> {
    let lines = HELP.lines().skip(1);
    lines
        .filter_map(|line| line.split_whitespace().next())
        .collect()
}

/// Where the program that a command put together tells what changed. In one that serves the background tells it a moment later; a command
/// ends before that, and whoever has the pages open would go on with what was before.
#[derive(Clone, Default)]
pub(crate) struct Begun(Arc<OnceLock<(Events, Pool)>>);

impl Begun {
    pub(crate) fn with(&self, cx: &Context) {
        // A command puts one together.
        let _ = self.0.set((cx.events.clone(), cx.write.clone()));
    }

    /// What it did before it went wrong is told too.
    async fn told_after(
        &self,
        work: impl Future<Output = anyhow::Result<()>>,
    ) -> anyhow::Result<()> {
        let done = work.await;
        if let Some((events, pool)) = self.0.get()
            && let Err(error) = events.tell_gathered(pool).await
        {
            tracing::warn!(%error, "what changed is not told: whoever has the pages open sees it later");
        }
        done
    }
}

pub(crate) fn run(app: App, args: &[String]) -> anyhow::Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let works = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
    };
    app.fits_together()?;
    // What a command warns of is said as it is while it serves: on stderr.
    let _logs = match words.first() {
        None | Some(&("serve" | "help" | "--help" | "-h" | "env" | "ready")) => None,
        Some(_) => Some(roka_telemetry::start(None)?),
    };
    let begun = app.begun.clone();
    match words.as_slice() {
        ["help" | "--help" | "-h"] => {
            println!("{}", help(&app));
            Ok(())
        }
        ["env"] => {
            env(&app);
            Ok(())
        }
        [] | ["serve"] => works()?.block_on(serve(app, false)),
        ["serve", "--tried"] => works()?.block_on(serve(app, true)),
        ["prepare"] => works()?.block_on(prepare(&app)),
        ["migrate"] => works()?.block_on(migrate(&app)),
        ["migrate", "--try"] => works()?.block_on(try_migrations(&app)),
        ["fits"] => works()?.block_on(begun.told_after(fits(app))),
        ["admin", login] => works()?.block_on(begun.told_after(admin(app, login))),
        ["seed"] => {
            let names: std::collections::BTreeSet<_> = app.seeds.iter().map(|s| s.name).collect();
            names.iter().for_each(|name| println!("{name}"));
            Ok(())
        }
        ["seed", name] => works()?.block_on(begun.told_after(seed(app, name))),
        ["reset"] => works()?.block_on(begun.told_after(reset(app, false))),
        ["database"] => works()?.block_on(begun.told_after(database(app))),
        ["reset", "--yes"] => works()?.block_on(begun.told_after(reset(app, true))),
        ["reset", "--stays"] => works()?.block_on(begun.told_after(stays(app))),
        ["check"] => works()?.block_on(begun.told_after(check(app))),
        ["check", "--settings"] => works()?.block_on(check_settings(app)),
        #[cfg(feature = "files")]
        ["files", "try", rest @ ..] => works()?.block_on(try_files(rest)),
        #[cfg(feature = "files")]
        ["files", "copy", name] => works()?.block_on(begun.told_after(copy_files(app, name))),
        #[cfg(feature = "files")]
        ["files", "clear", name] => {
            works()?.block_on(begun.told_after(clear_files(app, name, false)))
        }
        #[cfg(feature = "files")]
        ["files", "clear", name, "--yes"] => {
            works()?.block_on(begun.told_after(clear_files(app, name, true)))
        }
        ["tables", rest @ ..] => works()?.block_on(begun.told_after(tables(app, rest))),
        ["openapi"] => works()?.block_on(openapi(app, None)),
        ["openapi", "--since", released] => works()?.block_on(openapi(app, Some(released))),
        #[cfg(feature = "grpc")]
        ["proto", rest @ ..] => works()?.block_on(proto(app, rest)),
        ["client", rest @ ..] => works()?.block_on(client(app, rest)),
        ["parts"] => works()?.block_on(parts(app)),
        ["keys", "rewrap"] => works()?.block_on(begun.told_after(rewrap(app))),
        #[cfg(feature = "provider")]
        ["keys", "renew-signing"] => works()?.block_on(begun.told_after(renew_signing(app))),
        ["audit", rest @ ..] => works()?.block_on(begun.told_after(audit(app, rest))),
        ["watch"] => works()?.block_on(watch(app)),
        ["rounds", rest @ ..] => works()?.block_on(begun.told_after(rounds(app, rest))),
        ["tasks", rest @ ..] => works()?.block_on(begun.told_after(tasks(app, rest))),
        ["machines", rest @ ..] => works()?.block_on(machines(app, rest)),
        ["ready"] => works()?.block_on(ready(None)),
        ["ready", url] => works()?.block_on(ready(Some(url))),
        [name, rest @ ..] if app.commands.iter().any(|c| c.name() == *name) => {
            let command = app.commands.iter().find(|c| c.name() == *name).copied();
            let command = command.context("a command of the system")?;
            let rest = rest.iter().map(|w| (*w).to_owned()).collect();
            works()?.block_on(begun.told_after((command.run)(app, rest)))
        }
        _ => bail!("{}", help(&app)),
    }
}

/// What there is to do, what the system adds with it.
fn help(app: &App) -> String {
    let own = app.commands.iter();
    let own = own.map(|c| format!("\n  {:<21} {}", c.usage, c.about));
    [HELP.to_owned()].into_iter().chain(own).collect()
}

/// Asks the running program whether it is ready, with nothing but the standard library: the image has no curl.
async fn ready(url: Option<&str>) -> anyhow::Result<()> {
    let at = match url {
        Some(url) => url.to_owned(),
        None => {
            let listens = Settings::listens();
            let (host, port) = listens.rsplit_once(':').unwrap_or(("", &listens));
            // One that listens everywhere listens here.
            let host = match host {
                "" | "0.0.0.0" | "[::]" => "127.0.0.1",
                one => one,
            };
            format!("http://{host}:{port}/readyz")
        }
    };
    let rest = at
        .strip_prefix("http://")
        .context("ready asks over http://")?;
    let (host, path) = rest.split_once('/').map_or((rest, "/"), |(h, p)| (h, p));
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let asked = async {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let mut to = tokio::net::TcpStream::connect(host).await?;
        to.write_all(format!("GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n").as_bytes())
            .await?;
        let mut said = Vec::new();
        to.read_to_end(&mut said).await?;
        Ok::<_, std::io::Error>(said)
    };
    let said = tokio::time::timeout(std::time::Duration::from_secs(2), asked)
        .await
        .map_err(|_| anyhow!("{at}: no answer within two seconds"))?
        .with_context(|| at.clone())?;
    let said = String::from_utf8_lossy(&said);
    let first = said.lines().next().unwrap_or_default().trim();
    let body = said.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    let code = serde_json::from_str::<serde_json::Value>(body).ok();
    let code = code.as_ref().and_then(|body| body["code"].as_str());
    ensure!(
        first.split_whitespace().nth(1) == Some("200") || code == Some("requests_off"),
        "{at}: {first}"
    );
    Ok(())
}

fn settings(app: &App) -> anyhow::Result<Settings> {
    Settings::from_env(&app.settings).map_err(|wrong| anyhow!("{wrong}"))
}

async fn program(app: App) -> anyhow::Result<Program> {
    Program::from_env(app).await
}

async fn machines(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let mut parts = rest.splitn(2, |word| *word == "--without");
    let begun = parts.next().unwrap_or_default().iter().map(|word| {
        let (name, does) = word
            .split_once('=')
            .with_context(|| format!("{word}: <name>=<what it begins with>"))?;
        let part = match does.trim() {
            "" => Some(Part::all()),
            said => Part::read(said),
        };
        let part = part.with_context(|| format!("{name}: APP_DOES cannot be {does:?}"))?;
        Ok((name.to_owned(), part))
    });
    let begun = begun.collect::<anyhow::Result<_>>()?;
    let gone = parts.next().unwrap_or_default();
    let gone = gone.iter().map(|name| (*name).to_owned()).collect();
    let with = program(app).await?.machines_with(&begun, &gone).await?;
    println!("{}", serde_json::to_string(&with)?);
    Ok(())
}

async fn serve(app: App, tried: bool) -> anyhow::Result<()> {
    let mut settings = settings(&app)?;
    if tried {
        settings.tried = true;
        settings.part = Part::read("requests").context("a part that answers")?;
    }
    let to = settings.otlp.as_deref().map(|at| roka_telemetry::To {
        at,
        headers: &settings.otlp_headers,
        service: app.name,
        version: app.version,
        machine: &settings.machine,
        environment: settings.environment.as_str(),
    });
    let telemetry = roka_telemetry::start(to.as_ref())?;
    roka_telemetry::tells_what_is_not_heeded();
    let done = async {
        let program = Program::of_its_own(app, settings).await?;
        let handed_over = told([SignalKind::user_defined1()]);
        program.serve_until(told_to_stop(), handed_over).await
    };
    let done = done.await;
    telemetry.stop();
    done
}

/// Until the deployment, or whoever sits at the terminal, says to stop.
async fn told_to_stop() {
    told([SignalKind::terminate(), SignalKind::interrupt()]).await;
}

/// Until one of these signals comes. Without signals there is no other way to be told.
async fn told<const N: usize>(by: [SignalKind; N]) {
    let mut all: Vec<_> = by
        .into_iter()
        .filter_map(|kind| signal(kind).ok())
        .collect();
    if all.is_empty() {
        return std::future::pending().await;
    }
    let each = all.iter_mut().map(|one| Box::pin(one.recv()));
    futures_util::future::select_all(each).await;
}

/// The migrations of a system, Roka's first.
pub(crate) fn sets(migrations: &[Set]) -> Vec<Set> {
    let mut all = vec![
        roka_core::MIGRATIONS,
        roka_web::MIGRATIONS,
        roka_accounts::MIGRATIONS,
        roka_permissions::MIGRATIONS,
        roka_tasks::MIGRATIONS,
        roka_notices::MIGRATIONS,
    ];
    #[cfg(feature = "streams")]
    all.push(roka_streams::MIGRATIONS);
    #[cfg(feature = "files")]
    all.push(roka_files::MIGRATIONS);
    #[cfg(feature = "hooks")]
    all.push(roka_hooks::MIGRATIONS);
    #[cfg(feature = "directory")]
    all.push(roka_directory::MIGRATIONS);
    #[cfg(any(feature = "assistants", feature = "provider"))]
    all.push(roka_oauth::MIGRATIONS);
    #[cfg(feature = "assistants")]
    all.push(roka_mcp::MIGRATIONS);
    all.extend(migrations);
    all
}

/// The login an address is of.
fn login_of(url: &str) -> anyhow::Result<String> {
    roka_database::login_of(url).ok_or_else(|| anyhow!("not an address of PostgreSQL with a login"))
}

async fn prepare(app: &App) -> anyhow::Result<()> {
    let s = settings(app)?;
    let admin = s
        .database_admin
        .as_deref()
        .context("APP_DATABASE_URL_ADMIN is not set")?;
    let owner = s
        .database_owner
        .as_deref()
        .context("APP_DATABASE_URL_OWNER is not set")?;
    roka_database::make(admin, (owner, None), &[(&s.database, None, false)]).await?;
    println!("the logins and the database are there");
    Ok(())
}

async fn migrate(app: &App) -> anyhow::Result<()> {
    let s = settings(app)?;
    let owner = s
        .database_owner
        .as_deref()
        .context("APP_DATABASE_URL_OWNER is not set")?;
    app.tables().migrate(owner, &s.database, s.system).await?;
    println!("the tables are as this program needs them");
    Ok(())
}

async fn try_migrations(app: &App) -> anyhow::Result<()> {
    let s = settings(app)?;
    let owner = s
        .database_owner
        .as_deref()
        .context("APP_DATABASE_URL_OWNER is not set")?;
    let tried = app.tables().tried(owner, &s.database).await?;
    for held in tried.holds {
        println!(
            "{}",
            serde_json::json!({"file": held.file, "table": held.table, "anew": held.anew, "read": held.read})
        );
    }
    for one in tried.apart {
        println!(
            "{}",
            serde_json::json!({"file": one.file, "apart": one.what})
        );
    }
    Ok(())
}

async fn fits(app: App) -> anyhow::Result<()> {
    let fits = program(app).await?.fits().await?;
    println!("{}", serde_json::to_string(&fits)?);
    Ok(())
}

/// What a system needs of its database, for a command that makes a [`Program`] of it and has the tables brought up to date too.
pub struct Tables {
    migrations: Vec<Set>,
    warm: roka_core::Kinds,
    keeps: Vec<&'static str>,
    before: Option<(&'static str, &'static str)>,
}

impl App {
    pub fn tables(&self) -> Tables {
        Tables {
            migrations: self.migrations.clone(),
            warm: self.goes_warm(),
            keeps: self.keeps(),
            before: None,
        }
    }
}

impl Tables {
    /// All migrations, Roka's first.
    pub fn sets(&self) -> Vec<Set> {
        let mut all = sets(&self.migrations);
        if let Some((of, file)) = self.before {
            for set in all.iter_mut().filter(|set| set.name == of) {
                let nth = set.files.iter().position(|one| one.name == file);
                set.files = &set.files[..nth.unwrap_or(set.files.len())];
            }
        }
        all
    }

    /// As they were before this file of a set was written: for a test of what it does to a database that is in use.
    #[must_use]
    pub fn before(mut self, set: &'static str, file: &'static str) -> Self {
        self.before = Some((set, file));
        self
    }

    /// Brings the tables to what the system needs, as the login that owns them; `runs` is the address the running program has. A new
    /// database says from then on which system it is of; one of the other is refused, and nothing of it is touched.
    pub async fn migrate(&self, owner: &str, runs: &str, system: System) -> anyhow::Result<()> {
        migrate_at(self, owner, runs, system).await
    }

    /// Migrates a copy that has the tables of a database and nothing in them, and says what each file that had not run there would keep
    /// others waiting for, and what of it the program before cannot work with. Refused where anything was ever done in it. `runs` is the database it is a copy of: how far that is, and of which
    /// system, is taken from there.
    pub async fn tried(&self, owner: &str, runs: &str) -> anyhow::Result<roka_database::Tried> {
        let db = roka_database::single(owner).await?;
        let sql = "SELECT to_regclass('roka_accounts.account') IS NOT NULL";
        if db.query_one(sql, &[]).await?.try_get(0)? {
            let sql = "SELECT EXISTS (SELECT FROM roka_accounts.account)";
            ensure!(
                !db.query_one(sql, &[]).await?.try_get::<_, bool>(0)?,
                "there are accounts in this database: migrations are tried on a copy with nothing in it"
            );
        }
        let there = roka_database::single(runs).await?;
        roka_database::ran_as_in(&there, &db).await?;
        crate::which::marked_as_in(&there, &db).await?;
        Ok(roka_database::tried(owner, &self.sets(), Some(&roka_core::Reshapes)).await?)
    }

    /// All that a database has of these once they are brought to it, as text: who keeps copies of migrated databases names them after it.
    pub fn fingerprint(&self, system: System) -> String {
        let mut all = format!("{system}\n{}\n", roka_database::KEPT);
        for set in self.sets() {
            for file in set.files {
                let (name, sql) = (&file.name, &file.sql);
                all += &format!("{} {name} {}\n{sql}", set.name, sql.len());
            }
        }
        all += &format!("{:?}\n", self.warm.warm_links());
        if system.is_develop() {
            all += crate::which::EMPTIES;
            all += &crate::reset::guarded(&self.keeps).join(" ");
        }
        all
    }
}

async fn migrate_at(needs: &Tables, owner: &str, runs: &str, system: System) -> anyhow::Result<()> {
    let (owns, runs) = (login_of(owner)?, login_of(runs)?);
    let sets = needs.sets();
    let db = roka_database::single(owner).await?;
    if owns == runs {
        crate::which::mark(&db, system, None).await?;
        roka_database::migrate_watched(owner, &sets, &[], &roka_core::Reshapes).await?;
        return needs.said(&db, system).await;
    }
    // What is made from now on is the running program's to use, but for the audit: that it only adds to.
    let quoted = format!("\"{}\"", runs.replace('"', "\"\""));
    let before = format!(
        "ALTER DEFAULT PRIVILEGES GRANT USAGE ON SCHEMAS TO {quoted};
         ALTER DEFAULT PRIVILEGES GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO {quoted};
         ALTER DEFAULT PRIVILEGES GRANT USAGE, SELECT ON SEQUENCES TO {quoted};"
    );
    crate::which::mark(&db, system, Some(&quoted)).await?;
    db.batch_execute(&before).await?;
    roka_database::migrate_watched(owner, &sets, &[&runs], &roka_core::Reshapes).await?;
    db.batch_execute(&format!(
        "REVOKE UPDATE, DELETE, TRUNCATE ON roka.audit, roka.removal, roka.audit_section FROM {quoted};
         GRANT UPDATE (sent_at, refused) ON roka.audit_section TO {quoted};
         REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON roka.warm_link FROM {quoted};
         REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON ALL TABLES IN SCHEMA roka_cold FROM {quoted}"
    ))
    .await?;
    needs.said(&db, system).await
}

impl Tables {
    /// Once the tables are there: what of them is put aside, and what nobody changes from the seat of another.
    async fn said(&self, db: &tokio_postgres::Client, system: System) -> anyhow::Result<()> {
        crate::old::say(db, &self.warm).await?;
        if system.is_develop() {
            crate::which::guard(db, &crate::reset::guarded(&self.keeps)).await?;
        }
        Ok(())
    }
}

async fn admin(app: App, login: &str) -> anyhow::Result<()> {
    let password = password_from_stdin()?;
    let program = program(app).await?;
    let made = program.first_administrator(login, &password).await?;
    println!("{login} is administrator, account {made}");
    Ok(())
}

async fn seed(app: App, name: &str) -> anyhow::Result<()> {
    let mut settings = settings(&app)?;
    // It asks for more in a moment than a person in a day, and by a clock that stands.
    settings.rate = (u32::MAX, u32::MAX);
    #[cfg(feature = "mail")]
    let app = app.mailer(roka_mail::Mailer::kept(Vec::new()));
    let program = Program::new(app, settings).await?;
    match program.seed(name).await? {
        Some(filled) => {
            println!("done");
            if let Some(password) = filled.administrator {
                println!("admin is administrator, with {password}");
            }
        }
        None => println!("the seed {name} is there already"),
    }
    Ok(())
}

async fn reset(app: App, really: bool) -> anyhow::Result<()> {
    let program = program(app).await?;
    if really {
        let done = program.reset().await?;
        println!(
            "{} records are gone, {} were put in",
            done.gone, done.put_in
        );
        return Ok(());
    }
    let seen = program.reset_seen().await?;
    println!("the database is of a system for trying ({})", seen.database);
    for one in &seen.goes {
        println!("goes   {}: {}", one.kind, one.count);
    }
    for one in &seen.stays {
        println!("stays  {one}");
    }
    println!("who is there, what he may and how the system is set stays; reset --yes does it");
    Ok(())
}

async fn database(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let db = program.cx.write.get().await?;
    println!("{}", crate::which::of(&db).await?.unwrap_or_default());
    for one in roka_database::ran(&**db).await? {
        println!("{one}");
    }
    Ok(())
}

async fn stays(app: App) -> anyhow::Result<()> {
    for table in program(app).await?.brings_along().await? {
        println!("{table}");
    }
    Ok(())
}

/// The password a command is given: the first line of what is on stdin, so that it stands neither in a list of processes nor in what
/// a shell remembers.
pub fn password_from_stdin() -> anyhow::Result<String> {
    line_from_stdin("the password")
}

fn line_from_stdin(what: &str) -> anyhow::Result<String> {
    if std::io::stdin().is_terminal() {
        eprintln!("{what}:");
    }
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .with_context(|| format!("{what} on stdin"))?;
    line.truncate(line.trim_end_matches(['\r', '\n']).len());
    Ok(line)
}

impl Program {
    /// Makes the first who can do everything, once the tables and the roles are as this program needs them; refused where there is one.
    pub async fn first_administrator(
        &self,
        login: &str,
        password: &str,
    ) -> anyhow::Result<Id<Account>> {
        self.check_tables().await?;
        let roles = self.permissions.bring_up_to_date(&self.cx.write).await;
        roles.map_err(roka_core::Error::into_anyhow)?;
        let made = first_administrator(&self.cx, login, password, |tx, account| {
            Box::pin(tx.grant(account, &ADMINISTRATOR, Scope::Everything))
        });
        made.await.map_err(roka_core::Error::into_anyhow)
    }
}

async fn check(app: App) -> anyhow::Result<()> {
    program(app).await?.check(|line| println!("{line}")).await
}

async fn check_settings(app: App) -> anyhow::Result<()> {
    let settings = settings(&app)?;
    Program::new(app, settings).await?;
    println!("ok   the settings can be read");
    Ok(())
}

#[cfg(feature = "files")]
const CLAMAV: &str = "APP_FILES_CLAMAV";

#[cfg(feature = "files")]
async fn try_files(rest: &[&str]) -> anyhow::Result<()> {
    let names = match rest {
        [] => ["APP_FILES", "APP_FILES_COLD", CLAMAV].as_slice(),
        names => names,
    };
    let site = setting_of("APP_PUBLIC_URL")?;
    let site = site.as_deref().map(|at| at.trim_end_matches('/'));
    let mut failed = Vec::new();
    for &name in names {
        let Some(at) = setting_of(name)? else {
            ensure!(rest.is_empty() && name != "APP_FILES", "{name} is not set");
            continue;
        };
        println!("{name}");
        let went = async {
            if name == CLAMAV {
                let largest = match setting_of("APP_FILES_LARGEST")? {
                    Some(said) => crate::settings::size(&said).context("APP_FILES_LARGEST")?,
                    None => 1 << 30,
                };
                let say = |line: &str| println!("{line}");
                return roka_files::prove_clamav(&at, largest, say).await;
            }
            let mut place = roka_files::Place::open(&at)?;
            if name == "APP_FILES"
                && let Some(browsers) = setting_of("APP_FILES_BROWSER")?
            {
                place
                    .reached_by_browsers_at(&browsers)
                    .context("APP_FILES_BROWSER")?;
            }
            place.prove(site, |line| println!("{line}")).await
        };
        if let Err(error) = went.await {
            failed.push(format!("{name}: {error:#}"));
        }
    }
    ensure!(failed.is_empty(), "{}", failed.join("\n"));
    Ok(())
}

#[cfg(feature = "files")]
fn setting_of(name: &str) -> anyhow::Result<Option<String>> {
    Settings::one(name).map_err(|wrong| anyhow!("{wrong}"))
}

/// The files the database has whole that are in the place this setting names, and the packs that are needed there; of a place that is no part of the files, none.
#[cfg(feature = "files")]
async fn known_in(
    db: &roka_database::Client,
    name: &str,
) -> anyhow::Result<roka_files::moving::Known> {
    let is_cold = match name {
        "APP_FILES" => false,
        "APP_FILES_COLD" => true,
        _ => return Ok(Vec::new()),
    };
    let all = roka_files::beside::kept(db).await?.into_iter();
    let here = all.filter(|one| one.cold == is_cold);
    let mut known: Vec<_> = here.map(|one| (one.id.to_string(), one.size)).collect();
    if is_cold {
        let packs = roka_core::packs::packs_kept(db, false).await?.into_iter();
        known.extend(packs.map(|one| (one.name, one.size)));
    }
    Ok(known)
}

#[cfg(feature = "files")]
async fn copy_files(app: App, name: &str) -> anyhow::Result<()> {
    let from = setting_of(name)?.with_context(|| format!("{name} is not set"))?;
    let was = setting_of(&format!("{name}_WAS"))?;
    let to = line_from_stdin("the address of the other place")?;
    let (from, to) = (
        roka_files::Place::open(&from)?,
        roka_files::Place::open(&to)?,
    );
    let was = was.as_deref().map(roka_files::Place::open_later);
    let back = was.transpose()?.map(|was| was.meets(&to));
    ensure!(
        back != Some(false),
        "{name}_WAS still names the place they came from: `files clear {name}` first"
    );
    println!("trying {}", to.called());
    to.prove(None, |line| println!("{line}")).await?;
    let db = roka_database::single(&settings(&app)?.database).await?;
    let known = known_in(&db, name).await?;
    let went = roka_files::moving::copy(&db, (&from, &to), back.is_some(), &known, |line| {
        println!("{line}");
    });
    let went = went.await?;
    for lost in went.lost.iter().take(20) {
        println!("--   {lost} is whole in neither place");
    }
    if went.lost.len() > 20 {
        println!("--   and {} more", went.lost.len() - 20);
    }
    if went.left > 0 {
        println!(
            "--   {} are not where they came from any more, and stay in {}",
            went.left,
            to.called()
        );
    }
    println!(
        "{} files, {} bytes, are whole in {}; {} of them seen to now",
        went.there,
        went.bytes,
        to.called(),
        went.now
    );
    Ok(())
}

#[cfg(feature = "files")]
async fn clear_files(app: App, name: &str, really: bool) -> anyhow::Result<()> {
    let was = format!("{name}_WAS");
    let now = setting_of(name)?.with_context(|| format!("{name} is not set"))?;
    let from = setting_of(&was)?;
    let from = from.with_context(|| format!("{was} is not set: there is nothing to clear"))?;
    let (from, now) = (
        roka_files::Place::open(&from)?,
        roka_files::Place::open(&now)?,
    );
    let db = roka_database::single(&settings(&app)?.database).await?;
    let known = known_in(&db, name).await?;
    let went = roka_files::moving::clear(&db, (&from, &now), &known, really, |line| {
        println!("{line}");
    });
    let went = went.await?;
    let place = from.called();
    if went.others > 0 {
        println!(
            "--   {} in {place} stay: they were never moved, or are not where all is now",
            went.others
        );
    }
    let (files, bytes) = (went.files, went.bytes);
    if really {
        println!("{files} files, {bytes} bytes, are gone from {place}; {was} can go now");
    } else {
        println!(
            "{files} files, {bytes} bytes, would go from {place}: files clear {name} --yes takes them away"
        );
    }
    Ok(())
}

/// Whether the places files are kept in answer, by the setting that names each.
#[cfg(feature = "files")]
pub(crate) async fn places_of_files(
    cx: &roka_core::Context,
) -> Vec<(&'static str, String, anyhow::Result<()>)> {
    let Ok(files) = cx.shared::<roka_files::Files>() else {
        return Vec::new();
    };
    let places = [
        ("APP_FILES", Some(files.place())),
        ("APP_FILES_COLD", files.cold()),
    ];
    let mut all = Vec::new();
    for (name, place) in places {
        if let Some(place) = place {
            all.push((name, place.called(), place.look().await));
        }
    }
    all
}

impl Program {
    #[cfg(feature = "sources")]
    async fn check_sources(&self, mut say: impl FnMut(&str)) -> anyhow::Result<()> {
        let Ok(sources) = self.cx.shared::<roka_sources::Sources>() else {
            return Ok(());
        };
        let within = std::time::Duration::from_secs(5);
        let all = sources.stand(&self.cx, within).await;
        let real = all.map_err(roka_core::Error::into_anyhow)?;
        for one in real.into_iter().filter(|one| !one.is_simulated) {
            let name = one.name;
            say(&match &one.version {
                Ok(version) if one.is_encrypted => {
                    format!("ok   the source {name} answers: {version}, encrypted")
                }
                Ok(version) => format!(
                    "--   the source {name} answers: {version}, and nothing on the way is encrypted"
                ),
                Err(why) => format!("--   the source {name} is away: {why}"),
            });
            for unfit in &one.unfit {
                let (table, why) = (unfit.table, &unfit.why);
                say(&format!(
                    "--   the source {name}: {table} is not as was agreed: {why}"
                ));
            }
            if one.version.is_ok() && one.unfit.is_empty() && one.tables > 0 {
                let tables = one.tables;
                say(&format!(
                    "ok   the source {name}: its tables are as was agreed: {tables}"
                ));
            }
        }
        Ok(())
    }

    /// Looks whether all is as this program needs it, as the command `check` does, and says each thing as soon as it is known: `ok` or `--`
    /// and what it is, the second for what goes on but should be seen to. An error: what it cannot go on with.
    pub async fn check(&self, mut say: impl FnMut(&str)) -> anyhow::Result<()> {
        say("ok   the settings");
        let its = crate::which::of(&**self.cx.write.get().await?).await?;
        let its = its.map_or("nothing yet", roka_core::System::as_str);
        let system = self.settings.system;
        say(&format!(
            "ok   this is the system {system}, and its database is of {its}"
        ));
        self.leads_somewhere()?;
        let routes = self.server.endpoints().len();
        let _ = self.router()?;
        say(&format!("ok   {routes} routes fit together"));
        let loose = self.check_tables().await?;
        say("ok   the tables are this program's");
        if !system.is_develop() {
            let sql = "SELECT count(*) FROM roka_accounts.account WHERE made_up";
            let db = self.cx.write.get().await?;
            let made_up: i64 = db.query_one(sql, &[]).await?.try_get(0)?;
            ensure!(
                made_up == 0,
                "{made_up} people in the real system are made up: what is made up is only for one for trying"
            );
        }
        loose.iter().for_each(|one| say(&format!("--   {one}")));
        let outside = self.cx.shared::<roka_core::outside::Outside>();
        let outside = outside.map_err(roka_core::Error::into_anyhow)?;
        let outside = outside.all(&self.cx).await;
        for one in outside.map_err(roka_core::Error::into_anyhow)? {
            say(&match one.simulated {
                None => format!("ok   {} outside is the real one", one.name),
                Some(why) if system.is_develop() => {
                    format!("ok   {} outside is simulated: {why}", one.name)
                }
                Some(why) => format!("--   {} outside is simulated: {why}", one.name),
            });
        }
        #[cfg(feature = "sources")]
        self.check_sources(&mut say).await?;
        #[cfg(feature = "files")]
        for (name, called, looked) in places_of_files(&self.cx).await {
            match looked {
                Ok(()) => say(&format!("ok   {name} answers: {called}")),
                Err(error) => say(&format!("--   {name}, {called}: {error:#}")),
            }
        }
        #[cfg(feature = "files")]
        if let Ok(files) = self.cx.shared::<roka_files::Files>() {
            for (name, place) in files.before() {
                let place = place.called();
                say(&format!(
                    "--   what was copied to where {name} says is still in {place} too: `files clear {name}` says how much, and takes it away"
                ));
            }
        }
        match self.sealed_by_older().await? {
            (0, 0) => say("ok   all that is sealed is sealed by the first key"),
            (n, blocks) => say(&format!(
                "--   {n} sealed by older keys, and what is in {blocks} blocks: keys rewrap seals them by the first"
            )),
        }
        let late = self.unattended().await?;
        if late.is_empty() {
            say("ok   nothing that is due waits for longer than it should");
        }
        for one in late {
            let minutes = (one.oldest / 60.0).round();
            say(&format!(
                "--   {}: {} due, the oldest for {minutes} minutes: {}",
                one.what, one.due, one.why
            ));
        }
        for (name, look) in &self.checks {
            let said = look(self.cx.clone()).await;
            let said = said.map_err(|e| anyhow!("{name}: {e}"))?;
            said.iter().for_each(|line| say(line));
        }
        Ok(())
    }
}

async fn rewrap(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let mut shut = 0;
    for (place, done) in program.seal_anew().await? {
        println!("{place}: {} sealed anew", done.rows);
        for id in &done.shut {
            println!("  {id}: no key there is opens it");
        }
        shut += done.shut.len();
    }
    ensure!(shut == 0, "{shut} could not be opened and are as they were");
    Ok(())
}

/// Who somebody is is signed from now on by another key, and what was signed before is known no more.
#[cfg(feature = "provider")]
async fn renew_signing(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let caller = Caller::system("command keys renew-signing");
    let action = Action::new("provider.renew_signing");
    let work = |tx| async move { roka_oauth::renew_signing(&tx).await };
    let done = program.cx.transaction(&caller, &action, work).await;
    done.map_err(roka_core::Error::into_anyhow)?;
    say("signed by a new key from now on");
    Ok(())
}

/// The tables as a migration would make them.
async fn tables(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let program = Program::described(app).await?;
    let mut names: Vec<_> = program.cx.kinds.all().map(|kind| kind.name).collect();
    names.sort_unstable();
    let asked = if rest.is_empty() { &names } else { rest };
    let mut all = Vec::new();
    for name in asked {
        let draft = program.draft_of_tables(name);
        let known = || format!("there is no kind {name}; there are {}", names.join(", "));
        all.push(draft.with_context(known)?);
    }
    say(all.join("\n").trim_end());
    Ok(())
}

async fn openapi(app: App, since: Option<&str>) -> anyhow::Result<()> {
    let program = Program::described(app).await?;
    let all = program.server.describe(program.name, program.version);
    let Some(released) = since else {
        say(&serde_json::to_string_pretty(&all)?);
        return Ok(());
    };
    let before = std::fs::read(released).with_context(|| released.to_owned())?;
    let before = serde_json::from_slice(&before).with_context(|| released.to_owned())?;
    let broken = crate::since::broken(&before, &all);
    ensure!(
        broken.is_empty(),
        "whoever was made for {released} comes to harm:\n{}",
        broken.join("\n")
    );
    println!("nothing that stands in {released} was taken away");
    Ok(())
}

#[cfg(feature = "grpc")]
async fn proto(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let program = Program::described(app).await?;
    let grpc = program
        .grpc
        .context("nothing can be called in gRPC: App::grpc")?;
    let written = |kept: Option<&str>| grpc.written(&program.server, program.name, kept);
    match rest {
        [] => say(written(None)?.proto.trim_end()),
        ["--since", released] => {
            let before = std::fs::read_to_string(released).with_context(|| released.to_string())?;
            let now = written(None)?.proto;
            let broken = roka_grpc::broken(&before, &now)?;
            ensure!(
                broken.is_empty(),
                "whoever was made for {released} comes to harm:\n{}",
                broken.join("\n")
            );
            println!("nothing that stands in {released} was taken away");
        }
        [file] => {
            let before = std::fs::read_to_string(file).with_context(|| file.to_string())?;
            let written = written(Some(&before))?;
            std::fs::write(file, &written.proto).with_context(|| file.to_string())?;
            for one in written.broken {
                println!("breaks what was made before: {one}");
            }
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

async fn client(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let program = Program::described(app).await?;
    let written = match rest {
        [] => program.client()?,
        ["roka"] => program.client_of_roka()?,
        [module, others, roka] => program.client_of(module, others, roka)?.unwrap_or_default(),
        _ => bail!("{HELP}"),
    };
    say(written.trim_end());
    Ok(())
}

async fn parts(app: App) -> anyhow::Result<()> {
    let program = Program::described(app).await?;
    say(&serde_json::to_string_pretty(&program.parts()?)?);
    Ok(())
}

async fn audit(app: App, rest: &[&str]) -> anyhow::Result<()> {
    crate::proof::command(program(app).await?, rest).await
}

async fn watch(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let caller = Caller::system("command watch");
    let db = Reader::begin(&program.cx, caller, Action::new("command.watch")).await;
    let db = db.map_err(roka_core::Error::into_anyhow)?;
    let said = crate::watch::said(&db).await;
    let (lines, wrong) = said.map_err(roka_core::Error::into_anyhow)?;
    lines.iter().for_each(|line| say(line));
    ensure!(!wrong, "something is wrong with the system");
    Ok(())
}

async fn rounds(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let program = program(app).await?;
    let (cx, all) = (&program.cx, &program.rounds);
    let fail = |e: roka_core::Error| anyhow!("{e}");
    all.known(cx).await.map_err(fail)?;
    let (does, name, who, why) = match rest {
        [] => {
            let caller = Caller::system("command rounds");
            let db = Reader::begin(cx, caller, Action::new("command.rounds")).await;
            for one in all.seen(&db.map_err(fail)?).await.map_err(fail)? {
                say(&one.to_string());
            }
            return Ok(());
        }
        ["now", name, who, why] => (Does::Now, name, who, why),
        ["pause", name, who, why] => (Does::Pause, name, who, why),
        ["resume", name, who, why] => (Does::Resume, name, who, why),
        ["skip", name, who, why] => (Does::Skip, name, who, why),
        _ => bail!("{HELP}"),
    };
    let (caller, said) = (
        Caller::system(format!("{who}: {why}")),
        format!("{who}: {why}"),
    );
    let action = Action::new(format!("rounds.{}", rest[0]));
    let work = |tx| {
        let said = said.clone();
        async move { all.change(&tx, name, does, &said).await }
    };
    cx.transaction(&caller, &action, work).await.map_err(fail)?;
    println!("{} done: {name}", rest[0]);
    Ok(())
}

async fn tasks(app: App, rest: &[&str]) -> anyhow::Result<()> {
    let program = program(app).await?;
    let (cx, queue) = (&program.cx, &program.queue);
    let fail = |e: roka_core::Error| anyhow!("{e}");
    match rest {
        [] => {
            let caller = Caller::system("command tasks");
            let db = Reader::begin(cx, caller, Action::new("command.tasks")).await;
            let all = queue.stopped(&db.map_err(fail)?).await.map_err(fail)?;
            if all.is_empty() {
                println!("nothing waits for a person");
            }
            for mut one in all {
                roka_core::hide(&mut one.input);
                println!(
                    "{}  {}  since {}\n  {}\n  {}",
                    one.id, one.name, one.at, one.input, one.failed
                );
            }
            Ok(())
        }
        [what @ ("retry" | "drop"), which, who, why] => {
            let again = *what == "retry";
            let many = cx
                .transaction(
                    &Caller::system(format!("{who}: {why}")),
                    &Action::new(format!("tasks.{what}")),
                    |tx| async move {
                        match which.parse() {
                            Ok(id) => queue.resolve(&tx, id, again, why).await.map(i64::from),
                            Err(_) => queue.resolve_all(&tx, which, again, why).await,
                        }
                    },
                )
                .await
                .map_err(fail)?;
            ensure!(many > 0, "no task {which} waits for a person");
            println!("{what} done: {which}, {many}");
            Ok(())
        }
        ["kinds"] => {
            let caller = Caller::system("command tasks");
            let db = Reader::begin(cx, caller, Action::new("command.tasks")).await;
            for one in queue.stand(&db.map_err(fail)?).await.map_err(fail)? {
                println!(
                    "{}  due {}, later {}, under way {}, failing {}, given up {}",
                    one.name, one.due, one.later, one.doing, one.failing, one.stopped
                );
                if let (Some(at), Some(why)) = (one.paused_at, one.paused_why) {
                    println!("  waits since {at}: {why}");
                }
            }
            Ok(())
        }
        [what @ ("pause" | "resume"), name, who, why] => {
            let (caller, action) = (
                Caller::system(format!("{who}: {why}")),
                Action::new(format!("tasks.{what}")),
            );
            let why = format!("{who}: {why}");
            let work = |tx| {
                let why = why.clone();
                async move {
                    if *what == "pause" {
                        queue.pause(&tx, name, &why).await
                    } else {
                        queue.resume(&tx, name, &why).await
                    }
                }
            };
            cx.transaction(&caller, &action, work).await.map_err(fail)?;
            println!("{what} done: {name}");
            Ok(())
        }
        _ => bail!("{HELP}"),
    }
}

fn env(app: &App) {
    use std::fmt::Write as _;
    let mut out = String::new();
    let keys = format!("k1:{}", hex::encode(rand::random::<[u8; 32]>()));
    let name = app.name;
    let _ = writeln!(
        out,
        "# The settings of {name}: in the environment, and in development also in a .env in the folder it runs in. Each may stand in a \
         file instead, which <NAME>_FILE says."
    );
    for EnvSetting {
        name: setting,
        about,
        required,
        secret,
    } in ALL.iter().chain(&app.settings)
    {
        let secret = if *secret { "\n# secret" } else { "" };
        let value = match *setting {
            "APP_ENVIRONMENT" => "development".to_owned(),
            "APP_KEYS" => keys.clone(),
            "APP_FILES" => "files".to_owned(),
            "APP_DATABASE_URL" => format!("postgres://{name}:change-me@127.0.0.1:5432/{name}"),
            _ => String::new(),
        };
        let set = if *required { "" } else { "# " };
        let _ = writeln!(out, "\n# {about}{secret}\n{set}{setting}={value}");
    }
    say(&out);
}

/// Writes it out; one who reads only the beginning of it (`| head`) is no failure.
fn say(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out
        .write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"));
}
