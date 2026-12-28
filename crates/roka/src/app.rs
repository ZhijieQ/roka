use std::{process::ExitCode, sync::Arc, time::Duration};

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use roka_accounts::Deliver;
use roka_core::Shared;
use roka_database::Set;
use roka_web::Module;

use crate::{
    EnvSetting,
    commands::{self, Begun},
};

/// Makes one who vouches for people here out of the settings; none where the deployment does without.
pub(crate) type LoginOf = fn(&crate::Settings) -> anyhow::Result<Option<roka_accounts::Elsewhere>>;

/// Puts what was made beside the rest that is shared.
pub(crate) type Put = Box<dyn FnOnce(&mut Shared) + Send>;
/// Makes one of those ([`App::share_made`]).
pub(crate) type Make =
    Box<dyn FnOnce(Making) -> BoxFuture<'static, anyhow::Result<Put>> + Send + Sync>;

/// How long the making of one may take.
const MADE_WITHIN: Duration = Duration::from_secs(60);

/// What there is to make something of at the start ([`App::share_made`]).
#[derive(Clone)]
pub struct Making {
    pub(crate) settings: crate::Settings,
    pub(crate) shared: Shared,
}

impl std::fmt::Debug for Making {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Making").finish_non_exhaustive()
    }
}

impl Making {
    /// What the deployment says of a setting that was put in ([`App::setting`]); none where it says nothing.
    pub fn setting(&self, setting: &EnvSetting) -> Option<&str> {
        self.settings.get(setting)
    }
    /// All settings, Roka's too.
    pub fn settings(&self) -> &crate::Settings {
        &self.settings
    }
    /// Something shared by its type: of Roka, by [`App::share`], or made before this one.
    pub fn shared<T: Send + Sync + 'static>(&self) -> roka_core::Result<Arc<T>> {
        self.shared.get()
    }
}

