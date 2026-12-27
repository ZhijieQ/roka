//! What other systems send here: `POST /api/inbound/{source}` (GET too, where a source sends so). Each source is said in code: how
//! it is seen to be from it, how the same thing sent again is known, and what is done with it. What is not from it is refused (401)
//! and kept nowhere; what is, is kept and answered at once, in the words that system wants to hear, and done by a task as the
//! source's own account, which the people who run the system choose. What cannot be done waits for a person, with what came, for
//! thirty days.

mod arrive;
mod doing;
mod looked_at;
mod sources;

use std::{collections::BTreeMap, net::IpAddr, sync::Arc};

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::future::BoxFuture;
use jiff::Timestamp;
use roka_core::{Context, Permission, Result, Shared, Tx};
use roka_guard::{Place, Purpose};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

pub use self::sources::Sources;
pub(crate) use self::{
    arrive::{described, forget_known, router},
    doing::{Taking, Telling},
    looked_at::{again, let_go, received, set_source, sources, stuck, there},
};
use crate::sign;

pub(crate) const SECRET: Place = Place {
    purpose: Purpose::Field,
    table: "roka_hooks.source",
    id: "id",
    column: "secret",
    marked: false,
};
/// What came of a source that has it sealed ([`Inbound::sealed`]).
pub(crate) const BODY: Place = Place {
    purpose: Purpose::Field,
    table: "roka_hooks.received",
    id: "id",
    column: "sealed",
    marked: false,
};

/// Something that came to the address of a source, as that source's code looks at it.
pub struct Arrived<'a> {
    pub method: &'a Method,
    pub headers: &'a HeaderMap,
    /// What stood behind the address (`key=…&echostr=…`), as it came: some sign nothing and are known by a secret there.
    pub query: &'a str,
    pub body: &'a Bytes,
    /// The secret whoever runs the system set for the source.
    pub secret: &'a str,
    /// Where it came from, where that is known.
    pub from: Option<IpAddr>,
    pub now: Timestamp,
    pub(crate) shared: &'a Shared,
}

impl Arrived<'_> {
    /// A header, where it is text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
    /// Something the system was given at the start, by its type: what opens what this source seals.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.shared.get()
    }
}

/// What it is, as whoever knows the source sees it.
#[derive(Clone, Debug)]
pub enum Arrival {
    /// It is not from that source: 401, and nothing of it is kept.
    NotFromThere,
    /// It only asks whether the address is ours, mostly when that is set down there: answered so, and nothing kept or done.
    Hello(Answer),
    /// Something to be done.
    Message(Message),
}

impl Arrival {
    /// Where it is a message, answered so and not only that it was taken (`Answer::text("success")`): some send it again until
    /// they hear a certain word.
    #[must_use]
    pub fn answered(self, answer: Answer) -> Self {
        match self {
            Self::Message(message) => Self::Message(message.answered(answer)),
            other @ (Self::NotFromThere | Self::Hello(_)) => other,
        }
    }
}

/// A message of a source, as it is kept and done.
#[derive(Clone, Debug)]
pub struct Message {
    id: String,
    body: Bytes,
    kept: BTreeMap<String, String>,
    answer: Answer,
    dated: bool,
}

impl Message {
    /// `id` is what the source calls it, the same for the same thing sent again; `body` is what is done, as whoever does it reads it:
    /// opened, where it came sealed.
    pub fn new(id: impl Into<String>, body: impl Into<Bytes>) -> Self {
        Self {
            id: id.into(),
            body: body.into(),
            kept: BTreeMap::new(),
            answer: Answer::default(),
            dated: false,
        }
    }
    /// Something beside the body whoever does it needs: a header, a word behind the address. Nothing else of those is kept.
    #[must_use]
    pub fn keep(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.kept.insert(name.into(), value.into());
        self
    }
    /// What the source is answered; without it, that it was taken (204).
    #[must_use]
    pub fn answered(self, answer: Answer) -> Self {
        Self { answer, ..self }
    }
    /// What shows it is from there holds when it was sent, and an old one was not taken for it: it need not be known for a year that
    /// it came.
    #[must_use]
    pub fn dated(self) -> Self {
        Self {
            dated: true,
            ..self
        }
    }
}

