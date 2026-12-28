use std::sync::{Arc, Mutex, PoisonError};

use axum::{
    Json,
    body::Body,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use futures_util::StreamExt;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use roka_core::{
    Exported, Groups, InList, Named, Page, Reader, Refusal, Result, Schema, WhyNot, Written,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use uuid::Uuid;

use crate::Problem;

/// So many that went into the bin are named in one answer.
const AT_MOST_SAID: usize = 50;

/// An answer, ready to be sent: what an [`Output`] makes of itself.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Bytes,
    pub(crate) cookie: Option<String>,
    /// What is in it is shown this once: it is not kept for the same request.
    pub(crate) secret: bool,
    pub(crate) replayed: bool,
    /// What went into the bin with it, for who wants to take it back at once: `order/0197…`, one after another.
    in_bin: Option<String>,
    /// Instead of a body: a file, sent as it is made. Only of what is asked for (GET), which is kept for nobody.
    pub(crate) file: Option<File>,
    /// Records it names, whose labels are still to be asked for ([`Reply::labelled`]): until then nothing stands there.
    refs: Vec<Named>,
    /// Why something cannot be done, as a form says it: looked at as what it is refused with.
    pub(crate) whys: Vec<WhyNot>,
}

/// It is sent once: whoever sends it takes it out.
#[derive(Clone)]
pub(crate) struct File(Arc<Mutex<Option<Exported>>>);
impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("File").finish_non_exhaustive()
    }
}

impl File {
    fn response(&self) -> Response {
        let file = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(file) = file else {
            return Problem(anyhow::anyhow!("the file was sent already").into()).into_response();
        };
        let name = utf8_percent_encode(&file.name, NON_ALPHANUMERIC);
        let headers = [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename*=UTF-8''{name}"),
            ),
        ];
        let told = |one: Result<Bytes>| {
            // He sees that it broke off, for the end is missing; why is in the log.
            one.map_err(|error| {
                tracing::error!(%error, "a file broke off while it was made");
                std::io::Error::other("it broke off")
            })
        };
        (headers, Body::from_stream(file.bytes.map(told))).into_response()
    }
}

impl Reply {
    pub(crate) fn file(it: Exported) -> Self {
        Self {
            status: 200,
            file: Some(File(Arc::new(Mutex::new(Some(it))))),
            ..Self::default()
        }
    }
    /// 204.
    pub fn empty() -> Self {
        Self {
            status: 204,
            ..Self::default()
        }
    }
    pub fn json(status: u16, body: &impl Serialize) -> Result<Self> {
        let Written { json, refs } = Written::of(body)?;
        Ok(Self {
            status,
            body: json.into(),
            refs,
            ..Self::default()
        })
    }
    /// What is JSON already.
    pub fn written(status: u16, body: Bytes) -> Self {
        Self {
            status,
            body,
            ..Self::default()
        }
    }
    /// Many at once are looked for in the bin itself. `himself`: he sits in the seat of another, and this was not done as that one.
    pub(crate) fn says_in_bin(&mut self, these: &[(&'static str, Uuid)], himself: bool) {
        let so = if himself { ";himself" } else { "" };
        if (1..=AT_MOST_SAID).contains(&these.len()) {
            let all: Vec<_> = these
                .iter()
                .map(|(kind, id)| format!("{kind}/{id}{so}"))
                .collect();
            self.in_bin = Some(all.join(", "));
        }
    }
    /// With what the records are called that it names.
    pub(crate) async fn labelled(mut self, by: &Reader) -> Result<Self> {
        if !self.refs.is_empty() {
            let written = Written {
                json: self.body.into(),
                refs: std::mem::take(&mut self.refs),
            };
            self.body = by.labelled(written).await?.into();
        }
        Ok(self)
    }
    /// It names records whose labels are to be asked for.
    pub(crate) fn names_any(&self) -> bool {
        !self.refs.is_empty()
    }
    /// With a `Set-Cookie`.
    #[must_use]
    pub fn with_cookie(self, cookie: String) -> Self {
        Self {
            cookie: Some(cookie),
            ..self
        }
    }
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        if let Some(file) = &self.file {
            return file.response();
        }
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        let empty = self.body.is_empty();
        let mut response = (status, self.body).into_response();
        let headers = response.headers_mut();
        if empty {
            headers.remove(header::CONTENT_TYPE);
        } else {
            let json = HeaderValue::from_static("application/json");
            headers.insert(header::CONTENT_TYPE, json);
        }
        if let Some(cookie) = self.cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
            headers.insert(header::SET_COOKIE, cookie);
        }
        if let Some(these) = self
            .in_bin
            .and_then(|these| HeaderValue::from_str(&these).ok())
        {
            headers.insert("in-bin", these);
        }
        if self.replayed {
            headers.insert("idempotent-replayed", HeaderValue::from_static("true"));
        }
        response
    }
}

