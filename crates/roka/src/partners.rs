//! Another system the program calls at an address the deployment sets (a carrier, a payment provider, a text-message service):
//! said once as a `Partner`, put in with `App::partner`, called with `roka::partners::ask`, or `post` where it is JSON there and
//! back: by a task, or in a request by its [`Visit`], where somebody waits for the answer. Each has a breaker and a time a call may
//! take (the `Side` of roka-calls), its trace goes along, and whoever calls says what it does to it to be asked the same twice
//! ([`Twice`]). The answer is told apart: a refusal waits for a person, what was not done is tried again later, and what is not
//! known to be done is tried again only where that does no harm. One without an address set is refused at once (`<its
//! setting>_not_set`): nothing gets better by waiting.

use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use bytes::Bytes;
use futures_util::{StreamExt as _, future::BoxFuture};
use http::{HeaderName, HeaderValue, Request, Response, header};
pub use roka_calls::{Body, No, Twice, usual};
use roka_calls::{Failed, Side};
use roka_core::{
    Context, Error, Refusal, Result,
    outside::{self, Answers, Leads, Way},
    refuse,
};
use roka_tasks::Job;
use roka_web::Visit;
use serde_json::Value;

use crate::{EnvSetting, Settings};

/// A system outside at a fixed address: `Partner::new("payments", PAYMENTS_URL).key(OUR_KEY)`.
#[derive(Clone, Copy, Debug)]
pub struct Partner {
    /// What its breaker, its trace and its metrics are called.
    pub name: &'static str,
    /// The setting of the deployment that says where it is (optional: unset, its calls wait for a person).
    pub address: EnvSetting,
    /// Other hosts of the same one, each with its setting ([`Partner::also`]).
    pub others: &'static [(&'static str, EnvSetting)],
    /// The setting that holds what it knows us by, and how it is shown; none: nothing is sent.
    pub key: Option<(EnvSetting, Shown)>,
    /// How long one call may take.
    pub within: Duration,
    /// How many bytes of an answer are taken.
    pub most: usize,
    pub before_sign_in: bool,
}

/// How what a partner knows us by goes with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// `Authorization: Bearer …`.
    Bearer,
    /// In a header of this name.
    In(&'static str),
    /// Not at all: whoever makes the request signs it by it ([`access`]).
    Kept,
}

impl Partner {
    pub const fn new(name: &'static str, address: EnvSetting) -> Self {
        Self {
            name,
            address,
            others: &[],
            key: None,
            within: Duration::from_secs(10),
            most: 16 << 20,
            before_sign_in: false,
        }
    }
    /// Sent with every request as a bearer token.
    #[must_use]
    pub const fn key(self, key: EnvSetting) -> Self {
        Self {
            key: Some((key, Shown::Bearer)),
            ..self
        }
    }
    /// Sent with every request in this header (`x-api-key`).
    #[must_use]
    pub const fn key_in(self, header: &'static str, key: EnvSetting) -> Self {
        Self {
            key: Some((key, Shown::In(header))),
            ..self
        }
    }
    /// Never sent: requests are signed by it, by whoever makes them ([`access`]).
    #[must_use]
    pub const fn signs_by(self, key: EnvSetting) -> Self {
        Self {
            key: Some((key, Shown::Kept)),
            ..self
        }
    }
    /// It has other hosts besides, each at a setting of its own, by what the program calls them: `.also(&[("poll", POLL_URL)])`.
    /// They know us by the same key, and are down together. A request goes to one by its whole address ([`Access::at`]).
    #[must_use]
    pub const fn also(self, others: &'static [(&'static str, EnvSetting)]) -> Self {
        Self { others, ..self }
    }
    #[must_use]
    pub const fn before_sign_in(self) -> Self {
        Self {
            before_sign_in: true,
            ..self
        }
    }
    #[must_use]
    pub const fn within(self, within: Duration) -> Self {
        Self { within, ..self }
    }
    #[must_use]
    pub const fn most(self, bytes: usize) -> Self {
        Self {
            most: bytes,
            ..self
        }
    }
}

