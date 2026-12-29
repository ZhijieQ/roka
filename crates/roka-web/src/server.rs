use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, ensure};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{MethodFilter, on},
};
use futures_util::future::BoxFuture;
use roka_core::{Action, Caller, Context, Kinds, Origin, Refusal, Result};
use roka_guard::Gate;
use serde_json::Value;
use tokio::sync::{Semaphore, watch};
use tower::ServiceExt;
use tower_http::{
    CompressionLevel,
    compression::{
        CompressionLayer, Predicate as _,
        predicate::{DefaultPredicate, SizeAbove},
    },
    services::{ServeDir, ServeFile},
};

use crate::{
    Brought, Problem, Route, Visit,
    around::{self, origin},
    coming,
    door::Door,
    endpoint::Endpoint,
    limits::{Limits, Lives},
    line,
    module::{Plain, Standard},
};

/// Where the interface is, for who works with its routes from within (the tools of an assistant): the system shares one of these,
/// and the server puts itself in it once it is put together.
#[derive(Default)]
pub struct Served(pub std::sync::OnceLock<std::sync::Weak<Server>>);

impl Served {
    pub fn server(&self) -> Option<Arc<Server>> {
        self.0.get().and_then(std::sync::Weak::upgrade)
    }
}

/// The cookie of a session. The browser keeps it from scripts and from every other site.
pub const COOKIE: &str = "__Host-session";
/// How many answers may be sent live at once.
const MOST_LIVE: usize = 10_000;

/// What a request shows of who is calling.
#[derive(Clone, Copy, Debug)]
pub enum Proof<'a> {
    /// What the cookie of a browser holds.
    Cookie(&'a str),
    /// The token of a device, or the key of a program (`Authorization: Bearer …`).
    Bearer(&'a str),
}

/// Who finds out who is calling.
pub trait Identify: Send + Sync {
    /// 401 for what proves nothing. `seen` says that he is there now: an answer sent live by itself is no sign of him. `himself`: who he
    /// is himself is asked, in whose seat ever he sits.
    fn identify<'a>(
        &'a self,
        cx: &'a Context,
        proof: Proof<'a>,
        origin: Origin,
        seen: bool,
        himself: bool,
    ) -> BoxFuture<'a, Result<Caller>>;
}

/// How the interface is run.
#[derive(Clone, Debug)]
pub struct Settings {
    /// How many requests are worked on at once, and how long another waits for a place.
    pub most_requests: usize,
    pub patience: Duration,
    /// How many requests a second each account, key, or address of somebody not signed in may make, and how many at once.
    pub rate: (u32, u32),
    /// In which a proxy says where a request comes from.
    pub address_header: Option<String>,
    /// Sites of other addresses whose pages may call this one (CORS), with a token: no cookie is ever taken from them.
    pub cors: Vec<String>,
    /// A folder with the built pages. An address that is none of its files and none of a route is for the page to know.
    pub pages: Option<PathBuf>,
    /// A folder of folders, each with the assets/ of the pages of another release: a page that was opened before is still given its
    /// parts, and so is one of a later release that another instance gave.
    pub other_pages: Option<PathBuf>,
    /// The origins these pages may send to besides their own (`https://files.example.com`).
    pub pages_send_to: Vec<String>,
    /// A route that refuses with a code it does not say ([`crate::Route::refuses`]) answers 500: anywhere but in production.
    pub strict: bool,
}

/// Where the built pages are, and the policy they are given with.
#[derive(Clone)]
struct Pages {
    folder: PathBuf,
    others: Option<PathBuf>,
    policy: HeaderValue,
}

pub struct Needed(pub Box<dyn Fn() -> bool + Send + Sync>);
/// What of the requests that come an instance takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    All,
    /// It is not to be sent any more; those that still come are answered.
    Last,
    /// It never took any: it only says how it stands.
    None,
}

pub(crate) struct Ends {
    draining: watch::Receiver<bool>,
    turned_away: watch::Receiver<u64>,
}

impl Ends {
    pub(crate) async fn come(&mut self) {
        tokio::select! {
            _ = self.draining.wait_for(|stops| *stops) => {}
            _ = self.turned_away.changed() => {}
        }
    }
}

