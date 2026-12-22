//! What other systems send here: `POST /api/inbound/{source}`. Each source is said in code: how it is seen to be from it, how the
//! same thing sent again is known, and what is done with it. What is not from it is refused (401) and kept nowhere; what is, is kept
//! as it came and answered at once, in the words that system wants to hear, and done by a task as the source's own account, which the people who run the system choose. What
//! cannot be done waits for a person, with what came, for thirty days.

use std::{net::IpAddr, sync::Arc};

use axum::{
    Router,
    body::Bytes,
    extract::{Path as AxumPath, RawQuery},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post as axum_post,
};
use futures_util::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Caller, CallersOf, Choice, Context, Event, Id, Outcome, Permission, Reader,
    Record, Refusal, Result, Schema, Tx, Way, changed, check,
};
use roka_guard::{Place, Purpose};
use roka_tasks::{Enqueue as _, Job, Task};
use roka_web::{Json, Path, Problem, Query, Visit};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{MANAGE, sign};

pub(crate) const SECRET: Place = Place {
    purpose: Purpose::Field,
    table: "roka_hooks.source",
    id: "id",
    column: "secret",
    find: false,
};

/// How long what came is kept.
pub(crate) const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);
/// How much one message may have.
const LARGEST: usize = 1 << 20;

/// How a source is seen to be the one it says.
#[derive(Clone, Copy)]
pub enum Verify {
    /// Standard Webhooks: `webhook-id`, `webhook-timestamp`, `webhook-signature`, with the secret of the source. The same thing
    /// sent again has the same `webhook-id`.
    StandardWebhooks,
    /// The HMAC-SHA256 of the body in hexadecimal, in `header`, behind `prefix` (`X-Hub-Signature-256: sha256=…`); the same thing
    /// sent again has the same value at `id`, a JSON pointer into the body (`/id`), which the signature covers.
    BodyHmac {
        header: &'static str,
        prefix: &'static str,
        id: &'static str,
    },
    /// The secret itself in `header`; the same thing sent again has the same value at `id`, a JSON pointer into the body (`/id`)
    /// or a header (`header:X-Delivery`). Nothing is signed: who has the token can send anything as new, and a message older than
    /// thirty days, whose id is forgotten, is done again.
    Token {
        header: &'static str,
        id: &'static str,
    },
    /// Anything else: gives its id where it is from that source, none where it is not.
    Own(fn(&Arrived<'_>) -> Option<String>),
}

/// What came, as a source of one's own looks at it.
pub struct Arrived<'a> {
    pub headers: &'a HeaderMap,
    /// What stood behind the address (`key=…&echostr=…`), as it came: some sign nothing and are known by a secret there.
    pub query: &'a str,
    pub body: &'a [u8],
    pub secret: &'a str,
    /// Where it came from, where that is known.
    pub from: Option<IpAddr>,
    pub now: Timestamp,
}

/// What another system sent, as its source's code gets it.
#[derive(Clone, Debug)]
pub struct Received {
    pub source: String,
    /// What the source calls it: the same for the same thing sent again.
    pub id: String,
    pub body: Bytes,
    pub headers: Map<String, Value>,
    pub at: Timestamp,
}

impl Received {
    /// The body, read as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| roka_core::refuse("body_invalid"))
    }
}

/// What came in and stopped: it waits for a person.
#[derive(Clone, Debug)]
pub struct Stopped {
    pub received: Received,
    /// What it is about, by the number the other system calls it ([`Inbound::about`]).
    pub about: Option<String>,
    /// The code it was refused with; none where the program went wrong.
    pub code: Option<String>,
}

/// What a source is answered, where it is not enough for it that it was taken.
#[derive(Clone, Copy, Debug)]
struct Thanks {
    kind: &'static str,
    said: &'static str,
}

type Greets = fn(&Arrived<'_>) -> Option<String>;
type Take = Arc<dyn Fn(Tx, Received) -> BoxFuture<'static, Result<()>> + Send + Sync>;
type Told = Arc<dyn Fn(Tx, Stopped) -> BoxFuture<'static, Result<()>> + Send + Sync>;

impl Verify {
    /// Whether two say the same of how a source is seen to be itself.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::StandardWebhooks, Self::StandardWebhooks) => true,
            (
                Self::BodyHmac { header, prefix, id },
                Self::BodyHmac {
                    header: h,
                    prefix: p,
                    id: i,
                },
            ) => header == h && prefix == p && id == i,
            (Self::Token { header, id }, Self::Token { header: h, id: i }) => {
                header == h && id == i
            }
            (Self::Own(a), Self::Own(b)) => std::ptr::fn_addr_eq(*a, *b),
            _ => false,
        }
    }
}

