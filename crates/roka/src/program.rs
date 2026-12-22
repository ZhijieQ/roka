use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use roka_accounts::Accounts;
use roka_core::{CHANNEL, Context, Events, Needs, Parts, Places, Said, Topic, WOKEN};
use roka_database::Set;
use roka_permissions::{ADMINISTRATOR, Permissions};
use roka_tasks::{Late, Queue};
use roka_web::{Job, Server};
use tokio::{net::TcpListener, sync::watch};

use crate::{App, Settings, identify::Identifier, indexes::Wanted, rounds::Rounds};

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
}

/// What a permission is told from another of its name by.
fn told(one: &roka_core::Permission) -> String {
    match one.places {
        roka_core::HeldIn::None => one.title.to_owned(),
        roka_core::HeldIn::Any => format!("{} (in any place)", one.title),
        roka_core::HeldIn::These(kinds) => {
            let kinds: Vec<_> = kinds.iter().map(|kind| kind.name).collect();
            format!("{} (in a {})", one.title, kinds.join(", "))
        }
    }
}

/// Whose each name is. A name is one thing in the whole system: of two that have one, the later would take the place of the earlier
/// without a word, and the records of the one be judged by the rule of the other.
#[derive(Default)]
struct Names(BTreeMap<(&'static str, &'static str), (String, &'static str)>);

impl Names {
    /// `what` tells two things of one name apart; the same thing may be given by several. Gives what is wrong where the name is
    /// another's already.
    fn take(
        &mut self,
        sort: &'static str,
        name: &'static str,
        what: &str,
        module: &'static str,
    ) -> Option<String> {
        let (there, whose) = self
            .0
            .entry((sort, name))
            .or_insert_with(|| (what.to_owned(), module));
        (there != what).then(|| {
            format!("the {sort} {name} is there twice: {there} in the module {whose}, and {what} in the module {module}")
        })
    }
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

/// How long what is under way may take to finish as the program stops.
const LAST: Duration = Duration::from_secs(20);
/// How often it is looked how much waits, for the metrics.
const MEASURED_EVERY: Duration = Duration::from_secs(15);

impl Program {
    /// Puts it together, with the settings of the environment.
    pub async fn from_env(app: App) -> anyhow::Result<Self> {
        let settings =
            Settings::from_env(&app.settings).map_err(|wrong| anyhow::anyhow!("{wrong}"))?;
        Self::new(app, settings).await
    }

    /// Puts it together. Where the routes, the roles or the tasks do not fit, all of that is told.
    pub async fn new(app: App, settings: Settings) -> anyhow::Result<Self> {
        let mut app = app;
        let deliver = deliverer(&mut app, &settings)?;
        let App {
            name,
            version,
            migrations,
            mut modules,
            mut shared,
            channels,
            notice_defaults,
            usual,
            partners,
            logins,
            words: texts,
            language,
            #[cfg(feature = "hooks")]
            inbound,
            #[cfg(feature = "streams")]
            ears,
            #[cfg(feature = "streams")]
                streams: kept,
            #[cfg(feature = "files")]
                files: takes,
            ..
        } = app;
        let missed = crate::commands::missed(&migrations);
        ensure!(
            missed.is_empty(),
            "migrations that cargo has not seen yet: {}; change a file of the crate and build again",
            missed.join(", ")
        );
        let write = roka_database::open(&settings.database, settings.connections).await?;
        let reports = match &settings.database_reports {
            Some(url) => Some((
                roka_database::open_copy(url, settings.connections)?,
                settings.reports_wait.unsigned_abs(),
            )),
            None => None,
        };
        #[cfg(feature = "files")]
        {
            let mut files = roka_files::Files::open(&settings.files)?;
            for module in &modules {
                files.add(&module.files);
            }
            if let Some(set) = takes {
                set(&mut files);
            }
            if let Some(wrong) = files.unfit() {
                anyhow::bail!(wrong);
            }
            shared.add(Arc::new(files));
            modules.push(roka_files::module());
        }
        #[cfg(feature = "hooks")]
        {
            shared.add(Arc::new(
                roka_hooks::Sources::of(inbound).map_err(|wrong| anyhow::anyhow!(wrong))?,
            ));
            modules.push(roka_hooks::module());
        }
        // The door for assistants is there only where a route is given to them.
        #[cfg(feature = "assistants")]
        if modules
            .iter()
            .any(|m| m.routes.iter().any(roka_web::Route::is_for_assistants))
        {
            modules.push(roka_mcp::module(&settings.public_url));
        }
        shared.add(Arc::new(roka_web::Served::default()));
        modules.push(roka_accounts::module());
        modules.push(crate::adjust::module());
        modules.push(crate::work_days::module());
        modules.push(roka_notices::module());
        let mut ways = roka_notices::Channels {
            at: settings.public_url.clone(),
            ..Default::default()
        };
        #[cfg(feature = "mail")]
        ways.ways
            .insert("mail", Arc::new(crate::letters::MailChannel));
        let by_text = channels.iter().find(|channel| channel.texts()).cloned();
        for channel in channels {
            ways.ways.insert(channel.name(), channel);
        }
        if let Some((kind, way)) = notice_defaults
            .ways
            .iter()
            .flat_map(|(kind, ways)| ways.iter().map(move |w| (kind, w)))
            .find(|(_, way)| !ways.ways.contains_key(**way))
        {
            anyhow::bail!("notices of {kind} go by {way} by default, and there is no such way out");
        }
        shared.add(Arc::new(ways));
        let mut notice_kinds = roka_notices::Kinds::default();
        modules.push(roka_permissions::module());
        modules.push(crate::known::module());
        modules.push(crate::looked_up::module());
        modules.push(crate::given_up::module());
        let mut places = Places::default();
        let mut kinds = roka_core::Kinds::default();
        let mut indexes = Vec::new();
        kinds.add_along(roka_permissions::GO_ALONG);
        #[cfg(feature = "files")]
        kinds.add_along(roka_files::GO_ALONG);
        let mut settings_known = Vec::new();
        let mut checks = Vec::new();
        let mut personal = Vec::new();
        let mut meetings = roka_core::Meetings::default();
        let mut zone_by = None;
        let (mut queue, mut known, mut roles, mut shareable, mut jobs) = (
            Queue::default(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        #[cfg(feature = "mail")]
        queue.add::<roka_mail::Mail>().map_err(anyhow::Error::msg)?;
        #[cfg(feature = "streams")]
        roka_streams::tasks(&mut queue).map_err(anyhow::Error::msg)?;
        let mut wrong = Vec::new();
        let mut names = Names::default();
        let mut whose_role = BTreeMap::from([(ADMINISTRATOR.name, "permissions")]);
        for module in &mut modules {
            let at_routes = module.routes.iter().filter_map(roka_web::Route::permission);
            let permissions: Vec<_> = module.permissions.drain(..).chain(at_routes).collect();
            let in_roles = module.roles.iter().flat_map(|r| r.permissions);
            for one in permissions.iter().chain(in_roles) {
                wrong.extend(names.take("permission", one.name, &told(one), module.name));
            }
            for role in &module.roles {
                // Not even the same one: who gives it says what is in it.
                if let Some(whose) = whose_role.insert(role.name, module.name) {
                    wrong.push(format!(
                        "the role {} is there twice: in the module {whose} and in the module {}",
                        role.name, module.name
                    ));
                }
            }
            for route in &module.routes {
                indexes.extend(route.needs().iter().map(|(table, needs)| Wanted {
                    table,
                    needs: needs.clone(),
                    whose: route.at(),
                }));
            }
            for kind in &module.kinds {
                wrong.extend(names.take("resource", kind.name, kind.type_name, module.name));
            }
            for (place, tree) in module.places.drain(..) {
                wrong.extend(places.add(place, tree).err());
            }
            for add in module.tasks.drain(..) {
                if let Err(why) = add(&mut queue) {
                    wrong.push(why);
                }
            }
            known.extend(permissions);
            roles.append(&mut module.roles);
            shareable.append(&mut module.shareable);
            module.kinds.drain(..).for_each(|kind| kinds.add(kind));
            for part in module.parts.drain(..) {
                // personal data of nobody in particular: whom to empty it for, export it to, cannot be told
                if !part.personal.is_empty() && !part.about {
                    wrong.push(format!(
                        "{} has personal fields, and {} says of nobody whom it is about (Resource::subject)",
                        part.table, part.of
                    ));
                }
                kinds.add_part(part);
            }
            for setting in module.settings.drain(..) {
                if settings_known
                    .iter()
                    .any(|s: &&dyn roka_core::AnySetting| s.name() == setting.name())
                {
                    wrong.push(format!("the setting {} is there twice", setting.name()));
                }
                settings_known.push(setting);
            }
            meetings.add(module.name, std::mem::take(&mut module.meets));
            jobs.append(&mut module.jobs);
            if let Some(sql) = module.zone_by
                && zone_by.replace(sql).is_some()
            {
                wrong.push("two modules say by which clock people are told moments".to_owned());
            }
            checks.append(&mut module.checks);
            personal.append(&mut module.personal);
            notice_kinds.0.extend(module.notices.drain(..));
        }
        let all = known.iter().chain(roles.iter().flat_map(|r| r.permissions));
        for one in all {
            let roka_core::HeldIn::These(kinds) = one.places else {
                continue;
            };
            for kind in kinds.iter().filter(|kind| !places.knows(kind.name)) {
                wrong.push(format!(
                    "{} can be held in a {}, which is no kind of place here",
                    one.name, kind.name
                ));
            }
        }
        wrong.extend(meetings.wrong());
        ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
        shared.add(Arc::new(meetings));
        if let Some(kind) = notice_defaults
            .ways
            .keys()
            .chain(notice_defaults.quiet.keys())
            .find(|kind| !notice_kinds.0.contains(**kind))
        {
            anyhow::bail!(
                "notices of {kind} have something by default, and no module sends them: Module::notices"
            );
        }
        if let Some((kind, _)) = notice_defaults
            .quiet
            .iter()
            .find(|(_, (from, to))| from == to)
        {
            anyhow::bail!("the quiet hours of notices of {kind} begin where they end");
        }
        shared.add(Arc::new(notice_defaults));
        shared.add(Arc::new(notice_kinds));
        let places = Arc::new(places);
        let spoken = settings.language.as_deref().unwrap_or(language);
        let mut words = roka_core::Words::new(spoken);
        for (language, texts) in texts {
            words.add(language, texts);
        }
        words.named(name);
        if !words.knows(spoken) {
            anyhow::bail!(
                "APP_LANGUAGE is {spoken}, and the system has no words in it: {}",
                words.languages().join(", ")
            );
        }
        let accounts = Accounts::new(
            roka_accounts::Settings {
                name: words.system(spoken),
                registration: settings.registration,
                public_url: settings.public_url.clone(),
                session_idle: settings.session_idle,
                session_longest: settings.session_longest,
                second_factor: settings.second_factor,
            },
            deliver.0,
        )
        .await
        .map_err(roka_core::Error::into_anyhow)?;
        let mut elsewhere = by_oidc(&settings)?;
        for one in logins {
            elsewhere.extend(one(&settings)?);
        }
        let mut accounts = accounts.with_elsewhere(elsewhere)?;
        if let Some(reach) = settings.texts.clone() {
            let by = by_text.context(
                "APP_TEXT_SIGN_IN is set, and the system has no channel that sends texts to a number: App::channel",
            )?;
            accounts = accounts.with_texts(reach, Arc::new(ByText(by)));
        }
        let accounts = Arc::new(accounts);
        settings.keys.keeps(&roka_accounts::SEALED);
        #[cfg(feature = "hooks")]
        settings.keys.keeps(&roka_hooks::SEALED);
        for kind in kinds.all() {
            settings.keys.keeps(&(kind.sealed)());
        }
        let permissions = Arc::new(Permissions::new(known, roles, places.clone(), shareable));
        let queue = Arc::new(queue);
        shared.add(accounts.clone());
        shared.add(permissions.clone());
        shared.add(Arc::new(roka_core::CallersOf(Box::new(
            crate::identify::Holders(permissions.clone()),
        ))));
        shared.add(Arc::new(roka_core::Zones {
            place: zone_by,
            browser: roka_accounts::ZONE_OF_BROWSER,
        }));
        shared.add(queue.clone());
        let rounds = Arc::new(Rounds::new(own_rounds(accounts.clone()), jobs)?);
        shared.add(rounds.clone());
        #[cfg(feature = "streams")]
        match (kept, &settings.streams) {
            (Some(kept), _) => shared.add(Arc::new(roka_streams::Streams::kept(kept, ears))),
            (None, Some(url)) => shared.add(Arc::new(roka_streams::Streams::open(url, ears)?)),
            (None, None) if !ears.is_empty() => {
                anyhow::bail!("the system listens to others: APP_STREAMS_URL is not set")
            }
            (None, None) => {}
        }
        #[cfg(feature = "cache")]
        {
            // The database is the system's own: its name keeps what this one keeps in a shared service apart from others'.
            let whose = settings
                .database
                .rsplit('/')
                .next()
                .and_then(|db| db.split('?').next())
                .unwrap_or(name);
            shared.add(Arc::new(roka_cache::Caches::new(roka_cache::Shared::open(
                settings.cache.as_deref(),
                whose,
            )?)));
        }
        let mut ours = roka_core::Usual::default();
        for (name, value, fits) in usual {
            ensure!(
                settings_known.iter().any(|s| s.name() == name),
                "the system says what {name} is where nobody set it, and no module has such a setting"
            );
            ensure!(
                fits,
                "the system says {name} is {value} where nobody set it, which it may not be"
            );
            ours.0.insert(name, value);
        }
        shared.add(Arc::new(ours));
        let mut names: Vec<&str> = partners.iter().map(|p| p.name).collect();
        names.sort_unstable();
        if let Some(twice) = names.windows(2).find(|w| w[0] == w[1]) {
            anyhow::bail!("the partner {} is put in twice", twice[0]);
        }
        shared.add(Arc::new(crate::partners::Partners::of(
            &partners, &settings,
        )));
        shared.add(Arc::new(crate::adjust::Known(settings_known)));
        shared.add(Arc::new(crate::known::Known(personal)));
        shared.add(Arc::new(roka_core::Values::default()));
        shared.add(Arc::new(roka_core::WorkDays::default()));
        #[cfg(feature = "mail")]
        if let Some(mailer) = deliver.1 {
            shared.add(Arc::new(mailer));
            shared.add(Arc::new(roka_mail::AddressBook(Box::new(AccountMail))));
        }
        shared.add(Arc::new(words));
        shared.add(Arc::new(
            roka_calls::Outgoing::new(&settings.outgoing_allow)
                .map_err(|wrong| anyhow::anyhow!("APP_OUTGOING_ALLOW: {wrong}"))?,
        ));
        shared.add(Arc::new(settings.clone()));
        let cx = Context::new(Parts {
            name,
            version,
            write,
            reports,
            clock: settings.clock.clone(),
            zone: settings.zone.clone(),
            keys: settings.keys.clone(),
            places,
            events: Events::default(),
            shared,
            woken: watch::Sender::new(0),
            kinds: Arc::new(kinds),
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
        };
        let server = Server::new(cx.clone(), identify, web, modules)?;
        let sets = crate::commands::sets(&migrations);
        let names: BTreeSet<_> = sets.iter().map(|s| s.name).collect();
        ensure!(
            names.len() == sets.len(),
            "two sets of migrations have the same name"
        );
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
        })
    }

    /// Where the database was put back from a copy into another cluster, which counts its transactions anew from below the numbers
    /// the audit brought along, those are set to 0: what was done before stays before what is done now, and what tells others of it goes on.
    pub async fn rebase_transactions(&self) -> anyhow::Result<()> {
        let db = self.cx.write.get().await?;
        let ahead = roka_database::rows(
            &db,
            "SELECT EXISTS (SELECT FROM roka.audit WHERE xid > pg_current_xact_id())",
            &[],
        )
        .await?;
        if ahead.first().is_some_and(|r| r.get::<_, bool>(0)) {
            let moved = roka_database::rows(&db, "SELECT roka.rebase_xids()", &[]).await?;
            let moved: i64 = moved.first().map_or(0, |r| r.get(0));
            tracing::warn!(
                lines = moved,
                "the database came from another cluster: the transactions of the audit are of moment 0 now"
            );
        }
        Ok(())
    }

    /// The database has every migration this program has.
    pub async fn check_tables(&self) -> anyhow::Result<()> {
        let db = self.cx.write.get().await?;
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
        let mut wanted = self.indexes.clone();
        for kind in self.cx.kinds.all() {
            wanted.extend((kind.searched)().into_iter().map(|(table, column)| Wanted {
                table,
                needs: Needs::Column(column.to_owned()),
                whose: format!("the rule of {}", kind.name),
            }));
        }
        crate::indexes::there(&db, wanted).await
    }

    /// Answers and does what is due until `stop` is over.
    pub async fn serve(&self, stop: impl Future<Output = ()>) -> anyhow::Result<()> {
        self.check_tables().await?;
        self.rebase_transactions().await?;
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
        let router = if part.requests {
            self.server.router()?
        } else {
            self.server.health()
        };
        let web = tokio::spawn(roka_web::serve(listener, router, web_stops, LAST));
        let events = self.spawn_events();
        let (queue, cx, lanes, stops) = (
            self.queue.clone(),
            self.cx.clone(),
            part.lanes.clone(),
            work_stops.clone(),
        );
        let work = tokio::spawn(async move { queue.run(&cx, &lanes, &stops).await });
        #[cfg(feature = "streams")]
        let streams = self
            .cx
            .shared::<roka_streams::Streams>()
            .ok()
            .filter(|_| part.rounds);
        let (cx, stops) = (self.cx.clone(), work_stops.clone());
        let streams = tokio::spawn(async move {
            #[cfg(feature = "streams")]
            if let Some(streams) = streams {
                streams.run(&cx, &stops).await;
            }
            #[cfg(not(feature = "streams"))]
            let _ = (cx, stops);
        });
        let rounds = part
            .rounds
            .then(|| tokio::spawn(self.rounds.clone().run(self.cx.clone(), work_stops.clone())));
        let late = self.late();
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
        let measures = tokio::spawn(late.said());
        tracing::info!(address = at, part = ?part, "serving");
        stop.await;
        // Stopping, in order: not ready, so that the proxy sends nothing more; the requests under way finished; no new work taken
        // up and what is under way finished; then the connections go. Each step has its limit.
        self.server.drain();
        tracing::info!(drain = ?self.settings.drain, "stopping");
        tokio::time::sleep(self.settings.drain).await;
        stop_web.send_replace(true);
        web.await?;
        stop_work.send_replace(true);
        if tokio::time::timeout(LAST, work).await.is_err() {
            tracing::error!("the tasks under way did not finish in time");
        }
        let _ = tokio::time::timeout(LAST, streams).await;
        if let Some(rounds) = rounds {
            let _ = tokio::time::timeout(LAST, rounds).await;
        }
        #[cfg(feature = "profiling")]
        if let Some(profiles) = profiles {
            profiles.abort();
        }
        for task in events.into_iter().chain([measures]) {
            task.abort();
        }
        // What was done last is told too: the instances that go on would keep what was before.
        if let Err(error) = self.cx.events.tell_gathered(&self.cx.write).await {
            tracing::warn!(%error, "what changed last is not told");
        }
        self.cx.write.close();
        if let Some((copy, _)) = &self.cx.reports {
            copy.close();
        }
        Ok(())
    }

    /// Hears what other instances tell, and tells them: what `serve` does, for a test that wants answers sent live.
    pub fn spawn_events(&self) -> Vec<tokio::task::JoinHandle<()>> {
        let cx = self.cx.clone();
        vec![
            tokio::spawn(listen(self.cx.clone(), self.settings.database.clone())),
            tokio::spawn(async move { cx.events.run(&cx.write).await }),
        ]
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
        let round = self.rounds.0.iter().find(|r| r.name == name);
        let round = round.ok_or_else(|| anyhow::anyhow!("there is no round {name}"))?;
        (round.run)(self.cx.clone())
            .await
            .map_err(roka_core::Error::into_anyhow)
    }
}

/// Looks for what nobody does.
struct Lates {
    cx: Context,
    queue: Arc<Queue>,
    rounds: Arc<Rounds>,
}

/// The same is said again in the log no sooner than after this.
const SAID_AGAIN: Duration = Duration::from_mins(10);

impl Lates {
    async fn all(&self) -> roka_core::Result<Vec<Late>> {
        let mut all = self.queue.measure(&self.cx).await?;
        all.extend(self.rounds.late(&self.cx).await?);
        #[cfg(feature = "streams")]
        if let Ok(streams) = self.cx.shared::<roka_streams::Streams>() {
            all.extend(streams.late(&self.cx).await?);
        }
        Ok(all)
    }

    /// Looks now and then, in every instance, for one that does it may be the one that is missing.
    async fn said(self) {
        let mut said = BTreeMap::<String, Instant>::new();
        // The rounds are known from here on, though no instance does any.
        if let Err(error) = self.rounds.known(&self.cx).await {
            tracing::warn!(%error, "rounds");
        }
        loop {
            match self.all().await {
                Ok(all) => {
                    said.retain(|_, at| at.elapsed() < SAID_AGAIN);
                    for one in all {
                        if said.contains_key(&one.what) {
                            continue;
                        }
                        tracing::error!(
                            what = one.what,
                            due = one.due,
                            oldest = one.oldest,
                            why = %one.why,
                            "this is not done"
                        );
                        said.insert(one.what, Instant::now());
                    }
                }
                Err(error) => tracing::warn!(%error, "what waits cannot be measured"),
            }
            tokio::time::sleep(MEASURED_EVERY).await;
        }
    }
}

/// What Roka itself does again and again; its crates bring the rest with their modules.
fn own_rounds(accounts: Arc<Accounts>) -> Vec<Job> {
    vec![Job {
        name: "roka.prune",
        when: roka_core::When::Every(Duration::from_hours(1)),
        run: Arc::new(move |cx| {
            let accounts = accounts.clone();
            Box::pin(async move {
                accounts.prune(&cx).await?;
                prune_requests(&cx).await
            })
        }),
    }]
}

/// What a request was answered with is kept a day: after that the same request is another.
async fn prune_requests(cx: &Context) -> roka_core::Result<()> {
    let db = cx.write.get().await.map_err(roka_database::Error::from)?;
    let day = cx.now() - jiff::SignedDuration::from_hours(24);
    db.execute("DELETE FROM roka.request WHERE at < $1", &[&day])
        .await?;
    Ok(())
}

/// Has what this instance keeps in memory read anew where another says it changed, or where something may have been missed: before
/// anybody else hears of it, for whoever does looks again at once.
async fn see_to(cx: &Context, said: &Said) {
    let about = |topic: &str| said.is_about(&BTreeSet::from([Topic::from(topic)]));
    if about(roka_core::SETTINGS_CHANGED)
        && let Ok(values) = cx.shared::<roka_core::Values>()
    {
        values.changed();
    }
    if about(roka_core::WORK_DAYS_CHANGED)
        && let Ok(days) = cx.shared::<roka_core::WorkDays>()
    {
        days.changed();
    }
    if about(roka_core::PLACES_CHANGED) {
        cx.places.changed();
    }
    #[cfg(feature = "cache")]
    if let Ok(caches) = cx.shared::<roka_cache::Caches>() {
        caches.hear(said).await;
    }
}

/// Hears what all instances say: that something changed, and that there is something to do. Listens again when the connection is
/// lost; meanwhile nothing is heard, and the instance is not ready.
async fn listen(cx: Context, url: String) {
    loop {
        let (told, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let woken = cx.woken.clone();
        let listens = roka_database::listen(&url, CHANNEL, move |said| {
            let said = Said::of(said);
            if said.is_about(&BTreeSet::from([Topic::from(WOKEN)])) {
                woken.send_modify(|n| *n += 1);
            }
            let _ = told.send(said); // it is taken as long as this one listens
        });
        // One after the other, as they were told: none passes one that is still being seen to.
        let sees = async {
            while let Some(said) = heard.recv().await {
                see_to(&cx, &said).await;
                cx.events.hear(said);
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

#[cfg(feature = "mail")]
type Ways = (
    Option<Arc<dyn roka_accounts::Deliver>>,
    Option<roka_mail::Mailer>,
);
#[cfg(not(feature = "mail"))]
type Ways = (Option<Arc<dyn roka_accounts::Deliver>>, Option<()>);

/// How messages about accounts reach people: as the system says, else by mail, where Roka has it.
fn deliverer(app: &mut App, settings: &Settings) -> anyhow::Result<Ways> {
    #[cfg(feature = "mail")]
    {
        let mailer = match (app.mailer.take(), &settings.mail, settings.environment) {
            (Some(mailer), _, _) => Some(mailer),
            (None, Some((url, from)), _) => Some(roka_mail::Mailer::smtp(url, from)?),
            (None, None, crate::Environment::Development) => Some(roka_mail::Mailer::Log),
            (None, None, crate::Environment::Production) => Some(roka_mail::Mailer::None),
        };
        let deliver: Arc<dyn roka_accounts::Deliver> = match &app.deliver {
            Some(deliver) => deliver.clone(),
            None => Arc::new(crate::letters::ByMail),
        };
        Ok((Some(deliver), mailer))
    }
    #[cfg(not(feature = "mail"))]
    {
        let _ = settings;
        Ok((app.deliver.clone(), None))
    }
}

/// The codes people sign in by go out as the notices of this channel do.
struct ByText(Arc<dyn roka_notices::Channel>);

impl roka_accounts::Texts for ByText {
    fn text(&self, tx: &roka_core::Tx, number: &str, words: &str) -> roka_core::Result<()> {
        self.0.text(tx, number, words)
    }
}

/// Where an account gets its mail.
#[cfg(feature = "mail")]
struct AccountMail;

#[cfg(feature = "mail")]
impl roka_mail::Addresses for AccountMail {
    fn mail_of<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        account: roka_core::Id<roka_core::Account>,
    ) -> futures_util::future::BoxFuture<'a, roka_core::Result<Option<(String, Option<String>)>>>
    {
        Box::pin(roka_accounts::address_of_account(db, account))
    }
    fn whose<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        address: &'a str,
    ) -> futures_util::future::BoxFuture<
        'a,
        roka_core::Result<Option<(roka_core::Id<roka_core::Account>, Option<String>)>>,
    > {
        Box::pin(roka_accounts::account_at(db, address))
    }
    fn bounced<'a>(
        &'a self,
        cx: &'a Context,
        account: roka_core::Id<roka_core::Account>,
        address: &'a str,
    ) -> futures_util::future::BoxFuture<'a, roka_core::Result<()>> {
        Box::pin(async move {
            let caller = roka_core::Caller::system("mail");
            let action = roka_core::Action::new("mail.bounced");
            cx.transaction(&caller, &action, |tx| async move {
                // Only where it is still his: he may have given another since.
                let his = roka_accounts::address_of_account(&tx, account).await?;
                if his.is_some_and(|(at, _)| at.eq_ignore_ascii_case(address)) {
                    crate::letters::address_bounced(&tx, address).await?;
                }
                Ok(())
            })
            .await
        })
    }
}