/// The interface, put together.
pub struct Server {
    /// What can be done and no route does ([`leads_nowhere`]).
    nowhere: Vec<String>,
    pub(crate) cx: Context,
    pub(crate) identify: Box<dyn Identify>,
    pub(crate) gate: Arc<Gate>,
    /// Room for what is kept of the bodies that are still coming.
    pub(crate) kept: Arc<Semaphore>,
    pub(crate) limits: Limits,
    pub(crate) address_header: Option<String>,
    pub(crate) cors: Arc<Vec<String>>,
    pages: Option<Pages>,
    pub(crate) strict: bool,
    answered: Arc<around::Answered>,
    /// Room for answers sent live, and who has some.
    pub(crate) live: Arc<Semaphore>,
    pub(crate) lives: Arc<Lives>,
    /// Says that the program is to stop.
    pub(crate) draining: watch::Sender<bool>,
    takes: watch::Sender<Takes>,
    turned_away: watch::Sender<u64>,
    endpoints: Vec<Arc<Endpoint>>,
    /// What plain axum routers say of their addresses.
    described: Vec<(&'static str, Value)>,
    /// The modules of the system, beside those Roka puts in itself.
    own: Vec<&'static str>,
    /// What belongs to records and is read of many of them at once.
    pub(crate) rows: Vec<crate::Rows>,
    /// Each with the name it has in the audit.
    routers: Vec<(String, Plain)>,
}

/// Two answer at one address: which they are, for one of them may be Roka's own.
fn twice(at: &str, first: &str, then: &str) -> String {
    format!(
        "{at}: the module {first} answers there, and the module {then} too; one of them needs another address"
    )
}

/// A route ready to answer, and behind it its form, where it has one.
fn with_its_form(module: &str, route: Route, kinds: &Kinds) -> Result<Vec<Endpoint>, String> {
    let mut endpoint = Endpoint::new(module, route)?;
    let mut form = endpoint.its_form()?;
    endpoint.hears_of(kinds)?;
    if let Some(form) = &mut form {
        form.hears_of(kinds)?;
        // What it says that is in the way is what the other is refused with.
        form.options.refuses.clone_from(&endpoint.options.refuses);
    }
    Ok(std::iter::once(endpoint).chain(form).collect())
}

/// What can be done with a record by its kind and that no route does: a page would show it, and nothing would answer.
fn leads_nowhere(endpoints: &[Arc<Endpoint>], kinds: &Kinds) -> Vec<String> {
    let all = endpoints.iter().flat_map(|one| &one.options.does);
    let done: BTreeSet<(&str, &str)> = all.map(|(kind, name)| (*kind, name.as_str())).collect();
    let said = kinds
        .all()
        .flat_map(|kind| (kind.addressed)().into_iter().map(|name| (kind.name, name)));
    said.filter(|one| !done.contains(one))
        .map(|(kind, name)| {
            let (path, does) = (format!("/api/{kind}s/{{id}}"), name.replace('-', "_"));
            format!(
                "a {kind} is said to have {name:?} done to it (Resource::operations), and no route does that: a page would show a button that leads nowhere. Write one of these:\n  \
                 in the routes of its module: operation({path:?}, the function that gives {name:?}, {does})   or .does(…) on the route that does it\n  \
                 where only code does it:     Operation::new({name:?}, …).unaddressed()"
            )
        })
        .collect()
}

impl Server {
    /// Puts the routes of all modules together. What does not fit is a mistake of who wrote them: all of it is told.
    pub fn new(
        cx: Context,
        identify: Box<dyn Identify>,
        settings: Settings,
        modules: Vec<Brought>,
        own: Vec<&'static str>,
    ) -> anyhow::Result<Arc<Self>> {
        let (mut endpoints, mut routers, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
        let mut names = BTreeSet::new();
        let mut addresses = BTreeMap::from([(format!("GET {}", line::AT), "roka")]);
        let (mut described, mut rows) = (Vec::new(), Vec::new());
        for module in modules {
            for one in module.rows {
                let mut one: crate::Rows = one;
                if let Err(why) = crate::codes::of_kinds(&mut one.schema, &cx.kinds) {
                    wrong.push(format!("{} of each {}: {why}", one.name, one.of));
                }
                rows.push(one);
            }
            for route in module.routes {
                let at = route.at();
                match with_its_form(module.name, route, &cx.kinds) {
                    Ok(all) => {
                        for endpoint in all {
                            let at = endpoint.at();
                            if !names.insert(endpoint.action.name.clone()) {
                                wrong.push(format!("{at}: there is another {}; give it a name of its own with .named(…)", endpoint.action.name));
                            }
                            if let Some(first) = addresses.insert(at.clone(), module.name) {
                                wrong.push(twice(&at, first, module.name));
                            }
                            endpoints.push(Arc::new(endpoint));
                        }
                    }
                    Err(why) => wrong.push(format!("{at}: {why}")),
                }
            }
            for (at, mut operation) in module.described {
                if let Some(first) = addresses.insert(at.to_owned(), module.name) {
                    wrong.push(twice(at, first, module.name));
                }
                operation["tags"] = [module.name].as_slice().into();
                described.push((at, operation));
            }
            let name = format!("{}.axum", module.name);
            routers.extend(module.routers.into_iter().map(|one| (name.clone(), one)));
        }
        wrong.extend(crate::openapi::called_the_same(&endpoints, &own));
        ensure!(
            wrong.is_empty(),
            "the routes do not fit together:\n{}",
            wrong.join("\n")
        );
        let pages = settings.pages.map(|folder| {
            let policy = around::of_pages(&settings.pages_send_to)?;
            let others = settings.other_pages;
            anyhow::Ok(Pages {
                folder,
                others,
                policy,
            })
        });
        let pages = pages.transpose()?;
        let server = Arc::new(Self {
            nowhere: leads_nowhere(&endpoints, &cx.kinds),
            answered: cx.shared().unwrap_or_default(),
            cx,
            identify,
            gate: Gate::new(settings.most_requests, settings.patience),
            kept: Arc::new(Semaphore::new(coming::MOST_KEPT)),
            limits: Limits::new(settings.rate),
            address_header: settings.address_header,
            cors: Arc::new(settings.cors),
            pages,
            strict: settings.strict,
            live: Arc::new(Semaphore::new(MOST_LIVE)),
            lives: Arc::default(),
            draining: watch::Sender::new(false),
            takes: watch::Sender::new(Takes::All),
            turned_away: watch::Sender::new(0),
            endpoints,
            described,
            own,
            rows,
            routers,
        });
        if let Ok(served) = server.cx.shared::<Served>() {
            let _ = served.0.set(Arc::downgrade(&server));
        }
        Ok(server)
    }

    /// What lets requests in, and says how many wait.
    pub fn gate(&self) -> Arc<Gate> {
        self.gate.clone()
    }

    /// What a page would show and no route does, each with what to write.
    pub fn nowhere(&self) -> &[String] {
        &self.nowhere
    }

    pub fn endpoints(&self) -> &[Arc<Endpoint>] {
        &self.endpoints
    }

    /// Says that it takes no more, with each answer too, so that its connection is not used again; and ends what is sent live.
    pub fn drain(&self) {
        self.draining.send_replace(true);
    }

    pub fn takes(&self, takes: Takes) {
        self.takes.send_replace(takes);
    }

    /// Ends what is sent live: whoever hears it goes on at another instance.
    pub fn turn_away(&self) {
        self.turned_away.send_modify(|n| *n += 1);
    }

    pub(crate) fn ends(&self) -> Ends {
        Ends {
            draining: self.draining.subscribe(),
            turned_away: self.turned_away.subscribe(),
        }
    }

    /// Whether requests that come are answered at all.
    pub fn answers(&self) -> bool {
        *self.takes.borrow() != Takes::None
    }

    /// The router as [`Server::takes`] has it at each moment.
    fn as_it_takes(self: &Arc<Self>, router: Router) -> Router {
        let through = |State((server, health)): State<(Arc<Self>, Router)>,
                       request: Request,
                       next: Next| async move {
            if server.answers() {
                next.run(request).await
            } else {
                health.oneshot(request).await.into_response()
            }
        };
        let with = (self.clone(), self.health());
        router.layer(from_fn_with_state(with, through))
    }

    /// All of it as one router, which answers as [`Server::takes`] has it at each moment.
    pub fn router(self: &Arc<Self>) -> anyhow::Result<Router> {
        let mut all: Router<Arc<Self>> = Router::new();
        let mut by_path: BTreeMap<&str, Vec<&Arc<Endpoint>>> = BTreeMap::new();
        for endpoint in &self.endpoints {
            by_path.entry(&endpoint.path).or_default().push(endpoint);
        }
        for (path, endpoints) in by_path {
            let mut methods = axum::routing::MethodRouter::new();
            for endpoint in endpoints {
                let filter = MethodFilter::try_from(endpoint.method.clone());
                let filter = filter.with_context(|| endpoint.method.to_string())?;
                let endpoint = endpoint.clone();
                let answer = move |State(server): State<Arc<Self>>, request: Request| async move {
                    endpoint.answer(&server, request).await
                };
                methods = methods.merge(on(filter, answer));
            }
            all = all.route(path, methods);
        }
        let mut all: Router = all
            .method_not_allowed_fallback(|| async {
                Problem::from(Refusal::new(405, "method_not_allowed")).into_response()
            })
            .with_state(self.clone());
        for (name, plain) in &self.routers {
            let through = Through {
                server: self.clone(),
                action: Action {
                    access: plain.access,
                    ..Action::new(name.clone())
                },
                plain: Arc::new(Plain {
                    router: Router::new(),
                    ..plain.clone()
                }),
            };
            all = all.merge(
                plain
                    .router
                    .clone()
                    .layer(from_fn_with_state(through, let_through)),
            );
        }
        let pages = self.pages.clone();
        let all = all.layer(from_fn_with_state(self.clone(), around::place));
        let logged = from_fn_with_state((self.strict, self.answered.clone()), around::logged);
        let nothing = async || Problem::from(Refusal::not_found());
        let asked = all.clone().fallback(nothing).layer(logged.clone());
        let all = all
            .merge(line::router(self, asked))
            .merge(self.health())
            .fallback(move |request: Request| pages_or_nothing(pages, request));
        // Packed as it is sent, so as fast as can be: most of what it saves is saved then.
        let pack = CompressionLayer::new()
            .quality(CompressionLevel::Fastest)
            .compress_when(
                DefaultPredicate::new()
                    .and(SizeAbove::new(1024))
                    .and(around::WhereItMay),
            );
        let all = all
            .layer(pack)
            .layer(from_fn(around::headers))
            .layer(from_fn_with_state(self.clone(), around::leaving))
            .layer(from_fn_with_state(self.cors.clone(), around::cors))
            .layer(logged);
        Ok(self.as_it_takes(all))
    }

    /// Whether the request comes from the page of a site that may call here (APP_CORS_ORIGINS).
    pub(crate) fn lists(&self, headers: &HeaderMap) -> bool {
        let site = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        site.is_some_and(|site| self.cors.iter().any(|s| s == site))
    }

    /// How it stands, for who runs it: whether it lives, and whether it is ready.
    pub fn health(self: &Arc<Self>) -> Router {
        let server = self.clone();
        let ready = move || async move { server.ready() };
        Router::new()
            .route("/readyz", axum::routing::get(ready))
            .route("/healthz", axum::routing::get(|| async { "ok" }))
    }

    /// Whether requests are to be sent here: the database is there, what other instances change is heard, and the program is not
    /// about to stop. Both are known by the connection this instance listens on, which is over within seconds of the database
    /// being gone: whoever asks costs the database nothing, and takes no connection from who has something to do. The copy for
    /// reports does not count: without it a report reads the database itself.
    pub fn is_ready(&self) -> bool {
        self.unready().is_none()
    }

    fn unready(&self) -> Option<&'static str> {
        let has_all = !*self.draining.borrow()
            && self.cx.events.hears()
            && (self.cx.shared::<Needed>()).map_or(true, |needed| (needed.0)());
        if !has_all {
            return Some("not_ready");
        }
        (*self.takes.borrow() == Takes::Last).then_some("requests_off")
    }