/// Another system that sends here: all it sends, or (several modules each their own) the messages of some types.
#[derive(Clone)]
pub struct Inbound {
    pub name: &'static str,
    pub verify: Verify,
    take: Take,
    /// The field of the body that says the message's type, and the types this one takes; none: all.
    events: Option<(&'static str, Vec<&'static str>)>,
    thanks: Option<Thanks>,
    greets: Option<Greets>,
    /// The number the other system knows it by, out of what it sent.
    about: Option<About>,
    needs: Vec<&'static str>,
    /// Told of what stopped.
    stopped: Option<Told>,
}

/// Reads out of the body what a person knows it by.
type About = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;

impl Inbound {
    /// `take` does what it sent, in a transaction, as the source's account: a refusal is not tried again, and waits for a person.
    pub fn new<F, Fut>(name: &'static str, verify: Verify, take: F) -> Self
    where
        F: Fn(Tx, Received) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            name,
            verify,
            take: Arc::new(move |tx, got| Box::pin(take(tx, got))),
            events: None,
            thanks: None,
            greets: None,
            about: None,
            needs: Vec::new(),
            stopped: None,
        }
    }

    /// Where the body says which one it is about, as people on both sides call it (`/order/id`, a JSON pointer): shown with what
    /// could not be done. Without it there is only the number of the message, which nobody knows.
    #[must_use]
    pub fn about(mut self, at: &'static str) -> Self {
        self.about = Some(Arc::new(move |body| match body.pointer(at)? {
            Value::String(said) => Some(said.clone()),
            Value::Number(said) => Some(said.to_string()),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }));
        self
    }

    /// What a message of it is about.
    fn said_of(&self, body: &[u8]) -> Option<String> {
        self.about.as_ref()?(&serde_json::from_slice(body).ok()?)
    }

    /// What the account it is done as has to hold: said to whoever sets the source, and what it lacks of it.
    #[must_use]
    pub fn needs(mut self, permissions: &[Permission]) -> Self {
        self.needs.extend(permissions.iter().map(|p| p.name));
        self
    }

    /// Is told of what stopped and waits for a person, as the system, to tell people of its own: who runs the system sees it on a page of
    /// his, whoever is asked about it does not. It is done by a task put in with the mark that it stopped, unless it stopped no
    /// more by then; once for a message, and again only where it stops for another reason, or a day later.
    #[must_use]
    pub fn stopped<F, Fut>(mut self, told: F) -> Self
    where
        F: Fn(Tx, Stopped) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.stopped = Some(Arc::new(move |tx, it| Box::pin(told(tx, it))));
        self
    }

    /// Answers what was taken with 200 and these words, of this type, where the source sends again until it hears them
    /// (`("text/plain", "success")`); without it the answer is 204.
    #[must_use]
    pub fn thanks(mut self, kind: &'static str, said: &'static str) -> Self {
        self.thanks = Some(Thanks { kind, said });
        self
    }

    /// Answers what a source sends only to see whether the address is ours, when it is set down there: by GET, or as a message
    /// that is none. `greets` gives the words it wants back where it is such a one and from there, and none for all others. Nothing
    /// of it is kept or done.
    #[must_use]
    pub fn greets(mut self, greets: Greets) -> Self {
        self.greets = Some(greets);
        self
    }

    /// The same for the messages of a source whose top-level JSON field `field` is one of `events`
    /// (`"type"`, `["payment.succeeded"]`): one source at one address, its kinds of message each going to the module they are of.
    /// Those of one source say the same `verify` and `field`, and no two take the same type.
    pub fn events<F, Fut>(
        name: &'static str,
        verify: Verify,
        field: &'static str,
        events: &[&'static str],
        take: F,
    ) -> Self
    where
        F: Fn(Tx, Received) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            events: Some((field, events.to_vec())),
            ..Self::new(name, verify, take)
        }
    }
}

/// The sources a system has: one for each name, those given by type put together.
#[derive(Clone, Default)]
pub struct Sources(Vec<Inbound>);