/// What a source is answered at once.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: StatusCode,
    /// Its content type; none, no content.
    pub kind: Option<&'static str>,
    pub body: Bytes,
}

/// 204: it was taken.
impl Default for Answer {
    fn default() -> Self {
        Self {
            status: StatusCode::NO_CONTENT,
            kind: None,
            body: Bytes::new(),
        }
    }
}

impl Answer {
    /// 200 with these words.
    pub fn text(words: impl Into<String>) -> Self {
        Self::of("text/plain; charset=utf-8", words.into())
    }
    /// 200 with this as JSON.
    pub fn json(what: &impl Serialize) -> Result<Self> {
        Ok(Self::of("application/json", serde_json::to_vec(what)?))
    }
    /// 200 with something of this content type.
    pub fn of(kind: &'static str, body: impl Into<Bytes>) -> Self {
        Self {
            status: StatusCode::OK,
            kind: Some(kind),
            body: body.into(),
        }
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        let mut response = (self.status, self.body).into_response();
        response.headers_mut().remove(header::CONTENT_TYPE);
        if let Some(kind) = self.kind {
            let kind = HeaderValue::from_static(kind);
            response.headers_mut().insert(header::CONTENT_TYPE, kind);
        }
        response
    }
}

/// How what came to a source's address is seen: one of [`Verify`], or a closure of one's own, `|got: &Arrived<'_>| -> Arrival`.
pub trait Judge: Send + Sync + 'static {
    fn judge(&self, got: &Arrived<'_>) -> Arrival;
    /// Whether this can be the secret of the source: else every message of it would fail.
    fn fits(&self, _secret: &str) -> bool {
        true
    }
}