/// One partner as this running system has it: where, as whom, its breaker.
struct Made {
    /// The first is where a path goes; the others by the name each has.
    at: Vec<(&'static str, EnvSetting, Option<String>)>,
    side: Side,
    key: Option<(String, Shown)>,
    most: usize,
    simulated: Simulated,
}

struct Simulated {
    at: Vec<(&'static str, EnvSetting, Option<String>)>,
    side: Side,
    key: Option<(String, Shown)>,
    by: Option<Simulates>,
}

pub struct Asked {
    pub request: Request<Bytes>,
    pub answers: Answers,
}

pub type Simulates = Arc<
    dyn Fn(Asked) -> BoxFuture<'static, std::result::Result<Response<Bytes>, No<String>>>
        + Send
        + Sync,
>;

const SIMULATED_KEY: &str = "simulated";

/// The partners of one running system, made at its start from its settings: two systems in one process (tests) do not share
/// their breakers.
pub(crate) struct Partners {
    all: BTreeMap<&'static str, Made>,
    http: roka_calls::Http,
}

impl Partners {
    pub(crate) fn names(&self) -> impl Iterator<Item = &'static str> {
        self.all.keys().copied()
    }

    pub(crate) fn of(
        partners: &[Partner],
        settings: &Settings,
        simulates: &BTreeMap<&'static str, Simulates>,
    ) -> anyhow::Result<Self> {
        let hosts = |p: &Partner| {
            let hosts = [("", p.address)]
                .into_iter()
                .chain(p.others.iter().copied());
            hosts.collect::<Vec<_>>()
        };
        let simulated = |p: &Partner| Simulated {
            at: hosts(p)
                .into_iter()
                .map(|(host, setting)| {
                    let under = if host.is_empty() {
                        String::new()
                    } else {
                        format!("{host}.")
                    };
                    let url = format!("https://{under}{}.simulated.invalid", p.name);
                    (host, setting, Some(url))
                })
                .collect(),
            side: Side::new(p.name, p.within),
            key: p.key.map(|(_, shown)| (SIMULATED_KEY.to_owned(), shown)),
            by: simulates.get(p.name).cloned(),
        };
        let made = |p: &Partner| Made {
            at: [("", p.address)]
                .iter()
                .chain(p.others)
                .map(|(name, setting)| {
                    let url = settings.get(setting);
                    let url = url.map(|url| url.trim_end_matches('/').to_owned());
                    (*name, *setting, url)
                })
                .collect(),
            side: Side::new(p.name, p.within),
            key: p.key.and_then(|(setting, shown)| {
                let key = settings.get(&setting)?;
                Some((key.to_owned(), shown))
            }),
            most: p.most,
            simulated: simulated(p),
        };
        Ok(Self {
            all: partners.iter().map(|p| (p.name, made(p))).collect(),
            http: roka_calls::Http::default(),
        })
    }

    fn made(&self, partner: &Partner) -> Result<&Made> {
        let made = self.all.get(partner.name);
        Ok(made.ok_or_else(|| {
            anyhow::anyhow!("the partner {} is not put in: App::partner", partner.name)
        })?)
    }
}

struct There<'a> {
    at: &'a [(&'static str, EnvSetting, Option<String>)],
    side: &'a Side,
    key: Option<&'a (String, Shown)>,
}

impl Made {
    fn there(&self, simulated: bool) -> There<'_> {
        if simulated {
            There {
                at: &self.simulated.at,
                side: &self.simulated.side,
                key: self.simulated.key.as_ref(),
            }
        } else {
            There {
                at: &self.at,
                side: &self.side,
                key: self.key.as_ref(),
            }
        }
    }
}

impl<'a> There<'a> {
    fn at(&self, name: &str) -> Result<&'a str> {
        let host = self.at.iter().find(|(known, ..)| *known == name);
        let (_, setting, url) =
            host.ok_or_else(|| anyhow::anyhow!("it has no host {name}: Partner::also"))?;
        url.as_deref()
            .ok_or_else(|| refuse(format!("{}_not_set", setting.name.to_lowercase())))
    }
}