impl Sources {
    /// Puts together what the modules gave: the types of one source go each to its own; what does not fit is told.
    pub fn of(all: Vec<Inbound>) -> std::result::Result<Self, String> {
        let mut whole: Vec<Inbound> = Vec::new();
        let mut typed: Vec<Typed> = Vec::new();
        for one in all {
            let name = one.name;
            let (thanks, greets) = (one.thanks, one.greets);
            if whole.iter().any(|s| s.name == name) {
                return Err(format!("the source {name} is given twice"));
            }
            let Some((field, events)) = one.events else {
                if typed.iter().any(|t| t.name == name) {
                    return Err(format!(
                        "the source {name} is given whole and by type of message"
                    ));
                }
                whole.push(one);
                continue;
            };
            let at = match typed.iter().position(|t| t.name == name) {
                Some(at) => at,
                None => {
                    typed.push(Typed {
                        name,
                        verify: one.verify,
                        field,
                        takes: Vec::new(),
                        thanks: None,
                        greets: None,
                        needs: Vec::new(),
                    });
                    typed.len() - 1
                }
            };
            let t = &mut typed[at];
            if !t.verify.same(&one.verify) {
                return Err(format!(
                    "the source {name} is seen to be itself in two ways"
                ));
            }
            if t.field != field {
                return Err(format!(
                    "the source {name} says its type of message in two fields"
                ));
            }
            if (t.thanks.is_some() && thanks.is_some()) || (t.greets.is_some() && greets.is_some())
            {
                return Err(format!(
                    "what the source {name} is answered is said by two modules: one of them says it"
                ));
            }
            t.thanks = t.thanks.or(thanks);
            t.greets = t.greets.or(greets);
            for event in events {
                if t.takes.iter().any(|t| t.event == event) {
                    return Err(format!(
                        "the messages {event} of the source {name} go to two"
                    ));
                }
                t.takes.push(Taker {
                    event,
                    take: one.take.clone(),
                    about: one.about.clone(),
                    stopped: one.stopped.clone(),
                });
            }
            for need in one.needs {
                if !t.needs.contains(&need) {
                    t.needs.push(need);
                }
            }
        }
        whole.extend(typed.into_iter().map(Typed::inbound));
        Ok(Self(whole))
    }

    fn get(&self, name: &str) -> Option<&Inbound> {
        self.0.iter().find(|s| s.name == name)
    }
}

/// The types of message of one source, each with what takes it.
struct Typed {
    name: &'static str,
    verify: Verify,
    field: &'static str,
    takes: Vec<Taker>,
    thanks: Option<Thanks>,
    greets: Option<Greets>,
    needs: Vec<&'static str>,
}

/// What takes the messages of one type.
struct Taker {
    event: &'static str,
    take: Take,
    about: Option<About>,
    stopped: Option<Told>,
}

impl Typed {
    /// One source that hands each message to what takes its type; one of no type it knows is refused (`event_unknown`).
    fn inbound(self) -> Inbound {
        let (field, takes) = (self.field, Arc::new(self.takes));
        let of = move |takes: &[Taker], body: &Value| {
            let what = body.get(field)?.as_str()?;
            takes.iter().position(|t| t.event == what)
        };
        let (abouts, tells) = (takes.clone(), takes.clone());
        let told: Told = Arc::new(move |tx, it| {
            let body = it.received.json::<Value>().ok();
            let to = body.and_then(|body| of(&tells, &body));
            match to.and_then(|at| tells[at].stopped.as_ref()) {
                Some(told) => told(tx, it),
                None => Box::pin(async { Ok(()) }),
            }
        });
        let told = takes.iter().any(|t| t.stopped.is_some()).then_some(told);
        Inbound {
            stopped: told,
            name: self.name,
            verify: self.verify,
            events: None,
            thanks: self.thanks,
            greets: self.greets,
            needs: self.needs,
            about: Some(Arc::new(move |body| {
                abouts[of(&abouts, body)?].about.as_ref()?(body)
            })),
            take: Arc::new(move |tx, got| {
                let takes = takes.clone();
                Box::pin(async move {
                    let body: Value = got.json()?;
                    let Some(at) = of(&takes, &body) else {
                        return Err(roka_core::refuse("event_unknown"));
                    };
                    (takes[at].take)(tx, got).await
                })
            }),
        }
    }
}

pub(crate) fn router() -> Router {
    Router::new().route("/api/inbound/{source}", axum_post(arrive).get(arrive))
}

#[derive(Record)]
struct Source {
    account_id: Id<Account>,
    secret: Vec<u8>,
}

/// Looks whether it is from the source, keeps it, and has it done.
async fn arrive(
    visit: Visit,
    AxumPath(source): AxumPath<String>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let came = Came {
        only_looks: method != Method::POST,
        query: query.unwrap_or_default(),
        headers,
        body,
    };
    let said =
        |kind: &'static str, words: String| ([(header::CONTENT_TYPE, kind)], words).into_response();
    match arrived(&visit, &source, came).await {
        Ok(Said::Greeted(words)) => said("text/plain; charset=utf-8", words),
        Ok(Said::Taken(Some(thanks))) => said(thanks.kind, thanks.said.to_owned()),
        Ok(Said::Taken(None)) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => Problem(error).into_response(),
    }
}

/// A request to a source's address.
struct Came {
    /// By GET (or HEAD): nothing is sent, so nothing is taken.
    only_looks: bool,
    query: String,
    headers: HeaderMap,
    body: Bytes,
}

/// What it is answered.
enum Said {
    Greeted(String),
    Taken(Option<Thanks>),
}