impl<F: Fn(&Arrived<'_>) -> Arrival + Send + Sync + 'static> Judge for F {
    fn judge(&self, got: &Arrived<'_>) -> Arrival {
        self(got)
    }
}

/// The usual ways a source is seen to be the one it says. What any of them gives can be answered otherwise by a closure around it:
/// `|got: &Arrived<'_>| WAY.judge(got).answered(Answer::text("success"))`.
#[derive(Clone, Copy, Debug)]
pub enum Verify {
    /// Standard Webhooks: `webhook-id`, `webhook-timestamp`, `webhook-signature`, with the secret of the source. The same thing
    /// sent again has the same `webhook-id`.
    StandardWebhooks,
    /// The HMAC-SHA256 of the body in hexadecimal, in `header`, behind `prefix` (`X-Hub-Signature-256: sha256=…`); the same thing
    /// sent again has the same value at `id`, a JSON pointer into the body (`/id`), which the signature covers. When it was sent is
    /// not signed: it is known for a year that it came, and one older than that sent again is done again.
    BodyHmac {
        header: &'static str,
        prefix: &'static str,
        id: &'static str,
    },
    /// The secret itself in `header`; the same thing sent again has the same value at `id`, a JSON pointer into the body (`/id`)
    /// or a header (`header:X-Delivery`). Nothing is signed: who has the token can send anything as new, and one older than a year
    /// is done again.
    Token {
        header: &'static str,
        id: &'static str,
    },
}

impl Judge for Verify {
    fn judge(&self, got: &Arrived<'_>) -> Arrival {
        let dated = matches!(self, Self::StandardWebhooks);
        match self.its_id(got).filter(|_| got.method == Method::POST) {
            Some(id) => Arrival::Message(Message {
                dated,
                ..Message::new(id, got.body.clone())
            }),
            None => Arrival::NotFromThere,
        }
    }
    /// Standard Webhooks signs with the bytes of a base64 secret.
    fn fits(&self, secret: &str) -> bool {
        !matches!(self, Self::StandardWebhooks) || sign::fits(secret)
    }
}

impl Verify {
    /// Its id where it is from the source.
    fn its_id(&self, got: &Arrived<'_>) -> Option<String> {
        let id_at = |at: &str| -> Option<String> {
            if let Some(name) = at.strip_prefix("header:") {
                return got.header(name).map(str::to_owned);
            }
            said_at(&serde_json::from_slice(got.body).ok()?, at)
        };
        match *self {
            Self::StandardWebhooks => {
                let (id, at, said) = (
                    got.header("webhook-id")?,
                    got.header("webhook-timestamp")?,
                    got.header("webhook-signature")?,
                );
                sign::verify(got.secret, id, at, said, got.body, got.now.as_second())
                    .then(|| id.to_owned())
            }
            // What tells the same one again has to be signed with it: a header beside the signature could be changed to replay it.
            Self::BodyHmac { header, prefix, id } if !id.starts_with("header:") => {
                sign::body_hmac(got.secret, prefix, got.header(header)?, got.body)
                    .then(|| id_at(id))?
            }
            Self::BodyHmac { .. } => None,
            Self::Token { header, id } => {
                sign::same(got.header(header)?, got.secret).then(|| id_at(id))?
            }
        }
    }
}

/// A number or a word at a place of the body, a JSON pointer.
fn said_at(body: &Value, at: &str) -> Option<String> {
    match body.pointer(at)? {
        Value::String(said) => Some(said.clone()),
        Value::Number(said) => Some(said.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// What another system sent, as its source's code gets it.
#[derive(Clone, Debug)]
pub struct Received {
    pub source: String,
    /// What the source calls it: the same for the same thing sent again.
    pub id: String,
    pub body: Bytes,
    /// What was kept beside the body: the headers named with [`Inbound::keeps`], what [`Message::keep`] gave.
    pub kept: BTreeMap<String, String>,
    pub at: Timestamp,
}

impl Received {
    /// The body, read as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| roka_core::refuse("body_invalid"))
    }
    /// What it is about is not there yet, and will be: `return Err(got.not_yet("the order"))`. Nothing of it is done, and it is tried
    /// again after a minute, five, half an hour, two hours and eight; then it stops, and waits for a person. A refusal is not tried
    /// again.
    pub fn not_yet(&self, what: &str) -> roka_core::Error {
        let (source, id) = (&self.source, &self.id);
        anyhow::anyhow!("{what} is not there yet, of which {source} says something in {id}").into()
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

type Take = Arc<dyn Fn(Tx, Received) -> BoxFuture<'static, Result<()>> + Send + Sync>;
type Told = Arc<dyn Fn(Tx, Stopped) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// What a module says of a source.
#[derive(Clone)]
enum Says {
    /// How it is seen, and what does all it sends.
    All(Arc<dyn Judge>, Take),
    /// How it is seen, and the field of the body that says the type of a message.
    ByType(Arc<dyn Judge>, &'static str),
    /// What does the messages of these types.
    Types(Vec<&'static str>, Take),
}

/// Another system that sends here: all it sends, or (several modules each their own) the messages of some types.
#[derive(Clone)]
pub struct Inbound {
    pub name: &'static str,
    says: Says,
    /// The number the other system knows it by, out of what it sent.
    about: Option<&'static str>,
    keeps: Vec<&'static str>,
    sealed: bool,
    needs: Vec<&'static str>,
    /// Told of what stopped.
    stopped: Option<Told>,
}

fn taken<F, Fut>(take: F) -> Take
where
    F: Fn(Tx, Received) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move |tx, got| Box::pin(take(tx, got)))
}

impl Inbound {
    fn says(name: &'static str, says: Says) -> Self {
        Self {
            name,
            says,
            about: None,
            keeps: Vec::new(),
            sealed: false,
            needs: Vec::new(),
            stopped: None,
        }
    }

    /// `seen` tells what is from there ([`Verify`], or a closure); `take` does what it sent, in a transaction, as the source's
    /// account: a refusal is not tried again, and waits for a person.
    pub fn new<F, Fut>(name: &'static str, seen: impl Judge, take: F) -> Self
    where
        F: Fn(Tx, Received) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self::says(name, Says::All(Arc::new(seen), taken(take)))
    }

    /// A source whose messages say their type in a top-level JSON field (`"type"`) and go each to the module it is of: said once,
    /// beside what those modules take ([`Inbound::types`]).
    pub fn by_type(name: &'static str, seen: impl Judge, field: &'static str) -> Self {
        Self::says(name, Says::ByType(Arc::new(seen), field))
    }

    /// The messages of these types of a source that is said with [`Inbound::by_type`] (`["payment.succeeded"]`): no two take the
    /// same type.
    pub fn types<F, Fut>(name: &'static str, types: &[&'static str], take: F) -> Self
    where
        F: Fn(Tx, Received) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self::says(name, Says::Types(types.to_vec(), taken(take)))
    }

    /// Where the body says which one it is about, as people on both sides call it (`/order/id`, a JSON pointer): shown with what
    /// could not be done. Without it there is only the number of the message, which nobody knows.
    #[must_use]
    pub fn about(self, at: &'static str) -> Self {
        Self {
            about: Some(at),
            ..self
        }
    }

    /// Headers whoever does it needs (`["x-github-event"]`), in [`Received::kept`]. No others are kept: one of them may be what
    /// shows it is from there.
    #[must_use]
    pub fn keeps(mut self, headers: &[&'static str]) -> Self {
        self.keeps.extend(headers);
        self
    }

    /// What it sends is kept sealed, and nobody who looks at what stopped is shown it.
    #[must_use]
    pub fn sealed(self) -> Self {
        Self {
            sealed: true,
            ..self
        }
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
}

/// An id for the secret of a source, which the seal is bound to.
fn name_id(name: &str) -> Uuid {
    roka_guard::id_of_name("source", name)
}

/// What came, out of the row it is kept in.
fn opened(
    cx: &Context,
    id: Uuid,
    body: Option<Vec<u8>>,
    sealed: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    Ok(match sealed {
        Some(sealed) => cx.keys.open(&BODY, id, &sealed)?,
        None => body.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn its_id(
        how: Verify,
        headers: &HeaderMap,
        body: &'static [u8],
        secret: &str,
    ) -> Option<String> {
        let seen = how.judge(&Arrived {
            method: &Method::POST,
            headers,
            query: "",
            body: &Bytes::from_static(body),
            secret,
            from: None,
            now: Timestamp::from_second(1_614_265_330).unwrap(),
            shared: &Shared::default(),
        });
        match seen {
            Arrival::Message(message) => {
                assert_eq!(message.dated, matches!(how, Verify::StandardWebhooks));
                Some(message.id)
            }
            Arrival::NotFromThere | Arrival::Hello(_) => None,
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
            its_id(Verify::StandardWebhooks, &headers, body, secret).as_deref(),
            Some("msg_p5jXN8AQM9LWM0D4loKWxJek")
        );
        assert_eq!(
            its_id(Verify::StandardWebhooks, &headers, b"{}", secret),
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
            its_id(how, &token, body, "a long secret").as_deref(),
            Some("7")
        );
        assert_eq!(its_id(how, &token, body, "another secret"), None);
        // Without an id it cannot be known when it comes again: it is not taken.
        assert_eq!(its_id(how, &token, b"{}", "a long secret"), None);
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
            its_id(
                by_header,
                &signed,
                b"Hello, World!",
                "It's a Secret to Everybody"
            ),
            None
        );
    }
}
