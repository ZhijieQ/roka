use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, ensure};
use futures_util::FutureExt as _;
use roka_accounts::Accounts;
use roka_core::{CHANNEL, Context, Events, Needs, Parts, Round, Said, TaskDue, Topic, WOKEN};
use roka_database::Set;
use roka_permissions::Permissions;
use roka_tasks::{Late, Queue};
use roka_web::{Brought, Module, Server};
use tokio::{net::TcpListener, sync::watch};

use crate::{
    App, Settings,
    client::File,
    gathered::Gathered,
    identify::Identifier,
    indexes::Wanted,
    late::Lates,
    machines::{Machine, doors, while_it_does},
    rounds::Rounds,
};

/// A system, put together and ready to run: what `serve` runs, and what a test drives.
pub struct Program {
    pub name: &'static str,
    pub version: &'static str,
    pub cx: Context,
    pub server: Arc<Server>,
    pub queue: Arc<Queue>,
    pub accounts: Arc<Accounts>,
    pub permissions: Arc<Permissions>,
    pub settings: Settings,
    pub(crate) migrations: Vec<Set>,
    /// What its lists need an index for.
    indexes: Vec<Wanted>,
    pub(crate) rounds: Arc<Rounds>,
    /// What the modules say of how they stand, for `check`.
    pub(crate) checks: Vec<(&'static str, roka_web::Check)>,
    /// What can be seen at a glance, and by whom.
    pub(crate) glances: Vec<(&'static str, roka_core::Access)>,
    pub(crate) seeds: Vec<crate::seed::Seed>,
    #[cfg(feature = "grpc")]
    pub(crate) grpc: Option<roka_grpc::Grpc>,
    machine: Arc<Machine>,
    #[cfg(feature = "programs")]
    beside: Arc<Vec<crate::beside::Beside>>,
    #[cfg(feature = "programs")]
    there: Arc<crate::beside::There>,
}

/// Those who vouch for people here by the settings alone.
fn by_oidc(settings: &Settings) -> anyhow::Result<Vec<roka_accounts::Elsewhere>> {
    #[cfg(feature = "oidc")]
    return settings
        .logins
        .iter()
        .map(|one| {
            let by = roka_accounts::Oidc::new(roka_accounts::OidcSettings {
                issuer: one.issuer.clone(),
                client: one.client.clone(),
                secret: one.secret.clone(),
                login: one.claim.clone(),
            })
            .with_context(|| format!("the login {}", one.name))?;
            Ok(roka_accounts::Elsewhere {
                name: one.name.clone(),
                title: one.title.clone(),
                trusts_address: one.trusts_address,
                newcomers: one.newcomers,
                by: Arc::new(by),
            })
        })
        .collect();
    #[cfg(not(feature = "oidc"))]
    {
        let _ = settings;
        Ok(Vec::new())
    }
}

/// The ways notices go out by beside the inbox.
fn ways_out(
    settings: &Settings,
    channels: Vec<Arc<dyn roka_notices::Channel>>,
    defaults: &roka_notices::Defaults,
) -> anyhow::Result<roka_notices::Channels> {
    let mut out = roka_notices::Channels {
        at: settings.public_url.clone(),
        ..Default::default()
    };
    #[cfg(feature = "mail")]
    out.ways
        .insert("mail", Arc::new(crate::letters::MailChannel));
    for channel in channels {
        let name = channel.name();
        ensure!(
            out.ways.insert(name, channel).is_none(),
            "two ways out of notices are called {name}"
        );
    }
    for (kind, ways) in &defaults.ways {
        if let Some(way) = ways.iter().find(|way| !out.ways.contains_key(**way)) {
            anyhow::bail!("notices of {kind} go by {way} by default, and there is no such way out");
        }
    }
    Ok(out)
}

/// What the program says to people, in each language there is.
fn words_of(
    name: &'static str,
    settings: &Settings,
    language: &str,
    texts: Vec<&'static str>,
) -> anyhow::Result<roka_words::Words> {
    let spoken = settings.language.as_deref().unwrap_or(language);
    let mut words = roka_words::Words::new(spoken);
    for texts in texts {
        words.read(texts).map_err(|wrong| anyhow::anyhow!(wrong))?;
    }
    words.named(name);
    if let Some(fault) = words.faults().first() {
        anyhow::bail!("the text {fault}");
    }
    ensure!(
        words.knows(spoken),
        "APP_LANGUAGE is {spoken}, and the system has no words in it: {}",
        words.languages().join(", ")
    );
    Ok(words)
}

/// The sorts of notices that have a text in one language of the system and not in another: some would be told in a language they do not
/// read. One without any text is of words as they are, or is told when it is sent.
fn wordless(notices: &roka_notices::Kinds, words: &roka_words::Words) -> Vec<String> {
    let known = notices.0.iter().filter(|key| words.knows_key(key));
    let lacking = known.map(|key| (key, words.lacking(key)));
    let lacking = lacking.filter(|(_, lacks)| !lacks.is_empty());
    lacking
        .map(|(key, lacks)| {
            let lacks = lacks.join(", ");
            format!("notices of {key} have a text in one language and none in {lacks}: App::words")
        })
        .collect()
}

/// Who may sign in, and how: as the settings say, and what the system adds to them.
async fn accounts_of(
    settings: &Settings,
    name: String,
    deliver: Option<Arc<dyn roka_accounts::Deliver>>,
    logins: Vec<crate::app::LoginOf>,
    by_text: Option<Arc<dyn roka_notices::Channel>>,
) -> anyhow::Result<Accounts> {
    #[cfg(feature = "mail")]
    let deliver = deliver.or_else(|| Some(Arc::new(crate::letters::ByMail)));
    let accounts = Accounts::new(
        roka_accounts::Settings {
            name,
            registration: settings.registration,
            public_url: settings.public_url.clone(),
            session_idle: settings.session_idle,
            session_longest: settings.session_longest,
            second_factor: settings.second_factor,
            passkeys: settings.passkeys,
            mail_sign_in: settings.mail_sign_in,
            own_keys: settings.own_keys,
        },
        deliver,
    )
    .await
    .map_err(roka_core::Error::into_anyhow)?;
    let mut elsewhere = by_oidc(settings)?;
    for one in logins {
        elsewhere.extend(one(settings)?);
    }
    let accounts = accounts.with_elsewhere(elsewhere)?;
    let Some(reach) = settings.texts.clone() else {
        return Ok(accounts);
    };
    let by = by_text.context(
        "APP_TEXT_SIGN_IN is set, and the system has no channel that sends texts to a number: App::channel",
    )?;
    Ok(accounts.with_texts(reach, Arc::new(ByText(by))))
}

/// The codes people sign in by go out as the notices of this channel do.
struct ByText(Arc<dyn roka_notices::Channel>);

impl roka_accounts::Texts for ByText {
    fn text(
        &self,
        tx: &roka_core::Tx,
        number: &str,
        words: &roka_core::Secret,
    ) -> roka_core::Result<()> {
        self.0.text(tx, number, words)
    }
}

/// What a program finds in tables that may be a later one's.
#[derive(Debug, Default, serde::Serialize)]
pub struct Fits {
    /// It cannot work with them.
    pub wrong: Vec<String>,
    /// It fails with rows of these sorts, which they let in.
    pub loose: Vec<String>,
    /// And of these there are some.
    pub unread: Vec<String>,
    /// What is there to be done and this program does not know: it waits for one that does.
    pub waits: Vec<String>,
}

/// How long what is under way may take to finish as the program stops.
const LAST: Duration = Duration::from_secs(20);
#[cfg(feature = "programs")]
const LAST_OF_PROGRAMS: Duration = Duration::from_secs(15);
impl Program {
    /// Puts it together, with the settings of the environment.
    pub async fn from_env(app: App) -> anyhow::Result<Self> {
        let settings =
            Settings::from_env(&app.settings).map_err(|wrong| anyhow::anyhow!("{wrong}"))?;
        Self::of_its_own(app, settings).await
    }

    pub(crate) async fn of_its_own(app: App, settings: Settings) -> anyhow::Result<Self> {
        let program = Self::new(app, settings).await?;
        program.is_its_own().await?;
        Ok(program)
    }

    /// Refuses a database of the other system: a program for trying one that is real, and the real one that of one for trying.
    async fn is_its_own(&self) -> anyhow::Result<()> {
        let db = self.cx.write.get().await?;
        crate::which::fits(&db, self.settings.system)
            .await
            .map(drop)
    }

    /// Puts it together only to be described: with settings that say nothing, and a database that nobody asks.
    #[cfg_attr(
        not(feature = "streams"),
        allow(unused_mut, reason = "only what tells others is put in")
    )]
    pub async fn described(mut app: App) -> anyhow::Result<Self> {
        #[cfg(feature = "streams")]
        app.streams.get_or_insert_default();
        let settings =
            Settings::unset(&app.settings).map_err(|wrong| anyhow::anyhow!("{wrong}"))?;
        Self::new(app, settings).await
    }