async fn arrived(visit: &Visit, name: &str, came: Came) -> Result<Said> {
    let Came {
        only_looks,
        query,
        headers,
        body,
    } = came;
    let cx = visit.context();
    let sources: Arc<Sources> = cx.shared()?;
    let no = || -> roka_core::Error { Refusal::new(401, "not_from_there").into() };
    let Some(inbound) = sources.get(name) else {
        return Err(Refusal::not_found().into());
    };
    if body.len() > LARGEST {
        return Err(Refusal::new(413, "body_too_large").into());
    }
    let system = Reader::begin(cx, Caller::system("hooks"), Action::new("hooks.arrive")).await?;
    let source: Option<Source> = system
        .maybe(
            "SELECT account_id, secret FROM roka_hooks.source WHERE name = $1",
            &[&name],
        )
        .await?;
    drop(system);
    // A source nobody has given a secret is not let in.
    let Some(source) = source else {
        return Err(no());
    };
    let secret = String::from_utf8(cx.keys.open(&SECRET, name_id(name), &source.secret)?)?;
    let arrived = Arrived {
        headers: &headers,
        query: &query,
        body: &body,
        secret: &secret,
        from: visit.caller().origin.address,
        now: cx.now(),
    };
    if let Some(words) = inbound.greets.and_then(|greets| greets(&arrived)) {
        return Ok(Said::Greeted(words));
    }
    if only_looks {
        return Err(no());
    }
    let Some(id) = verify(inbound.verify, &arrived) else {
        let event = Event {
            codes: vec!["not_from_there".to_owned()],
            detail: Some(serde_json::json!({ "source": name })),
            ..Event::new("hooks.arrive", Outcome::Refused)
        };
        cx.record(visit.caller(), event).await;
        return Err(no());
    };
    // What shows it is from there is not kept: a token, a signature, would be in the database for thirty days.
    let secret_ones: &[&str] = match inbound.verify {
        Verify::StandardWebhooks => &["webhook-signature"],
        Verify::BodyHmac { header, .. } | Verify::Token { header, .. } => &[header],
        Verify::Own(_) => &[],
    };
    let kept: Map<String, Value> = headers
        .iter()
        .filter(|(n, _)| {
            !matches!(
                n.as_str(),
                "authorization" | "cookie" | "proxy-authorization"
            ) && !secret_ones
                .iter()
                .any(|s| s.eq_ignore_ascii_case(n.as_str()))
        })
        .map(|(n, v)| {
            (
                n.as_str().to_owned(),
                Value::String(String::from_utf8_lossy(v.as_bytes()).into_owned()),
            )
        })
        .collect();
    let (name, body) = (name.to_owned(), body.to_vec());
    visit
        .transaction_as("hooks.arrive", |tx| {
            let (name, id, body, kept) = (name.clone(), id.clone(), body.clone(), kept.clone());
            async move {
                let new = tx.new_id::<Uuid>().uuid();
                let made = tx
                    .execute(
                        "INSERT INTO roka_hooks.received (id, source, their_id, body, headers, at, state) VALUES ($1, $2, $3, $4, $5, $6, 'waiting') ON CONFLICT (source, their_id) DO NOTHING",
                        &[&new, &name, &id, &body, &Value::Object(kept), &tx.now()],
                    )
                    .await?;
                // The same sent again is taken once: it is answered as if it were taken now.
                if made == 1 {
                    tx.enqueue(Taking { received: new })?;
                }
                tx.about("received", new);
                Ok(())
            }
        })
        .await?;
    Ok(Said::Taken(inbound.thanks))
}

/// An id for the secret of a source, which the seal is bound to.
fn name_id(name: &str) -> Uuid {
    let print = aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        format!("roka-hooks source {name}").as_bytes(),
    );
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&print.as_ref()[..16]);
    Uuid::from_bytes(bytes)
}

/// Its id where it is from the source.
fn verify(how: Verify, got: &Arrived<'_>) -> Option<String> {
    let header = |name: &str| got.headers.get(name).and_then(|v| v.to_str().ok());
    let id_at = |at: &str| -> Option<String> {
        if let Some(name) = at.strip_prefix("header:") {
            return header(name).map(str::to_owned);
        }
        let body: Value = serde_json::from_slice(got.body).ok()?;
        match body.pointer(at)? {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
        }
    };
    let id = match how {
        Verify::StandardWebhooks => {
            let (id, at, said) = (
                header("webhook-id")?,
                header("webhook-timestamp")?,
                header("webhook-signature")?,
            );
            sign::verify(got.secret, id, at, said, got.body, got.now.as_second())
                .then(|| id.to_owned())?
        }
        // What tells the same one again has to be signed with it: a header beside the signature could be changed to replay it.
        Verify::BodyHmac {
            header: h,
            prefix,
            id,
        } if !id.starts_with("header:") => {
            sign::body_hmac(got.secret, prefix, header(h)?, got.body).then(|| id_at(id))??
        }
        Verify::BodyHmac { .. } => return None,
        Verify::Token { header: h, id } => {
            sign::same(header(h)?, got.secret).then(|| id_at(id))??
        }
        Verify::Own(own) => own(got)?,
    };
    (!id.is_empty() && id.len() <= 300).then_some(id)
}

