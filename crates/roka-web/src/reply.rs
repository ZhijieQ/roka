use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use roka_core::{Page, Refusal, Result, Schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::Problem;

/// An answer, ready to be sent.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Bytes,
    pub(crate) cookie: Option<String>,
    /// What is in it is shown this once: it is not kept for the same request.
    pub(crate) secret: bool,
    pub(crate) replayed: bool,
}

impl Reply {
    /// 204.
    pub fn empty() -> Self {
        Self {
            status: 204,
            ..Self::default()
        }
    }
    pub fn json(status: u16, body: &impl Serialize) -> Result<Self> {
        Ok(Self {
            status,
            body: serde_json::to_vec(body)?.into(),
            ..Self::default()
        })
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

impl Output for () {
    const STATUS: u16 = 204;
    fn schema() -> Option<Value> {
        None
    }
    fn reply(self) -> Result<Reply> {
        Ok(Reply::empty())
    }
}

impl Output for Reply {
    const STATUS: u16 = 204;
    fn schema() -> Option<Value> {
        None
    }
    fn reply(self) -> Result<Reply> {
        Ok(self)
    }
}