    /// The interface as a client in TypeScript, one file with all its types: what the command `client` writes.
    pub fn client(&self) -> anyhow::Result<String> {
        Ok(self.client_as(File::Whole)?.unwrap_or_default())
    }

    /// That part of the client which is Roka's, with what sends: beside it each module has one of its own ([`Program::client_of`]).
    pub fn client_of_roka(&self) -> anyhow::Result<String> {
        Ok(self.client_as(File::Roka)?.unwrap_or_default())
    }

    /// That part of the client which is this module's; none where it brings no address, no type of one, no setting and nothing seen at a
    /// glance. It takes the others from `others`, with the name of the module for its `*` (`@app/*/api`), and Roka's from `roka`.
    pub fn client_of(
        &self,
        module: &str,
        others: &str,
        roka: &str,
    ) -> anyhow::Result<Option<String>> {
        ensure!(
            self.server.own().contains(&module),
            "there is no module called {module}: {}",
            self.server.own().join(", ")
        );
        self.client_as(File::Of {
            module,
            others,
            roka,
        })
    }

    fn client_as(&self, file: File<'_>) -> anyhow::Result<Option<String>> {
        crate::client::typescript(
            &self.server.describe(self.name, self.version),
            &self.settings_there()?,
            self.server.own(),
            file,
        )
    }