/// Where a partner is and what it knows us by, for what makes a request that is signed, or goes to another host of it.
pub struct Access {
    partners: Arc<Partners>,
    of: &'static str,
    simulated: bool,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access")
            .field("of", &self.of)
            .finish_non_exhaustive()
    }
}

impl Access {
    fn there(&self) -> Result<There<'_>> {
        let made = self.partners.all.get(self.of);
        let made = made.ok_or_else(|| anyhow::anyhow!("the partner {} is gone", self.of))?;
        Ok(made.there(self.simulated))
    }
    /// Where it is, without a slash at the end.
    pub fn address(&self) -> Result<&str> {
        self.there()?.at("")
    }
    /// The same of another host of it, by the name [`Partner::also`] gives it.
    pub fn at(&self, host: &str) -> Result<&str> {
        self.there()?.at(host)
    }
    /// What it knows us by, where that is set: to sign by, not to send oneself.
    pub fn key(&self) -> Result<Option<&str>> {
        Ok(self.there()?.key.map(|(key, _)| key.as_str()))
    }
}

/// See [`Access`].
pub async fn access(from: &impl Asks, partner: &Partner) -> Result<Access> {
    let partners: Arc<Partners> = from.context().shared()?;
    partners.made(partner)?;
    let way = outside::way(from.context(), partner.name).await?;
    Ok(Access {
        partners,
        of: partner.name,
        simulated: way != Way::Real,
    })
}

/// Where another system can be asked from: a task ([`Job`]), or a request that is no transaction ([`Visit`]). A `Tx` and a `Reader`
/// hold a connection to the database, and whoever holds one does not wait for others: from them it does not compile.
pub trait Asks: Sync {
    fn context(&self) -> &Context;

    /// How long whoever waits for the answer still does; none where nobody waits.
    fn left(&self) -> Option<Duration> {
        None
    }

    /// Calls another system by a client of one's own, through what watches it (its breaker, how long a call may take).
    ///
    /// From a task what comes of it is told in [`Job::call`]. In a request nothing is tried again by itself; what was refused is
    /// answered 422 `<side>_refused`; that it is away, or did not answer where asking again does no harm, 503 `<side>_away`; and
    /// where it may have done it and would do it twice, 502 `<side>_unknown`. It takes no longer than is left to the request.
    fn call<'a, O, A>(
        &'a self,
        side: &'a Side,
        twice: Twice<'a>,
        ask: impl FnOnce() -> A + Send + 'a,
    ) -> BoxFuture<'a, Result<O>>
    where
        O: Send + 'a,
        A: Future<Output = std::result::Result<O, No<anyhow::Error>>> + Send + 'a;
}

impl Asks for Job {
    fn context(&self) -> &Context {
        roka_core::AtWork::context(self)
    }
    fn call<'a, O, A>(
        &'a self,
        side: &'a Side,
        twice: Twice<'a>,
        ask: impl FnOnce() -> A + Send + 'a,
    ) -> BoxFuture<'a, Result<O>>
    where
        O: Send + 'a,
        A: Future<Output = std::result::Result<O, No<anyhow::Error>>> + Send + 'a,
    {
        Box::pin(Self::call(self, side, twice, ask))
    }
}

/// When whoever was told that another system is away may ask again: by then its breaker lets one through.
const AGAIN_IN: Duration = Duration::from_secs(5);