/// Does what came, as the source's account; where that is shut nothing is done in its name, and what came waits for a person.
#[derive(Serialize, Deserialize)]
pub(crate) struct Taking {
    received: Uuid,
}

#[derive(Record)]
struct Kept {
    source: String,
    their_id: String,
    body: Vec<u8>,
    headers: Value,
    at: Timestamp,
    state: String,
    account_id: Option<Id<Account>>,
}

impl Kept {
    fn received(&self) -> Received {
        Received {
            source: self.source.clone(),
            id: self.their_id.clone(),
            body: self.body.clone().into(),
            headers: self.headers.as_object().cloned().unwrap_or_default(),
            at: self.at,
        }
    }
}

/// It is the same it stopped for, and whoever is told of it was told, so long ago.
const TOLD: SignedDuration = SignedDuration::from_hours(24);

impl Task for Taking {
    const NAME: &'static str = "hooks.take";

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context().clone();
        let id = self.received;
        let kept: Option<Kept> = Reader::begin(&cx, Caller::system("hooks"), Action::new(Self::NAME))
            .await?
            .maybe(
                "SELECT r.source, r.their_id, r.body, r.headers, r.at, r.state, s.account_id FROM roka_hooks.received r LEFT JOIN roka_hooks.source s ON s.name = r.source WHERE r.id = $1",
                &[&id],
            )
            .await?;
        let Some(kept) = kept.filter(|k| k.state != "done") else {
            return Ok(());
        };
        let sources: Arc<Sources> = cx.shared()?;
        let (Some(inbound), Some(account)) = (sources.get(&kept.source), kept.account_id) else {
            return Err(roka_core::refuse("source_unknown"));
        };
        let callers: Arc<CallersOf> = cx.shared()?;
        let caller = Caller {
            way: Way::Program,
            ..callers.0.caller(&cx, account).await?
        };
        let received = kept.received();
        let take = inbound.take.clone();
        let action = Action::new(format!("{}.inbound", kept.source));
        let work = |tx: Tx| {
            let (take, received) = (take.clone(), received.clone());
            async move {
                // Done once: whoever took it meanwhile has it.
                let state: String = tx
                    .scalar(
                        "SELECT state FROM roka_hooks.received WHERE id = $1 FOR UPDATE",
                        &[&id],
                    )
                    .await?;
                if state == "done" {
                    return Ok(());
                }
                take(tx.clone(), received).await?;
                tx.execute(
                    "UPDATE roka_hooks.received SET state = 'done', error = NULL, refusal = NULL WHERE id = $1",
                    &[&id],
                )
                .await?;
                Ok(())
            }
        };
        let done = if caller.shut {
            let shut = Refusal::new(403, "account_shut").into();
            cx.record_error(&caller, &action.name, true, &shut).await;
            Err(shut)
        } else {
            cx.transaction(&caller, &action, work).await
        };
        // Why it was not done, for the person who looks at what is stuck: what refused it, or the error.
        if let Err(error) = &done {
            let why: String = match error.refusal() {
                Some(no) => no.to_string(),
                None => format!("{error:#}"),
            }
            .chars()
            .take(500)
            .collect();
            let refusal = error.refusal().map(serde_json::to_value).transpose()?;
            cx.transaction(&Caller::system("hooks"), &Action::new(Self::NAME), |tx| {
                let (why, refusal) = (why.clone(), refusal.clone());
                async move {
                    tx.execute(
                        "UPDATE roka_hooks.received SET error = $2, refusal = $3 WHERE id = $1",
                        &[&id, &why, &refusal],
                    )
                    .await
                    .map(drop)
                }
            })
            .await?;
        }
        done
    }

    /// It stands among what is stuck, from where it is taken again.
    const WAITS: bool = false;

    async fn gave_up(self, tx: Tx) -> Result<()> {
        let anew: Option<String> = tx
            .scalar(
                "WITH was AS (SELECT id, source, code, coalesce(told_of = code AND told_at > $2, false) AS known FROM roka_hooks.received, LATERAL (SELECT coalesce(refusal->>'code', '') AS code) c WHERE id = $1 AND state = 'waiting'), stuck AS (UPDATE roka_hooks.received r SET state = 'stuck', told_of = was.code, told_at = CASE WHEN was.known THEN r.told_at ELSE $3 END FROM was WHERE r.id = was.id) SELECT (SELECT source FROM was WHERE NOT known)",
                &[&self.received, &(tx.now() - TOLD), &tx.now()],
            )
            .await?;
        let sources: Arc<Sources> = tx.shared()?;
        let told = anew.and_then(|source| sources.get(&source)?.stopped.as_ref());
        if told.is_some() {
            tx.enqueue(Telling {
                received: self.received,
            })?;
        }
        Ok(())
    }
}