    /// Puts it together. Where the routes, the roles or the tasks do not fit, all of that is told.
    pub async fn new(app: App, settings: Settings) -> anyhow::Result<Self> {
        app.fits_together()?;
        let keeps = app.keeps();
        let own: Vec<_> = app.modules.iter().map(|one| one.brought().name).collect();
        let App {
            name,
            version,
            migrations,
            mut modules,
            mut shared,
            made,
            deliver,
            channels,
            mut notice_defaults,
            troubles,
            usual,
            proved,
            partners,
            outside,
            #[cfg(feature = "programs")]
            beside,
            simulates,
            #[cfg(feature = "sources")]
            sources,
            logins,
            words: texts,
            language,
            seeds,
            prepared,
            begun,
            #[cfg(feature = "mail")]
            mailer,
            #[cfg(feature = "hooks")]
            inbound,
            #[cfg(feature = "directory")]
            directories,
            #[cfg(feature = "streams")]
            ears,
            #[cfg(feature = "graphql")]
            graphql,
            #[cfg(feature = "grpc")]
            grpc,
            interface,
            #[cfg(feature = "streams")]
                streams: kept,
            #[cfg(feature = "files")]
                files: takes,
            ..
        } = app;
        let write = roka_database::open(&settings.database, settings.connections)?;
        let reports = match &settings.database_reports {
            Some(url) => Some((
                roka_database::open_copy(url, settings.connections)?,
                settings.reports_wait.unsigned_abs(),
            )),
            None => None,
        };
        #[cfg_attr(
            not(feature = "files"),
            allow(unused_mut, reason = "only files are sent past the program")
        )]
        let mut pages_send_to = Vec::new();
        #[cfg(feature = "files")]
        {
            let mut files = roka_files::Files::open(&settings.files)?;
            if let Some(cold) = &settings.files_cold {
                files.set_cold(cold)?;
            }
            files.set_was(
                settings.files_was.as_deref(),
                settings.files_cold_was.as_deref(),
            )?;
            if let Some(at) = &settings.files_browser {
                files.set_browser(at).context("APP_FILES_BROWSER")?;
            }
            if let Some(at) = &settings.files_clamav {
                files.set_clamd(at).context("APP_FILES_CLAMAV")?;
            }
            for module in &modules {
                files.add(&module.brought().files);
            }
            if let Some(set) = takes {
                set(&mut files);
            }
            files.largest = settings.files_largest.unwrap_or(files.largest);
            files.loose = settings.files_loose.unwrap_or(files.loose);
            if let Some(wrong) = files.unfit() {
                anyhow::bail!(wrong);
            }
            shared.add(Arc::new(files.most()));
            let browsers = files.place().put_to_by_browsers();
            pages_send_to.extend(browsers.map(str::to_owned));
            let files = Arc::new(files);
            if let Some(packs) = roka_files::packs::outside(&files) {
                shared.add(Arc::new(packs));
            }
            let scans = files.scans();
            shared.add(files);
            modules.push(roka_files::module(scans));
        }
        #[cfg(feature = "hooks")]
        {
            shared.add(Arc::new(
                roka_hooks::Sources::of(inbound).map_err(|wrong| anyhow::anyhow!(wrong))?,
            ));
            modules.push(roka_hooks::module());
        }
        #[cfg(feature = "directory")]
        {
            let all = roka_directory::Directories::of(directories);
            shared.add(Arc::new(all.map_err(|wrong| anyhow::anyhow!(wrong))?));
            modules.push(roka_directory::module(&settings.public_url));
        }
        // The door for assistants is there only where a route is given to them.
        #[cfg(feature = "assistants")]
        let for_assistants = modules.iter().any(|m| {
            let mut routes = m.brought().routes.iter();
            routes.any(roka_web::Route::is_for_assistants)
        });
        #[cfg(all(feature = "provider", not(feature = "assistants")))]
        let for_assistants = false;
        #[cfg(feature = "assistants")]
        if for_assistants {
            modules.push(roka_mcp::module(&settings.public_url));
        }
        #[cfg(any(feature = "assistants", feature = "provider"))]
        match (for_assistants, cfg!(feature = "provider")) {
            (true, true) => modules.extend(roka_oauth::modules(roka_oauth::Serves::Both)),
            (true, false) => modules.extend(roka_oauth::modules(roka_oauth::Serves::Assistants)),
            (false, true) => modules.extend(roka_oauth::modules(roka_oauth::Serves::Systems)),
            (false, false) => {}
        }
        shared.add(Arc::new(roka_web::Served::default()));
        let by_text = channels.iter().find(|channel| channel.texts()).cloned();
        #[cfg(feature = "mail")]
        let has_mail = mailer.is_some() || settings.mail.is_some();
        #[cfg(not(feature = "mail"))]
        let has_mail = false;
        if has_mail {
            crate::watch::by_mail(&mut notice_defaults);
        }
        shared.add(Arc::new(ways_out(&settings, channels, &notice_defaults)?));
        modules.extend([
            roka_accounts::module(),
            crate::adjust::module(),
            crate::old::module(),
            crate::bin::module(),
            crate::watch::module(),
            crate::work_days::module(),
            roka_notices::module(),
            roka_permissions::module(),
            crate::known::module(),
            crate::present::module(),
            crate::looked_up::module(),
            crate::given_up::module(),
            crate::clock::module(),
            crate::machines::module(),
            crate::work::module(),
            crate::which::module(settings.system),
            crate::outside::module(settings.system),
        ]);
        if settings.system.is_develop() {
            modules.push(crate::seats::module());
        }
        let anybody = (settings.environment != crate::Environment::Production)
            .then_some(roka_core::Access::Public);
        let told = anybody.or(interface);
        modules.extend(told.map(crate::described::module));
        #[cfg(feature = "graphql")]
        let graphql = graphql.map(|how| {
            let (module, answers) = roka_graphql::module(how, told);
            modules.push(module);
            answers
        });
        #[cfg(feature = "grpc")]
        if let (Some(grpc), Some(told)) = (&grpc, told) {
            modules.push(grpc.module(told));
        }
        let mut modules: Vec<Brought> = modules.into_iter().map(Module::brings).collect();
        if !settings.system.is_develop() {
            // A role to try with is none where nothing is tried.
            for module in &mut modules {
                module.roles.retain(|role| {
                    let tries = |one: &&roka_core::Permission| {
                        [crate::seats::TRY_OUT.name, crate::reset::RESET.name].contains(&one.name)
                    };
                    !role.permissions.iter().any(|one| tries(&one))
                });
            }
        }
        let theirs = modules.iter().filter(|one| own.contains(&one.name));
        let of_system = theirs
            .flat_map(|one| one.rounds.iter().map(|round| (round.name, one.name)))
            .collect();
        let Gathered {
            places,
            kinds,
            indexes,
            glances,
            settings: settings_known,
            checks,
            lookouts,
            personal,
            meetings,
            zone_by,
            seats_by,
            clocks,
            queue,
            deadlines,
            permissions,
            roles,
            shareable,
            mut rounds,
            notices,
            reminders,
            topics,
        } = Gathered::of(&mut modules, &notice_defaults, &usual)?;
        let glanced: Vec<_> = glances.iter().map(|g| (g.name(), g.access())).collect();
        // The address is there only where there is something to be seen at a glance.
        if !glances.is_empty() {
            modules.push(roka_web::glances(glances, settings.connections).brings());
        }
        let (places, queue) = (Arc::new(places), Arc::new(queue));
        shared.add(Arc::new(meetings));
        shared.add(Arc::new(notice_defaults));
        let notices = Arc::new(notices);
        shared.add(Arc::new(topics));
        shared.add(notices.clone());
        let reminders = Arc::new(reminders);
        shared.add(reminders.clone());
        shared.add(queue.clone());
        #[cfg(feature = "programs")]
        let machine = {
            let wrong: Vec<String> = beside.iter().filter_map(|one| one.wrong()).collect();
            ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
            let mut names = BTreeSet::new();
            let twice = beside.iter().find(|one| !names.insert(one.name));
            if let Some(twice) = twice {
                anyhow::bail!("the program {} beside this one is there twice", twice.name);
            }
            let known = beside.iter().map(crate::beside::Beside::known);
            let installed = |name: &str| {
                let of = beside.iter().find(|one| one.name == name);
                of.is_some_and(|of| settings.get(&of.at).is_some())
            };
            let memory = settings.beside_memory;
            Machine::new(
                settings.machine.clone(),
                version,
                &settings.part,
                known.collect(),
                queue.clone(),
                memory,
                installed,
            )?
        };
        #[cfg(not(feature = "programs"))]
        let machine = Machine::new(
            settings.machine.clone(),
            version,
            &settings.part,
            Vec::new(),
            queue.clone(),
            None,
            |_| false,
        )?;
        let machine = Arc::new(machine);
        shared.add(machine.clone());
        #[cfg(feature = "programs")]
        let there = Arc::new(crate::beside::There::default());
        #[cfg(feature = "programs")]
        shared.add(there.clone());
        let deadlines = Arc::new(deadlines);
        shared.add(deadlines.clone());
        shared.add(Arc::new(roka_core::Owing(Box::new(roka_tasks::DueFirst(
            deadlines,
        )))));
        let known = settings_known.iter().map(|s| s.setting.name());
        shared.add(Arc::new(roka_core::Values::of(known)));
        shared.add(Arc::new(crate::adjust::Known(settings_known)));
        shared.add(Arc::new(crate::known::Known(personal)));
        shared.add(Arc::new(roka_core::Zones {
            place: zone_by,
            browser: roka_accounts::ZONE_OF_BROWSER,
        }));
        shared.add(Arc::new(crate::seats::Called(seats_by)));
        shared.add(Arc::new(clocks));
        let usual = usual.into_iter().map(|(name, value, _)| (name, value));
        shared.add(Arc::new(roka_core::Usual(usual.collect())));
        shared.add(Arc::new(roka_core::WorkDays::default()));

        let words = words_of(name, &settings, language, texts)?;
        let unsaid = reminders.0.iter().filter(|one| !words.knows_key(one.name));
        let unsaid: Vec<_> = unsaid.map(|one| one.name).collect();
        ensure!(
            unsaid.is_empty(),
            "nothing is said of what these remind of: {} (App::words)",
            unsaid.join(", ")
        );
        let wordless = wordless(&notices, &words);
        ensure!(wordless.is_empty(), "{}", wordless.join("\n"));
        let accounts = Arc::new(
            accounts_of(
                &settings,
                words.system(words.usual()),
                deliver,
                logins,
                by_text,
            )
            .await?,
        );
        shared.add(accounts.clone());
        let watching = crate::watch::Watching(lookouts);
        let wordless = crate::watch::wordless(&watching, &words);
        ensure!(wordless.is_empty(), "{}", wordless.join("\n"));
        shared.add(Arc::new(watching));
        shared.add(Arc::new(troubles));
        shared.add(Arc::new(roka_web::Answered::default()));
        shared.add(Arc::new(words));
        settings.keys.keeps(&roka_accounts::SEALED);
        settings
            .keys
            .keeps(&[crate::tokens::SEALED, roka_core::proof::SEALED_KEY]);
        crate::proof::fits(&proved, &kinds)?;
        shared.add(Arc::new(crate::proof::Suggested(proved)));
        #[cfg(feature = "hooks")]
        settings.keys.keeps(&roka_hooks::SEALED);
        #[cfg(any(feature = "assistants", feature = "provider"))]
        settings.keys.keeps(&roka_oauth::SEALED);
        for kind in kinds.all() {
            settings.keys.keeps(&(kind.sealed)());
        }
        let permissions = Arc::new(Permissions::new(
            permissions,
            roles,
            places.clone(),
            shareable,
        ));
        shared.add(permissions.clone());
        shared.add(Arc::new(roka_core::CallersOf(Box::new(
            crate::identify::Holders(permissions.clone()),
        ))));
        rounds.extend(own_rounds(accounts.clone()));
        let rounds = Arc::new(Rounds::new(rounds, of_system)?);
        shared.add(rounds.clone());

        #[cfg(feature = "mail")]
        {
            shared.add(Arc::new(crate::letters::mailer(mailer, &settings)?));
            shared.add(Arc::new(roka_mail::AddressBook(Box::new(
                crate::letters::AccountMail,
            ))));
        }
        #[cfg(feature = "streams")]
        let streams_simulated = settings.system.is_develop()
            || settings
                .simulated
                .iter()
                .any(|one| one == roka_streams::SERVICE);
        #[cfg(feature = "streams")]
        match (kept, &settings.streams) {
            (Some(kept), _) => shared.add(Arc::new(roka_streams::Streams::kept(kept, ears))),
            (None, Some(url)) => shared.add(Arc::new(roka_streams::Streams::open(url, ears)?)),
            (None, None) if streams_simulated => {
                shared.add(Arc::new(roka_streams::Streams::simulated(ears)));
            }
            (None, None) if !ears.is_empty() => {
                anyhow::bail!("the system listens to others: APP_STREAMS_URL is not set")
            }
            (None, None) => {}
        }
        #[cfg(all(feature = "cache", not(feature = "redis")))]
        shared.add(Arc::new(roka_cache::Caches::default()));
        #[cfg(feature = "redis")]
        {
            // The database is the system's own: its name keeps what this one keeps in a shared service apart from others'.
            let database: tokio_postgres::Config = settings.database.parse()?;
            let whose = database.get_dbname().unwrap_or(name);
            let service = roka_cache::Shared::open(settings.cache.as_deref(), whose).await?;
            shared.add(Arc::new(roka_cache::Caches::new(service)));
        }
        shared.add(Arc::new(crate::partners::Partners::of(
            &partners, &settings, &simulates,
        )?));
        #[cfg_attr(
            not(feature = "sources"),
            allow(unused_mut, reason = "only sources are put in beside what is there")
        )]
        let mut services = Vec::new();
        #[cfg(feature = "sources")]
        if !sources.is_empty() {
            let is_develop = settings.system.is_develop();
            let sources = Arc::new(roka_sources::Sources::open(
                sources,
                |name| {
                    settings
                        .get(&crate::EnvSetting::new(name, ""))
                        .map(str::to_owned)
                },
                |name| !is_develop && settings.simulated.iter().all(|one| one != name),
                is_develop,
            )?);
            services.extend(sources.services());
            let needed = sources.clone();
            shared.add(Arc::new(roka_web::Needed(Box::new(move || {
                needed.needed_are_there()
            }))));
            shared.add(sources);
        }
        shared.add(Arc::new(crate::outside::of(
            &partners, &outside, services, &settings,
        )?));
        shared.add(Arc::new(
            roka_calls::Outgoing::new(&settings.outgoing_allow)
                .map_err(|wrong| anyhow::anyhow!("APP_OUTGOING_ALLOW: {wrong}"))?,
        ));
        shared.add(Arc::new(settings.clone()));
        shared.add(Arc::new(crate::reset::Keeps(keeps)));
        shared.add(Arc::new(prepared));
        for make in made {
            let with = crate::app::Making {
                settings: settings.clone(),
                shared: shared.clone(),
            };
            make(with).await?(&mut shared);
        }
        let cx = Context::new(Parts {
            name,
            version,
            write,
            reports,
            clock: settings.clock.clone(),
            strict: settings.environment != crate::Environment::Production,
            system: settings.system,
            zone: settings.zone.clone(),
            keys: settings.keys.clone(),
            places,
            events: Events::default(),
            shared,
            woken: watch::Sender::new(0),
            due: Arc::default(),
            kinds: Arc::new(kinds),
            blocks: roka_core::Blocks::default(),
        });
        let identify = Box::new(Identifier {
            accounts: accounts.clone(),
            permissions: permissions.clone(),
        });
        let web = roka_web::Settings {
            most_requests: settings.most_requests,
            patience: settings.busy_wait,
            rate: settings.rate,
            address_header: settings.address_header.clone(),
            cors: settings.cors.clone(),
            pages: settings.pages.clone(),
            other_pages: settings.other_pages.clone(),
            pages_send_to,
            strict: settings.environment != crate::Environment::Production,
        };
        let server = Server::new(cx.clone(), identify, web, modules, own)?;
        #[cfg(feature = "graphql")]
        if let Some(graphql) = graphql {
            graphql.begins(&server, &cx)?;
        }
        let sets = crate::commands::sets(&migrations);
        let names: BTreeSet<_> = sets.iter().map(|s| s.name).collect();
        ensure!(
            names.len() == sets.len(),
            "two sets of migrations have the same name"
        );
        begun.with(&cx);
        Ok(Self {
            name,
            version,
            cx,
            server,
            queue,
            accounts,
            permissions,
            settings,
            migrations: sets,
            indexes,
            rounds,
            checks,
            glances: glanced,
            seeds,
            #[cfg(feature = "grpc")]
            grpc,
            machine,
            #[cfg(feature = "programs")]
            beside: Arc::new(beside),
            #[cfg(feature = "programs")]
            there,
        })
    }

    /// All that is answered, as one router.
    pub fn router(&self) -> anyhow::Result<axum::Router> {
        let router = self.server.router()?;
        #[cfg(feature = "grpc")]
        if let Some(grpc) = &self.grpc {
            return grpc.around(&self.server, self.name, router);
        }
        Ok(router)
    }

    /// Whether anybody may come by HTTP/2.
    pub fn by_http2(&self) -> bool {
        #[cfg(feature = "grpc")]
        return self.grpc.is_some();
        #[cfg(not(feature = "grpc"))]
        false
    }

    /// Where the database was put back from a copy into another cluster, which counts its transactions anew from below the numbers
    /// the audit brought along, those are set to 0: what was done before stays before what is done now, and what tells others of it
    /// goes on. Asked at every start, which takes a look at one line; nothing is written before it is through.
    pub async fn after_a_copy(&self) -> anyhow::Result<()> {
        #[cfg(feature = "hooks")]
        roka_hooks::after_a_copy(&self.cx)
            .await
            .map_err(roka_core::Error::into_anyhow)?;
        let db = self.cx.write.get().await?;
        let mut lines = 0;
        loop {
            let moved = roka_database::rows(&db, "SELECT roka.rebase_xids(5000)", &[]).await?;
            let moved: i64 = moved.first().map_or(Ok(0), |row| row.try_get(0))?;
            if moved == 0 {
                break;
            }
            lines += moved;
        }
        if lines > 0 {
            tracing::warn!(
                lines,
                "the database came from another cluster: the transactions of the audit are of moment 0 now"
            );
        }
        Ok(())
    }

    /// The database has every migration this program has.
    /// What fits only as long as no row is otherwise comes back, and what is left of deadlines this program does not have: `check`
    /// tells it, and the log where it starts.
    pub async fn check_tables(&self) -> anyhow::Result<Vec<String>> {
        let db = self.cx.write.get().await?;
        crate::which::fits(&db, self.settings.system).await?;
        let behind = roka_database::behind(&**db, &self.migrations).await?;
        ensure!(
            behind.is_empty(),
            "the database is behind this program in {}: run migrate first",
            behind.join(", ")
        );
        let mut broken: Vec<String> = self
            .cx
            .kinds
            .all()
            .filter_map(|kind| (kind.broken)())
            .collect();
        broken.sort();
        ensure!(
            broken.is_empty(),
            "rules that cannot be made: {}",
            broken.join("; ")
        );
        crate::old::is_said(&db, &self.cx.kinds).await?;
        let unlike = crate::tables::unlike(&db, &self.cx.kinds).await?;
        let mut wrong = unlike.wrong;
        let mut loose: Vec<_> = unlike.loose.into_iter().map(|one| one.said).collect();
        wrong.extend(crate::indexes::missing(&db, self.wanted()).await?);
        let keeps = self.cx.shared::<crate::reset::Keeps>();
        let keeps = keeps.map_err(roka_core::Error::into_anyhow)?;
        wrong.extend(crate::reset::wrong(&db, &keeps.0).await?);
        wrong.extend(crate::reset::wrong_pointers(&self.cx, &keeps.0));
        // While a later program takes over, this one goes on with what is there, and may even start again: its tables are ahead.
        if !roka_database::ahead(&**db, &self.migrations)
            .await?
            .is_empty()
        {
            loose.append(&mut wrong);
        }
        ensure!(
            wrong.is_empty(),
            "the tables are not as the code has them: write a migration (the command tables gives a draft)\n  {}",
            wrong.join("\n  ")
        );
        for (name, n) in self.strays().await? {
            loose.push(format!(
                "{n} records wait for a deadline {name} that this program does not have: nothing happens when it is over; one that is gone for good is deleted, or named anew, in a migration"
            ));
        }
        Ok(loose)
    }

    async fn strays(&self) -> anyhow::Result<Vec<(String, i64)>> {
        let deadlines = self.cx.shared::<roka_tasks::Deadlines>();
        let deadlines = deadlines.map_err(roka_core::Error::into_anyhow)?;
        let strays = deadlines.of_no_program(&self.cx).await;
        strays.map_err(roka_core::Error::into_anyhow)
    }

    /// How this program would do with the tables as they are, which may be a later one's: asked before that one is put beside it, and
    /// before this one takes its place again.
    pub(crate) async fn machines_with(
        &self,
        with: &BTreeMap<String, crate::settings::Part>,
        without: &BTreeSet<String>,
    ) -> anyhow::Result<crate::machines::With> {
        let with = crate::machines::with(&self.cx, with, without).await;
        with.map_err(roka_core::Error::into_anyhow)
    }

    pub async fn fits(&self) -> anyhow::Result<Fits> {
        let db = self.cx.write.get().await?;
        db.batch_execute("SET statement_timeout = '10min'").await?;
        crate::which::fits(&db, self.settings.system).await?;
        let behind = roka_database::behind(&**db, &self.migrations).await?;
        let mut fits = Fits::default();
        let lacks = |one| format!("the migration {one} has not run");
        fits.wrong.extend(behind.into_iter().map(lacks));
        let unlike = crate::tables::unlike(&db, &self.cx.kinds).await?;
        fits.wrong.extend(unlike.wrong);
        for loose in unlike.loose {
            let (table, which) = &loose.of;
            let sql = format!("SELECT EXISTS (SELECT FROM {table} WHERE {which})");
            if db.query_one(&sql, &[]).await?.try_get(0)? {
                fits.unread.push(loose.said.clone());
            }
            fits.loose.push(loose.said);
        }
        drop(db);
        let tasks = self.queue.of_no_program(&self.cx).await;
        let tasks = tasks.map_err(roka_core::Error::into_anyhow)?.into_iter();
        let tasks = tasks.map(|(name, n)| format!("{n} tasks {name}"));
        let deadlines = self.strays().await?.into_iter();
        let deadlines = deadlines.map(|(name, n)| format!("{n} deadlines {name}"));
        fits.waits = tasks.chain(deadlines).collect();
        Ok(fits)
    }

    /// The tables of this kind of record as a migration would make them: a draft. None where there is no such kind.
    pub fn draft_of_tables(&self, kind: &str) -> Option<String> {
        crate::tables::draft(&self.cx.kinds, kind, &self.wanted())
    }

    /// The indexes its rules and lists need.
    fn wanted(&self) -> Vec<Wanted> {
        let mut wanted = self.indexes.clone();
        for kind in self.cx.kinds.all() {
            wanted.extend((kind.searched)().into_iter().map(|(table, column)| Wanted {
                table,
                needs: Needs::Column(column.to_owned()),
                whose: format!("the rule of {}", kind.name),
            }));
        }
        wanted.extend(self.cx.kinds.all_with().map(|one| Wanted {
            table: one.table,
            needs: Needs::Column(one.by.to_owned()),
            whose: format!("what goes with {}", one.of),
        }));
        wanted.extend(self.cx.kinds.parts().map(|part| Wanted {
            table: part.table,
            needs: Needs::Column(part.by.to_owned()),
            whose: format!("what belongs to {}", part.of),
        }));
        wanted
    }

    /// Says in the log where a place files are kept in does not answer: the rest goes on without it.
    #[cfg(feature = "files")]
    fn look_at_files(&self) {
        let cx = self.cx.clone();
        tokio::spawn(async move {
            for (name, called, looked) in crate::commands::places_of_files(&cx).await {
                if let Err(error) = looked {
                    tracing::error!(
                        error = format!("{error:#}"),
                        "{name}, {called}, does not answer"
                    );
                }
            }
        });
    }

    /// Whoever writes a module has an operation before he has its address, and wants to try the rest meanwhile: there it is only said.
    /// Nobody is to be shown a button that does nothing, so `check` refuses it, and so does the start in production.
    pub(crate) fn leads_somewhere(&self) -> anyhow::Result<()> {
        let nowhere = self.server.nowhere();
        ensure!(nowhere.is_empty(), "{}", nowhere.join("\n"));
        Ok(())
    }

    /// Answers and does what is due until `stop` is over.
    pub async fn serve(&self, stop: impl Future<Output = ()>) -> anyhow::Result<()> {
        self.serve_until(stop, std::future::pending()).await
    }

    /// The same, or until `handed_over`: another instance is there that takes all that comes, so this one takes nothing more and has
    /// all the time that what is under way needs, unless it is told to stop meanwhile.
    pub async fn serve_until(
        &self,
        stop: impl Future<Output = ()>,
        handed_over: impl Future<Output = ()>,
    ) -> anyhow::Result<()> {
        if self.settings.environment == crate::Environment::Production {
            self.leads_somewhere()?;
        }
        for one in self.server.nowhere() {
            tracing::error!("{one}");
        }
        for loose in self.check_tables().await? {
            tracing::warn!("{loose}");
        }
        self.after_a_copy().await?;
        for name in self.know_simulated().await? {
            tracing::warn!(
                "{name} is simulated here (APP_SIMULATED): nothing goes to the real one"
            );
        }
        self.permissions
            .bring_up_to_date(&self.cx.write)
            .await
            .map_err(roka_core::Error::into_anyhow)?;
        if self.settings.environment == crate::Environment::Production
            && self.settings.address_header.is_none()
        {
            tracing::warn!(
                "APP_CLIENT_IP_HEADER is not set: behind a proxy every request seems to come from it, and what is counted by where it comes from is counted as one"
            );
        }
        let part = &self.settings.part;
        let at = if self.settings.listen.starts_with(':') {
            format!("0.0.0.0{}", self.settings.listen)
        } else {
            self.settings.listen.clone()
        };
        let listener = TcpListener::bind(&at)
            .await
            .with_context(|| format!("listen at {at}"))?;
        let (stop_web, web_stops) = watch::channel(false);
        let (stop_work, work_stops) = watch::channel(false);
        let machine = &self.machine;
        let tried = self.settings.tried;
        if !tried {
            let begun = machine.begin(&self.cx).await;
            begun.map_err(roka_core::Error::into_anyhow)?;
        }
        let does = machine.does();
        self.server
            .takes(match (does.borrow().requests, part.requests) {
                (true, _) => roka_web::Takes::All,
                (false, true) => roka_web::Takes::Last,
                (false, false) => roka_web::Takes::None,
            });
        let router = self.server.as_it_takes(self.router()?);
        let mut web = tokio::spawn(roka_web::serve(
            listener,
            router,
            web_stops,
            Duration::MAX,
            roka_web::Comes {
                direct: self.settings.address_header.is_none(),
                http2: self.by_http2(),
            },
        ));
        let mut events = self.spawn_events();
        #[cfg(feature = "files")]
        self.look_at_files();
        events.push(tokio::spawn(self.late().said()));
        events.push(tokio::spawn(crate::watch::counts(self.cx.clone())));
        if !tried {
            events.push(tokio::spawn(machine.clone().keep(self.cx.clone())));
        }
        let (server, drain) = (self.server.clone(), self.settings.drain);
        events.push(tokio::spawn(doors(server, does.clone(), drain)));
        let (queue, cx, places, stops) = (
            self.queue.clone(),
            self.cx.clone(),
            machine.places(),
            work_stops.clone(),
        );
        // What goes on for as long as the program does, by what is said where it does not end in time.
        let mut works = Vec::new();
        let run = async move { queue.run(&cx, &places, &stops).await };
        works.push(("the tasks under way", tokio::spawn(run)));
        #[cfg(feature = "programs")]
        let (beside_over, beside_ends) = watch::channel(false);
        #[cfg(feature = "programs")]
        let mut beside = (!self.beside.is_empty()).then(|| {
            let keeper = crate::beside::Keeper {
                cx: self.cx.clone(),
                machine: machine.clone(),
                queue: self.queue.clone(),
                there: self.there.clone(),
                settings: Arc::new(self.settings.clone()),
                all: self.beside.clone(),
            };
            tokio::spawn(keeper.keep(work_stops.clone(), beside_ends))
        });
        #[cfg(feature = "streams")]
        if let Ok(streams) = self.cx.shared::<roka_streams::Streams>() {
            let cx = self.cx.clone();
            let run = move |stops| {
                let (cx, streams) = (cx.clone(), streams.clone());
                async move { streams.run(&cx, &stops).await }
            };
            let run = while_it_does(does.clone(), |does| does.rounds, work_stops.clone(), run);
            works.push(("the messages under way", tokio::spawn(run)));
        }
        let (rounds, cx) = (self.rounds.clone(), self.cx.clone());
        let run = move |stops| rounds.clone().run(cx.clone(), stops);
        let run = while_it_does(does.clone(), |does| does.rounds, work_stops.clone(), run);
        works.push(("the rounds under way", tokio::spawn(run)));
        roka_database::watch(&self.cx.write, "write");
        #[cfg(feature = "profiling")]
        let profiles = self.settings.admin_listen.map(|at| {
            let (gate, stops) = (self.server.gate(), work_stops.clone());
            tokio::spawn(async move {
                if let Err(error) = crate::profiling::serve(at, move || gate.waiting(), stops).await
                {
                    tracing::error!(error = format!("{error:#}"), "no profiles");
                }
            })
        });
        tracing::info!(address = at, part = ?part, "serving");
        let (mut stop, handed_over) = (std::pin::pin!(stop), std::pin::pin!(handed_over));
        let mut handed = false;
        let ends = async {
            tokio::select! {
                () = &mut stop => {}
                () = handed_over => handed = true,
            }
        };
        let parts = works.iter_mut().map(|(_, work)| work);
        let parts = parts.chain(&mut events).chain([&mut web]);
        #[cfg(feature = "programs")]
        let parts = parts.chain(beside.as_mut());
        let ended = ended_by_itself(ends, parts).await;
        if ended {
            tracing::error!(
                "a part of the program ended by itself: all of it stops, to be begun anew"
            );
        }
        // Stopping: not ready, so that the proxy sends nothing more, and no new work taken up; then no new request; what is under way
        // has its time, and then the connections go.
        self.server.drain();
        machine.stops();
        stop_work.send_replace(true);
        let drain = self.settings.drain;
        tracing::info!(?drain, handed, "stopping");
        let mut over = std::pin::pin!(async {
            if handed {
                stop.await;
            }
            tokio::time::sleep(drain + LAST).await;
        });
        let mut is_over = false;
        tokio::select! {
            () = tokio::time::sleep(drain) => {}
            () = &mut over => is_over = true,
        }
        stop_web.send_replace(true);
        for (what, mut work) in [("the requests under way", web)].into_iter().chain(works) {
            if !work.is_finished() && !is_over {
                tokio::select! {
                    _ = &mut work => continue,
                    () = &mut over => is_over = true,
                }
            }
            if !work.is_finished() {
                tracing::error!("{what} did not finish in time");
            }
        }
        #[cfg(feature = "programs")]
        if let Some(mut beside) = beside {
            if !beside.is_finished() && !is_over {
                tokio::select! {
                    _ = &mut beside => {}
                    () = &mut over => {}
                }
            }
            beside_over.send_replace(true);
            if !beside.is_finished()
                && tokio::time::timeout(LAST_OF_PROGRAMS, beside)
                    .await
                    .is_err()
            {
                tracing::error!("the programs beside this one did not end in time");
            }
        }
        #[cfg(feature = "profiling")]
        if let Some(profiles) = profiles {
            profiles.abort();
        }
        for task in events {
            task.abort();
        }
        if !tried && let Err(error) = machine.ended(&self.cx).await {
            tracing::warn!(%error, "it is not written down that this machine stopped");
        }
        // What was done last is told too: the instances that go on would keep what was before.
        self.cx.unseen_is_written().await;
        if let Err(error) = self.cx.events.tell_gathered(&self.cx.write).await {
            tracing::warn!(%error, "what changed last is not told");
        }
        self.cx.write.close();
        if let Some((copy, _)) = &self.cx.reports {
            copy.close();
        }
        ensure!(!ended, "a part of the program ended by itself");
        Ok(())
    }

    /// Hears what other instances tell, and tells them: what `serve` does, for a test that wants answers sent live.
    pub fn spawn_events(&self) -> Vec<tokio::task::JoinHandle<()>> {
        let cx = self.cx.clone();
        #[cfg_attr(
            not(feature = "sources"),
            allow(unused_mut, reason = "only sources are looked at beside")
        )]
        let mut all = vec![
            tokio::spawn(listen(self.cx.clone(), self.settings.database.clone())),
            tokio::spawn(async move { cx.events.run(&cx.write).await }),
        ];
        #[cfg(feature = "sources")]
        if let Ok(sources) = self.cx.shared::<roka_sources::Sources>()
            && sources.any_needed()
        {
            let cx = self.cx.clone();
            all.push(tokio::spawn(async move { sources.watch_needed(&cx).await }));
        }
        all
    }

    pub async fn know_simulated(&self) -> anyhow::Result<Vec<&'static str>> {
        let outside = self.cx.shared::<roka_core::outside::Outside>();
        let outside = outside.map_err(roka_core::Error::into_anyhow)?;
        let written = outside.written_down(&self.cx).await;
        written.map_err(roka_core::Error::into_anyhow)
    }

    /// Writes down the rounds there are, each due from now on by its calendar, as `serve` does when it begins.
    pub async fn know_rounds(&self) -> anyhow::Result<()> {
        let done = self.rounds.known(&self.cx).await;
        done.map_err(roka_core::Error::into_anyhow)
    }

    /// Does the rounds that are due, as `serve` does: what a test does after turning the clock. What they put in is left for the
    /// work.
    pub async fn run_rounds(&self) -> anyhow::Result<()> {
        let done = self.rounds.work(&self.cx).await;
        done.map_err(roka_core::Error::into_anyhow)
    }
}