/// A system, as it is put together: `App::new(..).migrations(..).module(..).run()`.
pub struct App {
    pub(crate) name: &'static str,
    pub(crate) version: &'static str,
    pub(crate) migrations: Vec<Set>,
    pub(crate) modules: Vec<Module>,
    pub(crate) settings: Vec<EnvSetting>,
    pub(crate) shared: Shared,
    pub(crate) made: Vec<Make>,
    /// What it says to whoever chose no language and asked for none it knows, where APP_LANGUAGE says nothing.
    pub(crate) language: &'static str,
    pub(crate) words: Vec<&'static str>,
    #[cfg(feature = "mail")]
    pub(crate) mailer: Option<roka_mail::Mailer>,
    pub(crate) deliver: Option<Arc<dyn Deliver>>,
    pub(crate) channels: Vec<Arc<dyn roka_notices::Channel>>,
    pub(crate) notice_defaults: roka_notices::Defaults,
    pub(crate) troubles: crate::watch::Shown,
    /// Settings this system wants otherwise where nobody set them: name, value, whether the value fits.
    pub(crate) usual: Vec<(&'static str, serde_json::Value, bool)>,
    pub(crate) proved: Vec<&'static str>,
    /// The systems outside it calls at addresses its deployment sets.
    pub(crate) partners: Vec<crate::partners::Partner>,
    pub(crate) outside: Vec<crate::outside::Own>,
    #[cfg(feature = "sources")]
    pub(crate) sources: Vec<roka_sources::Joined>,
    #[cfg(feature = "programs")]
    pub(crate) beside: Vec<crate::beside::Beside>,
    pub(crate) simulates: std::collections::BTreeMap<&'static str, crate::partners::Simulates>,
    /// Who else vouches for people here, beside those of APP_OIDC.
    pub(crate) logins: Vec<LoginOf>,
    #[cfg(feature = "streams")]
    pub(crate) ears: Vec<roka_streams::Ear>,
    #[cfg(feature = "files")]
    pub(crate) files: Option<fn(&mut roka_files::Files)>,
    #[cfg(feature = "streams")]
    pub(crate) streams: Option<roka_streams::Kept>,
    pub(crate) commands: Vec<Command>,
    /// What its programs are to tell, for a command that ends before the background would.
    pub(crate) begun: Begun,
    pub(crate) seeds: Vec<crate::seed::Seed>,
    pub(crate) prepared: Vec<crate::seed::Prepared>,
    #[cfg(feature = "graphql")]
    pub(crate) graphql: Option<roka_graphql::Graphql>,
    #[cfg(feature = "grpc")]
    pub(crate) grpc: Option<roka_grpc::Grpc>,
    /// Who may read the description of the interface where the program runs, in production too.
    pub(crate) interface: Option<roka_core::Access>,
    #[cfg(feature = "hooks")]
    pub(crate) inbound: Vec<roka_hooks::Inbound>,
    #[cfg(feature = "directory")]
    pub(crate) directories: Vec<Arc<dyn roka_directory::Directory>>,
}

/// A command of the system's own, beside Roka's: `backup now`. `usage` begins with its name; `run` is given the system and what
/// follows the name, and makes a [`crate::Program`] of it where it needs one.
#[derive(Clone, Copy)]
pub struct Command {
    pub usage: &'static str,
    pub about: &'static str,
    pub run: fn(App, Vec<String>) -> futures_util::future::BoxFuture<'static, anyhow::Result<()>>,
}

/// Of the system, what a module needs beside its routes ([`WithApp`]).
type Needs = Box<dyn FnOnce(App) -> App + Send + Sync>;

/// All of a module in one place: what it needs of the system it is put into comes with it.
/// `Module::new("orders").routes([…]).with_app(|app| app.migrations(migrations!("migrations")).words(include_str!("../told.json")))`.
pub trait WithApp {
    /// Done to the system as the module is put in ([`App::module`]), before what comes after it.
    #[must_use]
    fn with_app(self, needs: impl FnOnce(App) -> App + Send + Sync + 'static) -> Self;
}

impl WithApp for Module {
    fn with_app(self, needs: impl FnOnce(App) -> App + Send + Sync + 'static) -> Self {
        let needs: Needs = Box::new(needs);
        self.of_system(Box::new(needs))
    }
}

/// The first that is there twice.
fn twice<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut there = std::collections::BTreeSet::new();
    names.into_iter().find(|name| !there.insert(*name))
}

impl Command {
    pub fn name(&self) -> &'static str {
        self.usage.split_whitespace().next().unwrap_or_default()
    }
}

impl App {
    /// What it is called (in letters, in the log, in the OpenAPI description) and its version.
    pub fn new(name: &'static str, version: &'static str) -> Self {
        Self {
            name,
            version,
            migrations: Vec::new(),
            modules: Vec::new(),
            settings: Vec::new(),
            shared: Shared::default(),
            made: Vec::new(),
            language: "en",
            words: Vec::new(),
            #[cfg(feature = "mail")]
            mailer: None,
            deliver: None,
            channels: Vec::new(),
            notice_defaults: roka_notices::Defaults::default(),
            troubles: crate::watch::Shown::default(),
            usual: Vec::new(),
            proved: Vec::new(),
            partners: Vec::new(),
            outside: Vec::new(),
            #[cfg(feature = "sources")]
            sources: Vec::new(),
            #[cfg(feature = "programs")]
            beside: Vec::new(),
            simulates: std::collections::BTreeMap::new(),
            logins: Vec::new(),
            #[cfg(feature = "streams")]
            ears: Vec::new(),
            #[cfg(feature = "files")]
            files: None,
            #[cfg(feature = "streams")]
            streams: None,
            commands: Vec::new(),
            begun: Begun::default(),
            seeds: Vec::new(),
            prepared: Vec::new(),
            #[cfg(feature = "graphql")]
            graphql: None,
            #[cfg(feature = "grpc")]
            grpc: None,
            interface: None,
            #[cfg(feature = "hooks")]
            inbound: Vec::new(),
            #[cfg(feature = "directory")]
            directories: Vec::new(),
        }
    }