/// Tells the module whose message it is that it stopped.
#[derive(Serialize, Deserialize)]
pub(crate) struct Telling {
    received: Uuid,
}

#[derive(Record)]
struct Stuck {
    source: String,
    their_id: String,
    body: Vec<u8>,
    headers: Value,
    at: Timestamp,
    code: Option<String>,
}

impl Task for Telling {
    const NAME: &'static str = "hooks.tell_stopped";

    async fn run(self, job: Job) -> Result<()> {
        let id = self.received;
        job.transaction(|tx| async move {
            // Done again meanwhile, or not wanted any more: there is nothing to tell.
            let stuck: Option<Stuck> = tx
                .maybe(
                    "SELECT source, their_id, body, headers, at, refusal->>'code' AS code FROM roka_hooks.received WHERE id = $1 AND state = 'stuck' FOR SHARE",
                    &[&id],
                )
                .await?;
            let Some(stuck) = stuck else {
                return Ok(());
            };
            let sources: Arc<Sources> = tx.shared()?;
            let Some(source) = sources.get(&stuck.source) else {
                return Ok(());
            };
            let Some(told) = source.stopped.clone() else {
                return Ok(());
            };
            let about = source.said_of(&stuck.body);
            let received = Received {
                source: stuck.source,
                id: stuck.their_id,
                body: stuck.body.into(),
                headers: stuck.headers.as_object().cloned().unwrap_or_default(),
                at: stuck.at,
            };
            told(
                tx,
                Stopped {
                    received,
                    about,
                    code: stuck.code,
                },
            )
            .await
        })
        .await
    }
}

/// Why an account can do nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
enum Unfit {
    AccountShut,
    /// No role was given to it.
    HoldsNothing,
    /// It holds something, but not all that what this source sends needs (`lacks`).
    Lacks,
}

#[derive(Serialize, Schema)]
pub(crate) struct SourceSeen {
    name: String,
    /// As whom what it sends is done; none where nothing is set yet, and then nothing of it is let in.
    account_id: Option<Id<Account>>,
    /// Why nothing, or not all of it, can be done in the name of that account.
    unfit: Option<Unfit>,
    /// The permissions that account has to hold.
    needs: Vec<String>,
    /// Those of them it does not hold.
    lacks: Vec<String>,
    /// How many of what it sent could not be done and wait for a person.
    stuck: i64,
    /// When the first of those came.
    stuck_since: Option<Timestamp>,
}

#[derive(Record)]
struct SourceRow {
    name: String,
    account_id: Option<Id<Account>>,
    stuck: i64,
    stuck_since: Option<Timestamp>,
}