    fn ready(&self) -> Response {
        match self.unready() {
            None => "ok".into_response(),
            Some(code) => Problem::from(Refusal::new(503, code)).into_response(),
        }
    }

    /// Who is calling: 401 where what he shows proves nothing, nobody where he shows nothing.
    pub(crate) async fn caller(
        &self,
        headers: &HeaderMap,
        origin: Origin,
        seen: bool,
        himself: bool,
    ) -> Result<Caller> {
        let key = headers.get(header::AUTHORIZATION).map(|said| {
            let said = said.to_str().ok()?;
            let (kind, key) = said.split_once(' ')?;
            kind.eq_ignore_ascii_case("bearer").then_some(key.trim())
        });
        let proof = match key {
            Some(Some(key)) => Some(Proof::Bearer(key)),
            // Something else than a key was shown; it is not taken for somebody who shows nothing.
            Some(None) => None,
            None => match around::cookie(headers, COOKIE) {
                Some(session) => Some(Proof::Cookie(session)),
                None => return Ok(Caller::anonymous(origin)),
            },
        };
        let shown = proof.map(|proof| match proof {
            Proof::Cookie(shown) | Proof::Bearer(shown) => shown,
        });
        if seen {
            self.limits.looks_at(&origin, shown.unwrap_or_default())?;
        }
        let found = match proof {
            Some(proof) => {
                self.identify
                    .identify(&self.cx, proof, origin.clone(), seen, himself)
                    .await
            }
            None => Err(Refusal::not_signed_in().into()),
        };
        // What proves nothing counts against where it comes from.
        match &found {
            Ok(_) => self.limits.was_right(shown.unwrap_or_default()),
            Err(error) if seen && error.refusal().is_some() => self.limits.was_wrong(&origin)?,
            Err(_) => {}
        }
        found
    }
}

/// The page that an address belongs to where there is no file of that name.
async fn page_above(folder: &Path, at: &str) -> PathBuf {
    let first = at.trim_start_matches('/').split('/').next().unwrap_or("");
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !first.is_empty() && first.chars().all(plain) {
        let own = folder.join(first).join("index.html");
        if tokio::fs::metadata(&own).await.is_ok_and(|m| m.is_file()) {
            return own;
        }
    }
    folder.join("index.html")
}

/// The folder of the pages of this release, or that of another which has the part that is asked for and this one has not.
async fn with_the_part(own: PathBuf, others: &Path, at: &str) -> PathBuf {
    let part = Path::new(at.trim_start_matches('/'));
    let there = async |folder: &Path| {
        let found = tokio::fs::metadata(folder.join(part)).await;
        found.is_ok_and(|one| one.is_file())
    };
    let plain = |one| matches!(one, std::path::Component::Normal(_));
    if !part.components().all(plain) || there(&own).await {
        return own;
    }
    let Ok(mut all) = tokio::fs::read_dir(others).await else {
        return own;
    };
    while let Ok(Some(one)) = all.next_entry().await {
        if there(&one.path()).await {
            return one.path();
        }
    }
    own
}

/// A file of the pages; where there is none, the page itself, which knows its own addresses. What begins with /api/ is none.
/// Pages of another kind may lie in a folder of their own beside them: an address beneath it is theirs, and never brings the others.
async fn pages_or_nothing(pages: Option<Pages>, request: Request) -> Response {
    let reads = [Method::GET, Method::HEAD].contains(request.method());
    let page = pages.filter(|_| reads && !request.uri().path().starts_with("/api/"));
    let Some(Pages {
        mut folder,
        others,
        policy,
    }) = page
    else {
        return Problem::from(Refusal::not_found()).into_response();
    };
    // Files under assets/ have a print of what is in them in their name: they never change, and one that is gone is gone.
    let stays = request.uri().path().starts_with("/assets/");
    if stays && let Some(others) = others {
        folder = with_the_part(folder, &others, request.uri().path()).await;
    }
    // As the build packed them, where it did.
    let files = ServeDir::new(&folder)
        .precompressed_br()
        .precompressed_gzip();
    let found = if stays {
        files
            .oneshot(request)
            .await
            .map(IntoResponse::into_response)
    } else {
        let page = page_above(&folder, request.uri().path()).await;
        let files = files.fallback(ServeFile::new(page).precompressed_br().precompressed_gzip());
        files
            .oneshot(request)
            .await
            .map(IntoResponse::into_response)
    };
    let mut response = match found {
        Ok(response) => response,
        Err(never) => match never {},
    };
    if response.status().is_success() {
        response.extensions_mut().insert(crate::around::MayPack);
    }
    // A page asked again answers "not modified" without a type of its own, and the browser keeps the headers of that answer with
    // what it has: how long it is kept and the page's policy go with it, or it is not kept, and its scripts are refused.
    if response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED {
        let how = if stays {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(how));
    }
    if !stays {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}

#[derive(Clone)]
struct Through {
    server: Arc<Server>,
    action: Action,
    /// Who it is for, without what answers.
    plain: Arc<Plain>,
}

/// What stands before a plain axum router: who is calling and whether he is let in, and whether a write comes from our own pages.
async fn let_through(State(through): State<Through>, request: Request, next: Next) -> Response {
    let Through {
        server,
        action,
        plain,
    } = through;
    let (mut parts, body) = request.into_parts();
    let origin = origin(&server, &parts);
    let to_any_site = plain.standard == Some(Standard::ForPrograms);
    if to_any_site && around::is_before(&parts.method, &parts.headers) {
        return around::from_any_site(StatusCode::NO_CONTENT.into_response());
    }
    let challenge = plain.challenge.as_deref();
    let visit = async {
        let caller = if plain.standard.is_some() {
            let nobody = Caller::anonymous(origin);
            server.limits.take(&nobody)?;
            nobody
        } else {
            let stands = Door {
                reads: [Method::GET, Method::HEAD, Method::OPTIONS].contains(&parts.method),
                before_second_factor: plain.before_second_factor,
                while_looking: false,
                as_himself: plain.as_himself,
                for_guests: plain.for_guests,
                confirmed: false,
                assistants: challenge.is_some(),
                // What an assistant asks for behind its door is judged there, each by itself.
                always: plain.always || challenge.is_some(),
                everywhere: !plain.scoped,
                action: &action,
            };
            stands.opens(&server, &parts.headers, origin, true).await?
        };
        let coming = parts.extensions.get();
        Ok(Visit::new(coming, server.cx.clone(), caller, action))
    };
    let mut response = match visit.await {
        Ok(visit) => {
            parts.extensions.insert(visit.clone());
            let response = next.run(Request::from_parts(parts, body)).await;
            match visit.check_weighed() {
                Err(error) if !refuses(response.status()) => Problem(error).into_response(),
                _ => response,
            }
        }
        Err(error) => Problem(error).into_response(),
    };
    if response.status() == StatusCode::UNAUTHORIZED
        && let Some(said) = challenge.and_then(|said| HeaderValue::from_str(said).ok())
    {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, said);
    }
    if to_any_site {
        return around::from_any_site(response);
    }
    response
}

/// It says no, or that something went wrong: nothing was given away.
fn refuses(status: StatusCode) -> bool {
    status.is_client_error() || status.is_server_error()
}

/// What an OpenAPI description is made of.
impl Server {
    pub fn describe(&self, title: &str, version: &str) -> Value {
        crate::openapi::openapi(
            title,
            version,
            &self.endpoints,
            &self.described,
            &self.own,
            &self.cx.kinds,
        )
    }