impl Asks for Visit {
    fn context(&self) -> &Context {
        Self::context(self)
    }
    fn left(&self) -> Option<Duration> {
        Some(Self::left(self))
    }
    fn call<'a, O, A>(
        &'a self,
        side: &'a Side,
        twice: Twice<'a>,
        ask: impl FnOnce() -> A + Send + 'a,
    ) -> BoxFuture<'a, Result<O>>
    where
        O: Send + 'a,
        A: Future<Output = std::result::Result<O, No<anyhow::Error>>> + Send + 'a,
    {
        Box::pin(async move {
            let failed = match side.call(Some(self.left()), ask).await {
                Ok(done) => return Ok(done),
                Err(failed) => failed,
            };
            let name = side.name;
            let no = match &failed {
                Failed::Refused(_) => Refusal::new(422, format!("{name}_refused")),
                failed if twice == Twice::Double && failed.may_be_done() => {
                    Refusal::new(502, format!("{name}_unknown"))
                }
                Failed::Shut | Failed::TooLong | Failed::NotDone(_) | Failed::Unknown(_) => {
                    Refusal::new(503, format!("{name}_away")).again_in(AGAIN_IN)
                }
            };
            // Whoever asked is told the code; what the other side said is for who runs this system.
            tracing::warn!(
                side = name,
                code = no.code,
                error = format!("{failed:#}"),
                "asked in a request in vain"
            );
            Err(no.as_said(failed).into())
        })
    }
}

/// Whether it is not known what became of what this partner was asked, and it would do it twice ([`Twice::Double`]): whoever asked
/// writes that down, and looks later what became of it. Passed on as it is, a task stops for a person.
pub fn unknown(error: &Error, partner: &Partner) -> bool {
    let code = error
        .refusal()
        .and_then(|no| no.code.strip_suffix("_unknown"));
    code == Some(partner.name)
}

/// Sends a partner a request as whoever knows it made it (its path or its whole address, method, headers, a body of bytes or of a
/// stream), and has the answer read by whoever knows it: `read` is given any answer that came, whatever its status, and says what
/// it is. `Ok` is one to go on with, a refusal the business goes on with (a card that is declined) too; [`No::Refused`] is given up,
/// in a task to a person; [`No::NotDone`] and [`No::Unknown`] count against it with its breaker, and a task tries again later, but
/// what is unknown and would be done twice. [`usual`] reads by the status.
///
/// `twice` says what it does to the partner to be asked the same again: [`Twice::Known`] sends the key along as the Idempotency-Key.
/// One the request has already is left as it is. A request that would go anywhere but to the partner's own hosts, or has another key
/// than is said, is refused (`<partner>_request_unfit`): it would be the same the next time.
pub async fn ask<B, O>(
    from: &impl Asks,
    partner: &Partner,
    twice: Twice<'_>,
    request: Request<B>,
    read: impl FnOnce(Response<Bytes>) -> std::result::Result<O, No<String>> + Send,
) -> Result<O>
where
    B: Into<Body>,
    O: Send,
{
    let partners: Arc<Partners> = from.context().shared()?;
    let made = partners.made(partner)?;
    let cx = from.context();
    let answers = outside::way(cx, partner.name).await?.answers();
    let there = made.there(answers.is_some());
    let mut request = request.map(Into::into);
    let unfit = |why: &str| {
        tracing::error!(partner = partner.name, why, "a request that is not sent");
        refuse(format!("{}_request_unfit", partner.name))
    };
    let set = there.at.iter().any(|(.., url)| url.is_some());
    let to = if set && request.uri().host().is_some() {
        let mut hosts = there.at.iter().filter_map(|(.., url)| url.as_deref());
        hosts.find_map(|at| roka_calls::within(at, request.uri()))
    } else {
        roka_calls::within(there.at("")?, request.uri())
    };
    let to = to.ok_or_else(|| unfit("it goes elsewhere"))?;
    if let Twice::Known(key) = twice {
        let key = HeaderValue::from_str(key).map_err(|_| unfit("its key is no header"))?;
        let there = request.headers_mut().insert("idempotency-key", key.clone());
        if there.is_some_and(|there| there != key) {
            return Err(unfit("it has another key than is said"));
        }
    }
    if let Some((key, shown)) = there.key {
        let header = match shown {
            Shown::Bearer => Some((header::AUTHORIZATION, format!("Bearer {key}"))),
            Shown::In(name) => Some((HeaderName::from_static(name), key.clone())),
            Shown::Kept => None,
        };
        if let Some((name, value)) = header {
            let mut value = HeaderValue::from_str(&value)
                .map_err(|_| unfit("what it knows us by is no header"))?;
            value.set_sensitive(true);
            request.headers_mut().insert(name, value);
        }
    }
    // What the other side said may hold what we sent it.
    let known = there.key.map(|(key, _)| key.as_str());
    let plain = |said: String| match known {
        Some(key) if !key.is_empty() => anyhow::anyhow!(said.replace(key, "…")),
        _ => anyhow::anyhow!(said),
    };
    let answered = || async {
        let answer = match (answers, &made.simulated.by) {
            (None, _) => roka_calls::send(&partners.http, to, request, made.most).await,
            (Some(answers), Some(by)) => simulate(cx, partner, by, to, request, answers).await,
            (Some(_), None) => Err(No::Refused("it is not simulated".to_owned())),
        };
        answer.and_then(read).map_err(|no| no.map(plain))
    };
    if answers.is_some() && made.simulated.by.is_none() {
        return Err(refuse(format!("{}_not_simulated", partner.name)));
    }
    from.call(there.side, twice, answered).await
}