/// The sources the program knows, as they are set.
pub(crate) async fn sources(db: Reader) -> Result<Json<Vec<SourceSeen>>> {
    db.require_everywhere(MANAGE)?;
    let known: Arc<Sources> = db.shared()?;
    let mut names: Vec<&str> = known.0.iter().map(|s| s.name).collect();
    names.sort_unstable();
    let rows: Vec<SourceRow> = db
        .all(
            "SELECT n.name, s.account_id, r.stuck, r.stuck_since FROM unnest($1::text[]) WITH ORDINALITY AS n (name, nth) LEFT JOIN roka_hooks.source s ON s.name = n.name, LATERAL (SELECT count(*) AS stuck, min(at) AS stuck_since FROM roka_hooks.received WHERE source = n.name AND state = 'stuck') r ORDER BY n.nth",
            &[&names],
        )
        .await?;
    let cx = db.context().clone();
    let callers: Arc<CallersOf> = db.shared()?;
    drop(db); // whom each is done as is looked up by itself
    let mut seen = Vec::with_capacity(rows.len());
    for row in rows {
        let needs = known
            .get(&row.name)
            .map(|s| &s.needs[..])
            .unwrap_or_default();
        let (unfit, lacks) = match row.account_id {
            None => (None, Vec::new()),
            Some(account) => {
                let caller = callers.0.caller(&cx, account).await?;
                let lacks: Vec<String> = needs
                    .iter()
                    .filter(|p| !caller.held.has(p))
                    .map(|p| (*p).to_owned())
                    .collect();
                let nothing = caller.held.is_nothing().then_some(Unfit::HoldsNothing);
                let some = (!lacks.is_empty()).then_some(Unfit::Lacks);
                let unfit = caller.shut.then_some(Unfit::AccountShut);
                (unfit.or(nothing).or(some), lacks)
            }
        };
        seen.push(SourceSeen {
            needs: needs.iter().map(|p| (*p).to_owned()).collect(),
            lacks,
            name: row.name,
            account_id: row.account_id,
            unfit,
            stuck: row.stuck,
            stuck_since: row.stuck_since,
        });
    }
    Ok(Json(seen))
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewSource {
    /// As whom what it sends is done: an account that holds no more than who says so, mostly one of a program.
    account_id: Id<Account>,
    /// What it signs with, or the token it shows, as the other system gave it.
    #[check(length = 8..=500)]
    secret: String,
}

/// Says as whom what a source sends is done, and its secret.
pub(crate) async fn set_source(
    tx: Tx,
    Path(name): Path<String>,
    Json(input): Json<NewSource>,
) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let sources: Arc<Sources> = tx.shared()?;
    let inbound = sources
        .get(&name)
        .ok_or_else(|| roka_core::refuse("source_unknown"))?;
    // Standard Webhooks signs with the bytes of a base64 secret: one that is no such thing would fail every message.
    if matches!(inbound.verify, Verify::StandardWebhooks) && !sign::fits(&input.secret) {
        return Err(Refusal::invalid(vec![roka_core::Fault::new("secret", "invalid")]).into());
    }
    tx.shared::<CallersOf>()?
        .no_more_than_caller(&tx, input.account_id, MANAGE)
        .await?;
    let sealed = tx
        .context()
        .keys
        .seal(&SECRET, name_id(&name), input.secret.as_bytes())?;
    let before: Option<Id<Account>> = tx
        .scalar(
            "SELECT (SELECT account_id FROM roka_hooks.source WHERE name = $1 FOR UPDATE)",
            &[&name],
        )
        .await?;
    tx.execute(
        "INSERT INTO roka_hooks.source (id, name, account_id, secret) VALUES ($4, $1, $2, $3) ON CONFLICT (name) DO UPDATE SET account_id = $2, secret = $3",
        &[&name, &input.account_id, &sealed, &name_id(&name)],
    )
    .await?;
    let named = |id: Id<Account>| Value::from(id.to_string());
    let mut changes = changed([(
        "account_id",
        before.map_or(Value::Null, named),
        named(input.account_id),
    )]);
    // As with a secret field of a record: that it is another, never what it is.
    changes["secret"] = Value::Array(vec![Value::Null, Value::Null]);
    tx.note("source", name.as_str());
    tx.note("changes", changes);
    Ok(())
}

/// Something that came, as whoever looks after it sees it.
#[derive(Serialize, Schema)]
pub(crate) struct Seen {
    id: Id<Seen>,
    source: String,
    their_id: String,
    /// What it is about, by the number the other system calls it.
    about: Option<String>,
    at: Timestamp,
    /// What it sent, as text where it is; else in base64 (`base64` says so).
    body: String,
    base64: bool,
    /// `waiting`: to be done, at once or again later; `done`; `stuck`: it waits for a person; `dropped`: it is not wanted any more.
    state: String,
    /// Why it was not done the last time, in the words of the program.
    error: Option<String>,
    /// What refused it, where that was it: by this a page says it.
    refusal: Option<Refusal>,
    /// Why it is not wanted any more, as whoever dropped it said.
    dropped: Option<String>,
}

#[derive(Record)]
struct Row {
    id: Id<Seen>,
    source: String,
    their_id: String,
    at: Timestamp,
    body: Vec<u8>,
    state: String,
    error: Option<String>,
    refusal: Option<Value>,
    dropped: Option<String>,
}

impl Seen {
    fn new(row: Row, sources: &Sources) -> Self {
        let about = sources.get(&row.source).and_then(|s| s.said_of(&row.body));
        let (body, base64) = match String::from_utf8(row.body) {
            Ok(text) => (text, false),
            Err(not) => (
                base64::Engine::encode(&base64::prelude::BASE64_STANDARD, not.into_bytes()),
                true,
            ),
        };
        Self {
            id: row.id,
            source: row.source,
            their_id: row.their_id,
            about,
            at: row.at,
            body,
            base64,
            state: row.state,
            error: row.error,
            refusal: row.refusal.and_then(|no| serde_json::from_value(no).ok()),
            dropped: row.dropped,
        }
    }
}

#[derive(Deserialize, Schema)]
pub(crate) struct Before {
    /// The last of the page before: older than it.
    before: Option<Id<Seen>>,
}

/// What could not be done and waits for a person, the newest first, fifty at a time.
pub(crate) async fn stuck(db: Reader, Query(page): Query<Before>) -> Result<Json<Vec<Seen>>> {
    db.require_everywhere(MANAGE)?;
    let rows: Vec<Row> = db.all(
        "SELECT id, source, their_id, at, body, state, error, refusal, dropped FROM roka_hooks.received WHERE state = 'stuck' AND ($1::uuid IS NULL OR id < $1) ORDER BY id DESC LIMIT 50",
        &[&page.before],
    )
    .await?;
    let known: Arc<Sources> = db.shared()?;
    Ok(Json(
        rows.into_iter().map(|row| Seen::new(row, &known)).collect(),
    ))
}