/// How it is kept for when the same request comes again.
#[derive(Serialize, Deserialize)]
struct Kept {
    status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_bin: Option<String>,
}

impl Serialize for Reply {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let body = (!self.body.is_empty() && !self.secret)
            .then(|| serde_json::from_slice(&self.body))
            .transpose()
            .map_err(serde::ser::Error::custom)?;
        Kept {
            status: self.status,
            body,
            secret: self.secret,
            in_bin: self.in_bin.clone(),
        }
        .serialize(s)
    }
}
impl<'de> Deserialize<'de> for Reply {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let kept = Kept::deserialize(d)?;
        let body = match kept.body {
            Some(body) => serde_json::to_vec(&body).map_err(serde::de::Error::custom)?,
            None => Vec::new(),
        };
        Ok(Self {
            status: kept.status,
            body: body.into(),
            secret: kept.secret,
            in_bin: kept.in_bin,
            ..Self::default()
        })
    }
}

impl Reply {
    /// The same again. What was shown once is not shown twice, and it is said so.
    pub(crate) fn again(self) -> Self {
        if !self.secret {
            return Self {
                replayed: true,
                ..self
            };
        }
        let problem = Problem(Refusal::conflict("shown_once").into());
        Self {
            status: 409,
            body: problem.json().into(),
            replayed: true,
            ..Self::default()
        }
    }
}

/// What a handler can give back: `Json<T>` (200), `Created<T>` (201), a `Page<T>` of a list, `()` (204); `Option<Json<T>>` where he
/// may not see it any more once it is done ([`Reader::open_maybe`](roka_core::Reader::open_maybe)): 204 then.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no answer of a route",
    note = "give back `Result<Json<T>>`, `Result<Created<T>>` or `Result<()>`, with `#[derive(Serialize, Schema)]` on T"
)]
pub trait Output: Send + 'static {
    const STATUS: u16;
    /// Whether there may be nothing to say: 204 then, whatever the status is otherwise.
    const MAYBE: bool = false;
    /// What it looks like; none where there is no body.
    fn schema() -> Option<Value>;
    fn reply(self) -> Result<Reply>;
}

impl<T: Serialize + Schema + Send + 'static> Output for Json<T> {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        Some(T::schema())
    }
    fn reply(self) -> Result<Reply> {
        Reply::json(200, &self.0)
    }
}

impl<T: Serialize + Schema + Send + 'static> Output for Option<Json<T>> {
    const STATUS: u16 = 200;
    const MAYBE: bool = true;
    fn schema() -> Option<Value> {
        Some(T::schema())
    }
    fn reply(self) -> Result<Reply> {
        self.map_or_else(|| Ok(Reply::empty()), Output::reply)
    }
}

/// Something new was made: 201.
#[derive(Clone, Copy, Debug)]
pub struct Created<T>(pub T);

impl<T: Serialize + Schema + Send + 'static> Output for Created<T> {
    const STATUS: u16 = 201;
    fn schema() -> Option<Value> {
        Some(T::schema())
    }
    fn reply(self) -> Result<Reply> {
        Reply::json(201, &self.0)
    }
}

impl<T: Serialize + Schema + Send + 'static> Output for Page<T> {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        Some(<Self as Schema>::schema())
    }
    fn reply(self) -> Result<Reply> {
        Reply::json(200, &self)
    }
}

/// A list, or the file of all of it, as it was asked for.
pub(crate) enum Listed<T> {
    Page(Page<T>),
    WithCan(Page<InList<T>>),
    InGroups(Groups<InList<T>>),
    File(Exported),
}

impl<T: Serialize + Schema + Send + 'static> Output for Listed<T> {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        <Page<T> as Output>::schema()
    }
    fn reply(self) -> Result<Reply> {
        match self {
            Self::Page(page) => page.reply(),
            Self::WithCan(page) => page.reply(),
            Self::InGroups(groups) => Json(groups).reply(),
            Self::File(file) => Ok(Reply::file(file)),
        }
    }
}

impl Output for () {
    const STATUS: u16 = 204;
    fn schema() -> Option<Value> {
        None
    }
    fn reply(self) -> Result<Reply> {
        Ok(Reply::empty())
    }
}
