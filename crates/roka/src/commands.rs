//! The command line of a system.

use std::io::{BufRead, IsTerminal};

use anyhow::{Context as _, anyhow, bail, ensure};
use roka_accounts::first_administrator;
use roka_core::{Action, Caller, Migrations, Reader, Scope};
use roka_database::Set;
use roka_permissions::{ADMINISTRATOR, Permit};
use tokio::signal::unix::{SignalKind, signal};

use crate::{App, EnvSetting, Program, Settings, settings::ALL};

const HELP: &str = "what there is to do:
  serve                 answer requests and do what is due (what is done where nothing is said)
  prepare               make the logins and the database as the addresses say, with APP_DATABASE_URL_ADMIN
  migrate               bring the tables to what this program needs, with APP_DATABASE_URL_OWNER
  admin <login>         make the first administrator, with the password on stdin; a login with an @ is an address
  check                 read the settings, and look whether the database is as this program needs it
  openapi               write the description of the interface (OpenAPI 3.1)
  parts                 write what the system is made of, as JSON: operations and who may, records, settings, notices, rounds, tasks
  env                   write all settings with what they are, and new keys: the beginning of a .env
  keys rewrap           seal anew by the first key of APP_KEYS what older ones sealed
  tasks                 list the tasks that wait for a person
  tasks retry <id> <who> <why>    try one again, from the last part of it that was done; with the name of a kind, all of it
  tasks drop <id> <who> <why>     give one up, or all of a kind
  ready [<url>]         whether the running program says it is ready: by default the one listening here (a health check)";

pub(crate) fn run(app: App, args: &[String]) -> anyhow::Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let works = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
    };
    match words.as_slice() {
        ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        ["env"] => {
            env(&app);
            Ok(())
        }
        [] | ["serve"] => works()?.block_on(serve(app)),
        ["prepare"] => works()?.block_on(prepare(&app)),
        ["migrate"] => works()?.block_on(migrate(&app)),
        ["admin", login] => works()?.block_on(admin(app, login)),
        ["check"] => works()?.block_on(check(app)),
        ["openapi"] => works()?.block_on(openapi(app)),
        ["parts"] => works()?.block_on(parts(app)),
        ["keys", "rewrap"] => works()?.block_on(rewrap(app)),
        ["tasks", rest @ ..] => works()?.block_on(tasks(app, rest)),
        ["ready"] => works()?.block_on(ready(None)),
        ["ready", url] => works()?.block_on(ready(Some(url))),
        [name, rest @ ..] if app.commands.iter().any(|c| c.name() == *name) => {
            let command = app.commands.iter().find(|c| c.name() == *name).copied();
            let command = command.context("a command of the system")?;
            let rest = rest.iter().map(|w| (*w).to_owned()).collect();
            works()?.block_on((command.run)(app, rest))
        }
        _ => {
            let mut all = HELP.to_owned();
            for command in &app.commands {
                all.push_str(&format!("\n  {:<21} {}", command.usage, command.about));
            }
            bail!("{all}")
        }
    }
}