    /// A command of the system's own, on the command line beside Roka's.
    #[must_use]
    pub fn command(mut self, command: Command) -> Self {
        self.commands.push(command);
        self
    }

    /// What a new database is filled with to look at, by the command `seed <name>`: people who do things by the interface, as
    /// they would (`Seeding`). Several of one name are done one after the other, in the order they were put in: each module adds
    /// what its people did, and finds what the ones before kept for it ([`crate::Seeding::kept`]). `.seed("demo", |seed| async move { let ann = seed.person("ann").await?; … Ok(()) })`.
    #[must_use]
    pub fn seed<Fut>(
        mut self,
        name: &'static str,
        does: impl Fn(crate::Seeding) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = roka_core::Result<()>> + Send + 'static,
    {
        let does = Arc::new(move |seeding| -> BoxFuture<'static, _> { Box::pin(does(seeding)) });
        self.seeds.push(crate::seed::Seed { name, does });
        self
    }

    /// What a system for trying is filled with by the command `seed <name>`, written down record by record with the numbers they have: the
    /// same data is in use elsewhere, and both know one by its number. All parts of one name go in in one transaction, in the order they
    /// were put in, without anybody being told; when the system is reset they are put in anew. `now` is the moment it was written for: all
    /// of it is moved by whole weeks to the week it is put in ([`crate::Putting::moment`]).
    #[must_use]
    pub fn prepared<Fut>(
        mut self,
        name: &'static str,
        now: jiff::Timestamp,
        puts: impl Fn(crate::Putting) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = roka_core::Result<()>> + Send + 'static,
    {
        let puts = Arc::new(move |putting| -> BoxFuture<'static, _> { Box::pin(puts(putting)) });
        self.prepared
            .push(crate::seed::Prepared { name, now, puts });
        self
    }

    /// The tables its modules keep when the system is reset ([`Module::keeps`]).
    pub(crate) fn keeps(&self) -> Vec<&'static str> {
        let all = self.modules.iter().flat_map(|one| &one.brought().keeps);
        all.copied().collect()
    }

    /// The tables of the system: `migrations!("migrations")`. They run after Roka's own, in the order they are given.
    #[must_use]
    pub fn migrations(mut self, migrations: Set) -> Self {
        self.migrations.push(migrations);
        self
    }

    /// A part of the system, with all it brings ([`WithApp`]).
    #[must_use]
    pub fn module(mut self, mut module: Module) -> Self {
        for needs in module.takes_of_system() {
            if let Ok(needs) = needs.downcast::<Needs>() {
                self = needs(self);
            }
        }
        self.modules.push(module);
        self
    }

    /// The commands of the system's own.
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    /// What two parts of the system both brought, where only one can be meant.
    pub(crate) fn fits_together(&self) -> anyhow::Result<()> {
        let own = self.commands.iter().map(Command::name);
        if let Some(name) = twice(commands::names().into_iter().chain(own)) {
            anyhow::bail!("two commands are called {name}");
        }
        if let Some(name) = twice(self.partners.iter().map(|one| one.name)) {
            anyhow::bail!("the partner {name} is put in twice");
        }
        let partners = self.partners.iter().map(|one| one.name);
        let partners: std::collections::BTreeSet<_> = partners.collect();
        if let Some(name) = self.simulates.keys().find(|name| !partners.contains(*name)) {
            anyhow::bail!("{name} is simulated, and is no partner: App::partner");
        }
        if let Some(name) = twice(self.settings.iter().map(|one| one.name)) {
            anyhow::bail!("two parts of the system bring the setting {name}");
        }
        for one in &self.prepared {
            if self.seeds.iter().any(|seed| seed.name == one.name) {
                anyhow::bail!(
                    "the seed {} is both done by its people and written down: one of the two",
                    one.name
                );
            }
            let first = self.prepared.iter().find(|other| other.name == one.name);
            if first.is_some_and(|first| first.now != one.now) {
                anyhow::bail!(
                    "the parts of the seed {} are written for different moments",
                    one.name
                );
            }
        }
        Ok(())
    }

    /// A setting of the system's own, read and checked with Roka's.
    #[must_use]
    pub fn setting(mut self, setting: EnvSetting) -> Self {
        self.settings.push(setting);
        self
    }

    /// Somebody else who vouches for people here and has a way of its own for it ([`roka_accounts::Vouches`]): it gets its button
    /// where one signs in, its two addresses, and people are tied to it, as with those of APP_OIDC, which need none of this. `of`
    /// makes it out of the settings the system added for it; none where they are not set.
    #[must_use]
    pub fn login(mut self, of: LoginOf) -> Self {
        self.logins.push(of);
        self
    }

    /// Something every handler can have by its type: `tx.shared::<T>()`.
    #[must_use]
    pub fn share<T: Send + Sync + 'static>(mut self, it: T) -> Self {
        self.shared.add(Arc::new(it));
        self
    }

    /// The same for what is made of the settings of the deployment, or takes a while: a client that knows its other side by a key of
    /// its own, a list read from a file. It is made once at the start, before anything is answered, in the order they are put in;
    /// where it cannot be, the program does not start: `App::share_made(|with| async move { Wecom::new(with.setting(&KEY)) })`.
    #[must_use]
    pub fn share_made<T, Fut>(
        mut self,
        make: impl FnOnce(Making) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        T: Send + Sync + 'static,
        Fut: Future<Output = roka_core::Result<T>> + Send + 'static,
    {
        self.made.push(Box::new(move |with| {
            Box::pin(async move {
                let made = tokio::time::timeout(MADE_WITHIN, make(with))
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("it takes too long").into()));
                let it = made
                    .map_err(roka_core::Error::into_anyhow)
                    .with_context(|| format!("make the {}", std::any::type_name::<T>()))?;
                let put: Put = Box::new(move |shared: &mut Shared| shared.add(Arc::new(it)));
                Ok(put)
            })
        }));
        self
    }

    /// What the program says to people: by key, the text in each language (`zh`, `pt-BR`), as JSON:
    /// `{"orders.paid": {"en": "Your order {order} is paid.", "zh": "你的订单 {order} 已付款。"}}`. Under a key of Roka's
    /// (`roka.letter.recover.subject`) it stands in the place of Roka's own. Each person gets them in the language of his account, else of his
    /// request, else of the deployment (APP_LANGUAGE).
    #[must_use]
    pub fn words(mut self, texts: &'static str) -> Self {
        self.words.push(texts);
        self
    }

    /// The language it speaks where nobody chose one and the deployment says none (APP_LANGUAGE): that of its pages. English where
    /// this is not said.
    #[must_use]
    pub fn language(mut self, language: &'static str) -> Self {
        self.language = language;
        self
    }

    /// Where mail goes, instead of what the settings say: a test keeps it.
    #[cfg(feature = "mail")]
    #[must_use]
    pub fn mailer(mut self, mailer: roka_mail::Mailer) -> Self {
        self.mailer = Some(mailer);
        self
    }

    /// What is taken of the files people send, where that is not what is usual: how large, of which types, how pictures are kept.
    /// `App::files(|files| files.largest_in_one = 30 << 20)`.
    #[cfg(feature = "files")]
    #[must_use]
    pub fn files(mut self, set: fn(&mut roka_files::Files)) -> Self {
        self.files = Some(set);
        self
    }

    /// Whom others are told by and heard from, instead of what the settings say: a test keeps it.
    #[cfg(feature = "streams")]
    #[must_use]
    pub fn streams(mut self, kept: roka_streams::Kept) -> Self {
        self.streams = Some(kept);
        self
    }

    /// Lets what the system answers be asked in GraphQL too, at `/api/graphql`: several addresses at once, of each answer only what is
    /// wanted, by the same rules. What there is to ask for is told to whom the interface is ([`App::interface`]).
    #[cfg(feature = "graphql")]
    #[must_use]
    pub fn graphql(mut self, how: roka_graphql::Graphql) -> Self {
        self.graphql = Some(how);
        self
    }

    /// Lets the addresses of the system be called in gRPC too, on the same port by HTTP/2 without TLS: a service for each module, by
    /// the rules of each address. The `.proto` is written by the command `proto` and goes with the code; a program whose routes say
    /// something else does not begin. It is told, at `/api/grpc.proto` and by reflection, to whom the interface is
    /// ([`App::interface`]).
    #[cfg(feature = "grpc")]
    #[must_use]
    pub fn grpc(mut self, how: roka_grpc::Grpc) -> Self {
        self.grpc = Some(how);
        self
    }

    /// Who may read the description of the interface at `/api/openapi` (a page) and `/api/openapi.json`: in development everybody may,
    /// in production nobody unless the system says who.
    #[must_use]
    pub fn interface(mut self, access: impl Into<roka_core::Access>) -> Self {
        self.interface = Some(access.into());
        self
    }

    /// A way out for notices beside the inbox and mail: a messenger, a telephone. Each person chooses which he wants for what.
    #[must_use]
    pub fn channel(mut self, channel: Arc<dyn roka_notices::Channel>) -> Self {
        self.channels.push(channel);
        self
    }

    /// The ways out a sort of notice goes by for whoever has not chosen where else he is told: `("order_shipped", &["mail"])`.
    /// Once somebody chooses, his choice is all; a way that is not there is refused when the program starts.
    #[must_use]
    pub fn notices_by_default(mut self, kind: &'static str, channels: &[&'static str]) -> Self {
        self.notice_defaults
            .ways
            .entry(kind)
            .or_default()
            .extend_from_slice(channels);
        self
    }