async fn simulate(
    cx: &Context,
    partner: &Partner,
    by: &Simulates,
    to: url::Url,
    request: Request<Body>,
    answers: Answers,
) -> std::result::Result<Response<Bytes>, No<String>> {
    let (mut parts, body) = request.into_parts();
    let body = match body {
        Body::Whole(all) => all,
        Body::Stream { mut coming, .. } => {
            let mut all = bytes::BytesMut::new();
            while let Some(some) = coming.next().await {
                all.extend_from_slice(&some.map_err(|error| No::NotDone(error.to_string()))?);
            }
            all.freeze()
        }
    };
    parts.uri = to
        .as_str()
        .parse()
        .map_err(|_| No::Refused("its address is none".to_owned()))?;
    let shown = parts
        .headers
        .iter()
        .filter(|(_, value)| !value.is_sensitive());
    let shown: BTreeMap<_, _> = shown
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    let said = serde_json::json!({
        "method": parts.method.as_str(),
        "headers": shown,
        "body": outside::in_words(&body),
    });
    outside::sent(cx, partner.name, to.as_str(), &said, answers)
        .await
        .map_err(|error| No::NotDone(error.to_string()))?;
    answers.delays(partner.within).await;
    by(Asked {
        request: Request::from_parts(parts, body),
        answers,
    })
    .await
}

pub(crate) fn service(partner: &Partner, settings: &Settings) -> outside::Service {
    let hosts = [partner.address].into_iter();
    let hosts = hosts.chain(partner.others.iter().map(|(_, setting)| *setting));
    let key = partner.key.map(|(setting, _)| setting);
    service_at(partner.name, partner.before_sign_in, hosts, key, settings)
}

pub(crate) fn service_at(
    name: &'static str,
    before_sign_in: bool,
    addresses: impl Iterator<Item = EnvSetting>,
    key: Option<EnvSetting>,
    settings: &Settings,
) -> outside::Service {
    let addresses: Vec<_> = addresses
        .filter_map(|setting| settings.get(&setting).map(str::to_owned))
        .collect();
    let host = |at: &String| {
        let url = url::Url::parse(at).ok();
        let host = url.as_ref().and_then(url::Url::host_str);
        host.unwrap_or(at).to_owned()
    };
    let hosts: Vec<_> = addresses.iter().map(host).collect();
    let key = key.and_then(|setting| settings.get(&setting).map(str::to_owned));
    outside::Service {
        name,
        before_sign_in,
        leads: if hosts.is_empty() {
            Leads::Nowhere
        } else {
            Leads::To(hosts)
        },
        known_by: addresses.into_iter().chain(key).collect(),
    }
}

/// Posts JSON to a partner, with `key` as the Idempotency-Key (the same for every try of the same thing): its answer as JSON (null
/// where it said nothing), told apart by its status ([`usual`]).
pub async fn post(
    from: &impl Asks,
    partner: &Partner,
    path: &str,
    key: &str,
    body: &Value,
) -> Result<Value> {
    let request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(body)?)?;
    let answer = ask(from, partner, Twice::Known(key), request, usual).await?;
    Ok(serde_json::from_slice(answer.body()).unwrap_or(Value::Null))
}