/// Asks the running program whether it is ready, with nothing but the standard library: the image has no curl.
async fn ready(url: Option<&str>) -> anyhow::Result<()> {
    let at = match url {
        Some(url) => url.to_owned(),
        None => {
            let listen = std::env::var("APP_LISTEN").unwrap_or_else(|_| ":8080".to_owned());
            let port = listen
                .rsplit_once(':')
                .map_or(listen.as_str(), |(_, p)| p)
                .to_owned();
            format!("http://127.0.0.1:{port}/readyz")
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
    let first = said.split(|b| *b == b'\n').next().unwrap_or_default();
    ensure!(
        String::from_utf8_lossy(first).split_whitespace().nth(1) == Some("200"),
        "{at}: {}",
        String::from_utf8_lossy(first).trim()
    );
    Ok(())
}

fn settings(app: &App) -> anyhow::Result<Settings> {
    Settings::from_env(&app.settings).map_err(|wrong| anyhow!("{wrong}"))
}

async fn program(app: App) -> anyhow::Result<Program> {
    Program::from_env(app).await
}

async fn serve(app: App) -> anyhow::Result<()> {
    let settings = settings(&app)?;
    let (name, version) = (app.name, app.version);
    let telemetry = roka_telemetry::start(settings.otlp.as_deref(), name, version)?;
    let done = async { program(app).await?.serve(told_to_stop()).await }.await;
    telemetry.stop();
    done
}

/// Until the deployment, or whoever sits at the terminal, says to stop.
async fn told_to_stop() {
    let (Ok(mut term), Ok(mut interrupt)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        // Without signals there is no other way to be told.
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = interrupt.recv() => {}
    }
}

/// The migrations of a system, Roka's first.
pub(crate) fn sets(migrations: &[Migrations]) -> Vec<Set> {
    all_of(migrations).iter().map(|m| m.set).collect()
}

/// The files of migrations that were added since the program was built, which it would go without.
pub(crate) fn missed(migrations: &[Migrations]) -> Vec<String> {
    let all = all_of(migrations);
    all.iter().flat_map(Migrations::missed).collect()
}

fn all_of(migrations: &[Migrations]) -> Vec<Migrations> {
    let mut all = vec![
        roka_core::MIGRATIONS,
        roka_accounts::MIGRATIONS,
        roka_permissions::MIGRATIONS,
        roka_tasks::MIGRATIONS,
        roka_notices::MIGRATIONS,
    ];
    #[cfg(feature = "streams")]
    all.push(roka_streams::MIGRATIONS);
    #[cfg(feature = "files")]
    all.push(roka_files::MIGRATIONS);
    #[cfg(feature = "mail")]
    all.push(roka_mail::MIGRATIONS);
    #[cfg(feature = "hooks")]
    all.push(roka_hooks::MIGRATIONS);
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
    migrate_at(app, owner, &s.database).await?;
    println!("the tables are as this program needs them");
    Ok(())
}

/// Brings the tables to what the system needs, as the login that owns them; `runs` is the address the running program has.
pub async fn migrate_at(app: &App, owner: &str, runs: &str) -> anyhow::Result<()> {
    let (owns, runs) = (login_of(owner)?, login_of(runs)?);
    let missed = missed(&app.migrations);
    ensure!(
        missed.is_empty(),
        "migrations that cargo has not seen yet: {}; change a file of the crate and build again",
        missed.join(", ")
    );
    let sets = app.sets();
    if owns == runs {
        roka_database::migrate(owner, &sets, &[]).await?;
        return Ok(());
    }
    let db = roka_database::single(owner).await?;
    // What is made from now on is the running program's to use, but for the audit: that it only adds to.
    let quoted = format!("\"{}\"", runs.replace('"', "\"\""));
    let before = format!(
        "ALTER DEFAULT PRIVILEGES GRANT USAGE ON SCHEMAS TO {quoted};
         ALTER DEFAULT PRIVILEGES GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO {quoted};
         ALTER DEFAULT PRIVILEGES GRANT USAGE, SELECT ON SEQUENCES TO {quoted};"
    );
    db.batch_execute(&before).await?;
    roka_database::migrate(owner, &sets, &[&runs]).await?;
    db.batch_execute(&format!(
        "REVOKE UPDATE, DELETE, TRUNCATE ON roka.audit, roka.removal FROM {quoted}"
    ))
    .await?;
    Ok(())
}

async fn admin(app: App, login: &str) -> anyhow::Result<()> {
    if std::io::stdin().is_terminal() {
        eprintln!("the password:");
    }
    let mut password = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut password)
        .context("the password on stdin")?;
    let password = password.trim_end_matches(['\r', '\n']);
    let program = program(app).await?;
    program.check_tables().await?;
    program
        .permissions
        .bring_up_to_date(&program.cx.write)
        .await
        .map_err(roka_core::Error::into_anyhow)?;
    let made = first_administrator(&program.cx, login, password, |tx, account| {
        Box::pin(tx.grant(account, &ADMINISTRATOR, Scope::Everything))
    })
    .await
    .map_err(|e| anyhow!("{e}"))?;
    println!("{login} is administrator, account {made}");
    Ok(())
}

async fn check(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    println!("ok   the settings");
    println!(
        "ok   {} routes fit together",
        program.server.endpoints().len()
    );
    program.check_tables().await?;
    println!("ok   the tables are this program's");
    let mut older = 0;
    for place in program.cx.keys.places() {
        older += crate::sealed_by_older(&program.cx, &place).await?;
    }
    match older {
        0 => println!("ok   all that is sealed is sealed by the first key"),
        n => println!("--   {n} sealed by older keys: keys rewrap seals them by the first"),
    }
    match program.unattended().await?.as_slice() {
        [] => println!("ok   nothing that is due waits for longer than it should"),
        late => late.iter().for_each(|one| {
            let minutes = (one.oldest / 60.0).round();
            println!(
                "--   {}: {} due, the oldest for {minutes} minutes: {}",
                one.what, one.due, one.why
            );
        }),
    }
    for (name, look) in program.checks.clone() {
        let said = look(program.cx.clone())
            .await
            .map_err(|e| anyhow!("{name}: {e}"))?;
        said.iter().for_each(|line| println!("{line}"));
    }
    Ok(())
}

async fn rewrap(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let mut shut = 0;
    for place in program.cx.keys.places() {
        let done = crate::rewrap(&program.cx, &place).await?;
        println!("{place}: {} sealed anew", done.rows);
        for id in &done.shut {
            println!("  {id}: no key there is opens it");
        }
        shut += done.shut.len();
    }
    ensure!(shut == 0, "{shut} could not be opened and are as they were");
    Ok(())
}

async fn openapi(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    let all = program.server.describe(program.name, program.version);
    say(&serde_json::to_string_pretty(&all)?);
    Ok(())
}

async fn parts(app: App) -> anyhow::Result<()> {
    let program = program(app).await?;
    say(&serde_json::to_string_pretty(&program.parts()?)?);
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
            for one in all {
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
        "# The settings of {name}: in the environment, and in development also in a .env beside the program."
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