impl Program {
    fn late(&self) -> Lates {
        Lates {
            cx: self.cx.clone(),
            queue: self.queue.clone(),
            rounds: self.rounds.clone(),
        }
    }

    /// What was due and nobody does: tasks no instance has places for or this program does not know, rounds no instance looks
    /// after, messages nobody carries over.
    pub async fn unattended(&self) -> anyhow::Result<Vec<Late>> {
        let all = self.late().all().await;
        all.map_err(roka_core::Error::into_anyhow)
    }

    /// Does one round now, whether it is due or not: what a test does that waits for it.
    pub async fn run_round(&self, name: &str) -> anyhow::Result<()> {
        let round = self.rounds.all.iter().find(|r| r.name == name);
        let round = round.ok_or_else(|| anyhow::anyhow!("there is no round {name}"))?;
        let done = round.go(&self.cx, self.cx.now()).await;
        done.map_err(roka_core::Error::into_anyhow)
    }
}

/// What Roka itself does again and again; its crates bring the rest with their modules.
fn own_rounds(accounts: Arc<Accounts>) -> Vec<Round> {
    vec![Round::every(
        Duration::from_hours(1),
        "roka.prune",
        move |due| {
            let accounts = accounts.clone();
            async move {
                accounts.prune(due.context()).await?;
                roka_web::prune(due.context()).await?;
                crate::present::prune(due.context()).await?;
                prune_requests(due.context()).await
            }
        },
    )]
}