    /// Where the pages of the system show how it is, `"/watch"`, and where they show more of some of what is watched, by its name:
    /// `("roka.watch.stopped", "/tasks")`. Whoever is told that something is wrong gets there by it.
    #[must_use]
    pub fn troubles_at(
        mut self,
        page: &str,
        of: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> Self {
        let of = of.into_iter().map(|(name, at)| (name, at.to_owned()));
        self.troubles.at = Some(page.to_owned());
        self.troubles.of.extend(of);
        self
    }

    /// A system outside called at the address a setting of the deployment gives ([`crate::partners`]): its settings become the
    /// system's, and `roka::partners::ask` reaches it. Two of one name do not start.
    #[must_use]
    pub fn partner(mut self, partner: crate::partners::Partner) -> Self {
        let others = partner.others.iter().map(|(_, setting)| *setting);
        self.settings
            .extend([partner.address].into_iter().chain(others));
        if let Some((key, _)) = partner.key
            && !self.settings.iter().any(|s| s.name == key.name)
        {
            self.settings.push(key);
        }
        self.partners.push(partner);
        self
    }

    #[must_use]
    pub fn simulates<Fut>(
        mut self,
        partner: &'static str,
        answers: impl Fn(crate::partners::Asked) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<http::Response<bytes::Bytes>, roka_calls::No<String>>>
            + Send
            + 'static,
    {
        let answers: crate::partners::Simulates = Arc::new(move |asked| Box::pin(answers(asked)));
        self.simulates.insert(partner, answers);
        self
    }

    #[must_use]
    pub fn outside(mut self, own: crate::outside::Own) -> Self {
        self.settings.push(own.address);
        self.settings.extend(own.key);
        self.outside.push(own);
        self
    }

    #[cfg(feature = "sources")]
    #[must_use]
    pub fn source(mut self, source: impl Into<roka_sources::Joined>) -> Self {
        let source = source.into();
        let about = source.about();
        let setting = EnvSetting::new(about.setting, about.says);
        self.settings.push(setting.secret().optional());
        self.sources.push(source);
        self
    }

    /// A program beside this one that tasks run ([`crate::programs`]): its setting becomes the system's.
    #[cfg(feature = "programs")]
    #[must_use]
    pub fn program(self, program: crate::programs::Program) -> Self {
        self.setting(program.at)
    }

    /// A program that is there beside this one for as long as it is needed ([`crate::beside`]): the settings it goes by become the
    /// system's.
    #[cfg(feature = "programs")]
    #[must_use]
    pub fn beside(mut self, beside: crate::beside::Beside) -> Self {
        for one in std::iter::once(&beside.at).chain(beside.env) {
            if !self.settings.iter().any(|known| known.name == one.name) {
                self.settings.push(*one);
            }
        }
        self.beside.push(beside);
        self
    }

    /// What a setting is in this system where nobody set it, instead of what it is of itself: a setting of Roka's this system wants
    /// otherwise from the start (`notices.warm_after_days` a year). Who runs it still sets it as he likes; one that does not fit what
    /// the setting allows, or that no module has, does not start.
    #[must_use]
    pub fn usual<T>(mut self, setting: &'static roka_core::Setting<T>, value: T) -> Self
    where
        roka_core::Setting<T>: roka_core::AnySetting,
        T: serde::Serialize,
    {
        let value = serde_json::to_value(&value).unwrap_or_default();
        let fits = roka_core::AnySetting::faults(setting, &value).is_empty();
        self.usual.push((setting.name, value, fits));
        self
    }

    /// What of the audit this system would have proved, by the names of its kinds of records and of `roka::core::proof::GROUPS`: the pages
    /// say so beside each, and who runs it chooses.
    #[must_use]
    pub fn suggests_proof(mut self, what: &[&'static str]) -> Self {
        self.proved.extend(what);
        self
    }

    /// Quiet hours a sort of notice keeps for whoever has set none of his own, by the clock he is told moments by: from
    /// 22:00 to 07:00 it goes into the inbox alone, and out in the morning. Who set his own goes by his.
    #[must_use]
    pub fn quiet_by_default(
        mut self,
        kind: &'static str,
        from: jiff::civil::Time,
        to: jiff::civil::Time,
    ) -> Self {
        self.notice_defaults.quiet.insert(kind, (from, to));
        self
    }

    /// Listens to a topic of the system by which others are told (APP_STREAMS_URL).
    #[cfg(feature = "streams")]
    #[must_use]
    pub fn hear(mut self, ear: roka_streams::Ear) -> Self {
        self.ears.push(ear);
        self
    }

    /// Another system that sends here (`POST /api/inbound/{name}`): how it is seen to be from it, and what is done with what it
    /// sends, as the account the people who run the system choose for it.
    #[cfg(feature = "hooks")]
    #[must_use]
    pub fn inbound(mut self, inbound: roka_hooks::Inbound) -> Self {
        self.inbound.push(inbound);
        self
    }

    #[cfg(feature = "directory")]
    #[must_use]
    pub fn directory(mut self, directory: Arc<dyn roka_directory::Directory>) -> Self {
        self.directories.push(directory);
        self
    }

    /// How messages about accounts reach people, instead of mail: a message to a telephone, the way of a messenger.
    #[must_use]
    pub fn deliver(mut self, deliver: Arc<dyn Deliver>) -> Self {
        self.deliver = Some(deliver);
        self
    }

    /// The settings the system adds.
    pub fn own_settings(&self) -> &[EnvSetting] {
        &self.settings
    }

    /// Does what the command line says: `serve` where it says nothing, `help` for what there is.
    pub fn run(self) -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match commands::run(self, &args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                ExitCode::FAILURE
            }
        }
    }
}