/// One that came, and how it stands: whoever has it done again looks here what came of that.
pub(crate) async fn received(db: Reader, Path(id): Path<Id<Seen>>) -> Result<Json<Seen>> {
    db.require_everywhere(MANAGE)?;
    let sql = "SELECT id, source, their_id, at, body, state, error, refusal, dropped FROM roka_hooks.received WHERE id = $1";
    let row: Option<Row> = db.maybe(sql, &[&id]).await?;
    let known: Arc<Sources> = db.shared()?;
    row.map(|row| Json(Seen::new(row, &known)))
        .ok_or_else(|| Refusal::not_found().into())
}

/// Does it again, once what was wrong is mended.
pub(crate) async fn again(tx: Tx, Path(id): Path<Id<Seen>>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let changed = tx
        .execute(
            "UPDATE roka_hooks.received SET state = 'waiting', error = NULL, refusal = NULL WHERE id = $1 AND state = 'stuck'",
            &[&id],
        )
        .await?;
    check(changed == 1, "not_stuck")?;
    tx.enqueue(Taking {
        received: id.uuid(),
    })?;
    tx.about("received", id);
    Ok(())
}

#[derive(Deserialize, Schema)]
pub(crate) struct Why {
    /// For the audit, and for who looks at it later.
    #[check(length = 1..=1000)]
    why: String,
}

/// It is not wanted any more: it waits for nobody, and is not done where the same comes again.
pub(crate) async fn let_go(tx: Tx, Path(id): Path<Id<Seen>>, Json(input): Json<Why>) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    let source: Option<String> = tx
        .scalar(
            "WITH gone AS (UPDATE roka_hooks.received SET state = 'dropped', dropped = $2 WHERE id = $1 AND state = 'stuck' RETURNING source) SELECT (SELECT source FROM gone)",
            &[&id, &input.why],
        )
        .await?;
    let source = source.ok_or_else(|| roka_core::refuse("not_stuck"))?;
    tx.note("source", source.as_str());
    tx.note("why", input.why.as_str());
    tx.about("received", id);
    Ok(())
}

/// Lets go of what came, once it is old.
pub(crate) async fn forget_old(cx: Context) -> Result<()> {
    let caller = Caller::system("hooks");
    cx.transaction(
        &caller,
        &Action::new("hooks.forget_received"),
        |tx| async move {
            tx.execute(
                "DELETE FROM roka_hooks.received WHERE at < $1",
                &[&(tx.now() - KEPT)],
            )
            .await?;
            Ok(())
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn got<'a>(headers: &'a HeaderMap, body: &'a [u8], secret: &'a str) -> Arrived<'a> {
        Arrived {
            headers,
            query: "",
            body,
            secret,
            from: None,
            now: Timestamp::from_second(1_614_265_330).unwrap(),
        }
    }

    #[test]
    fn each_way_of_seeing_it_is_from_there() {
        let mut headers = HeaderMap::new();
        let body = br#"{"test": 2432232314}"#;
        for (n, v) in [
            ("webhook-id", "msg_p5jXN8AQM9LWM0D4loKWxJek"),
            ("webhook-timestamp", "1614265330"),
            (
                "webhook-signature",
                "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=",
            ),
        ] {
            headers.insert(n, HeaderValue::from_static(v));
        }
        let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        assert_eq!(
            verify(Verify::StandardWebhooks, &got(&headers, body, secret)).as_deref(),
            Some("msg_p5jXN8AQM9LWM0D4loKWxJek")
        );
        assert_eq!(
            verify(Verify::StandardWebhooks, &got(&headers, b"{}", secret)),
            None
        );
        let mut token = HeaderMap::new();
        token.insert("x-token", HeaderValue::from_static("a long secret"));
        let how = Verify::Token {
            header: "x-token",
            id: "/event/id",
        };
        let body = br#"{"event": {"id": 7}}"#;
        assert_eq!(
            verify(how, &got(&token, body, "a long secret")).as_deref(),
            Some("7")
        );
        assert_eq!(verify(how, &got(&token, body, "another secret")), None);
        // Without an id it cannot be known when it comes again: it is not taken.
        assert_eq!(verify(how, &got(&token, b"{}", "a long secret")), None);
        // A body signed in hex is known again only by what the signature covers: an id in a header beside it is none.
        let mut signed = HeaderMap::new();
        signed.insert(
            "x-signature",
            HeaderValue::from_static(
                "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17",
            ),
        );
        signed.insert("x-delivery", HeaderValue::from_static("d1"));
        let by_header = Verify::BodyHmac {
            header: "x-signature",
            prefix: "sha256=",
            id: "header:x-delivery",
        };
        assert_eq!(
            verify(
                by_header,
                &got(&signed, b"Hello, World!", "It's a Secret to Everybody")
            ),
            None
        );
    }
}