/// What a request was answered with is kept a day: after that the same request is another.
async fn prune_requests(cx: &Context) -> roka_core::Result<()> {
    let day = cx.now() - jiff::SignedDuration::from_hours(24);
    roka_core::clear_out(cx, "roka.request", "at < $1", &[&day]).await
}

/// Has the caches forget what another instance says it changed, or all where something may have been missed: before anybody else hears
/// of it, for whoever does looks again at once. What else is kept in memory needs no word ([`roka_core::Marks`]).
pub(crate) async fn hears(cx: &Context, said: &Said) {
    #[cfg(feature = "cache")]
    if let Ok(caches) = cx.shared::<roka_cache::Caches>() {
        caches.hear(said).await;
    }
    cx.events.hear(said.clone());
}

/// Waits until it is to stop, or until one of the parts that go on for as long as the program does is over, which gives true.
async fn ended_by_itself<'a>(
    stop: impl Future<Output = ()>,
    parts: impl Iterator<Item = &'a mut tokio::task::JoinHandle<()>>,
) -> bool {
    let parts = parts.map(|part| part.map(drop).boxed());
    tokio::select! {
        () = stop => false,
        _ = futures_util::future::select_all(parts) => true,
    }
}

/// Hears what all instances say: that something changed, and that there is something to do. Listens again when the connection is
/// lost; meanwhile nothing is heard, and the instance is not ready.
async fn listen(cx: Context, url: String) {
    loop {
        let (told, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let (woken, due) = (cx.woken.clone(), cx.due.clone());
        let listens = roka_database::listen(&url, CHANNEL, move |said| {
            let said = Said::of(said);
            if said.is_about(&BTreeSet::from([Topic::from(WOKEN)])) {
                woken.send_modify(|n| *n += 1);
            }
            if let Some(from) = TaskDue::heard(&said) {
                due.tell(from);
            }
            let _ = told.send(said); // it is taken as long as this one listens
        });
        // One after the other, as they were told: none passes one that is still being seen to.
        let sees = async {
            while let Some(said) = heard.recv().await {
                hears(&cx, &said).await;
            }
            std::future::pending().await
        };
        let lost = tokio::select! {
            lost = listens => lost,
            never = sees => match never {},
        };
        cx.events.deaf();
        tracing::warn!(error = %lost, "not listening to the database; again in a second");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};

    #[tokio::test]
    async fn one_part_that_ends_ends_all_of_it() {
        let mut goes_on = tokio::spawn(pending::<()>());
        let all = [&mut goes_on];
        assert!(!super::ended_by_itself(ready(()), all.into_iter()).await);
        let mut gone = tokio::spawn(async { panic!("planted") });
        let all = [&mut goes_on, &mut gone];
        assert!(super::ended_by_itself(pending(), all.into_iter()).await);
        assert!(gone.is_finished());
    }
}