    /// The modules of the system, beside those Roka puts in itself.
    pub fn own(&self) -> &[&'static str] {
        &self.own
    }

    /// What can be asked of the system: each with its method, its address and who may, in the order of the modules.
    pub fn operations(&self) -> impl Iterator<Item = (&str, &str, &Action)> {
        self.endpoints
            .iter()
            .map(|e| (e.method.as_str(), e.path.as_str(), &e.action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_of_the_pages_is_sent_as_the_build_packed_it() {
        let folder = std::env::temp_dir().join(format!("roka-pages-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("assets")).unwrap();
        std::fs::create_dir_all(folder.join("practice")).unwrap();
        std::fs::create_dir_all(folder.join("others/v1/assets")).unwrap();
        for (file, is) in [
            ("practice/index.html", "page beneath"),
            ("index.html", "page"),
            ("index.html.br", "packed page"),
            ("assets/a.js", "script"),
            ("assets/a.js.br", "packed script"),
            ("others/v1/assets/b.js", "script of before"),
        ] {
            std::fs::write(folder.join(file), is).unwrap();
        }
        let policy = around::of_pages(&["https://files.example.com".to_owned()]).unwrap();
        let pages = Pages {
            folder: folder.clone(),
            others: Some(folder.join("others")),
            policy,
        };
        let ask = async |at: &str, takes: &str| {
            let request = Request::get(at)
                .header("accept-encoding", takes)
                .body(axum::body::Body::empty())
                .unwrap();
            let got = pages_or_nothing(Some(pages.clone()), request).await;
            let how = got.headers().get("content-encoding").cloned();
            if let Some(policy) = got.headers().get("content-security-policy") {
                let policy = policy.to_str().unwrap();
                assert!(policy.contains("connect-src 'self' https://files.example.com;"));
            }
            let all = axum::body::to_bytes(got.into_body(), 100).await.unwrap();
            (how.is_some(), String::from_utf8(all.to_vec()).unwrap())
        };
        let packed = |what: &str| (true, format!("packed {what}"));
        assert_eq!(ask("/assets/a.js", "gzip, br").await, packed("script"));
        assert_eq!(ask("/orders/7", "br").await, packed("page"));
        assert_eq!(ask("/assets/a.js", "gzip").await, (false, "script".into()));
        let before = (false, "script of before".into());
        assert_eq!(ask("/assets/b.js", "").await, before);
        assert_eq!(ask("/assets/c.js", "").await, (false, String::new()));
        // What lies beneath a folder with a page of its own is of that page, and not of the one above it.
        let beneath = || (false, "page beneath".into());
        assert_eq!(ask("/practice/", "").await, beneath());
        assert_eq!(ask("/practice/people/7", "").await, beneath());
        assert_eq!(ask("/practices/7", "").await, (false, "page".into()));
        assert_eq!(ask("/../practice", "").await, (false, "page".into()));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
