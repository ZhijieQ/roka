use std::{borrow::Cow, time::Duration};

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use roka_core::{Error, Refusal, Tells, WhyNot};
use serde::Serialize;

/// What every request that came to nothing is answered with, in the form of RFC 9457. What went wrong inside is only in the log,
/// under the number given here; in development it stands in `cause` too.
#[derive(Debug)]
pub struct Problem(pub Error);

impl<E: Into<Error>> From<E> for Problem {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

#[derive(Serialize)]
struct Body<'a> {
    r#type: &'static str,
    title: &'static str,
    status: u16,
    #[serde(flatten)]
    refusal: Option<Said<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<String>,
}

/// The same answer with what went wrong in it, which goes along in the response: `around::logged` puts it in its place where the
/// system is being written, and nobody else sees it.
#[derive(Clone)]
pub(crate) struct WithCause(pub Vec<u8>);

#[derive(Serialize)]
struct Said<'a> {
    code: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    reason: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    permission: &'a str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    faults: &'a [roka_core::Fault],
    #[serde(skip_serializing_if = "Tells::is_empty")]
    values: &'a Tells,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    others: &'a [WhyNot],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    about: &'a [serde_json::Value],
}

fn said(no: &Refusal) -> Said<'_> {
    Said {
        code: &no.code,
        reason: &no.reason,
        permission: &no.permission,
        faults: &no.faults,
        values: &no.values,
        others: &no.others,
        about: &no.about,
    }
}

impl Problem {
    /// The no it is told as: that the database is away, or that somebody else holds on to what he wants to change, passes, and who asked may ask the same again.
    fn refusal(&self) -> Option<Cow<'_, Refusal>> {
        match self.0.refusal() {
            Some(no) => Some(Cow::Borrowed(no)),
            None => {
                let code = if self.0.is_database_away() {
                    "database_away"
                } else if self.0.is_held_up() {
                    "busy"
                } else {
                    return None;
                };
                let no = Refusal::new(503, code).again_in(Duration::from_secs(1));
                Some(Cow::Owned(no))
            }
        }
    }

    pub fn status(&self) -> StatusCode {
        let status = self.refusal().map_or(500, |no| no.status);
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// As it is sent, without the rest of an answer.
    pub fn json(&self) -> Vec<u8> {
        self.said(false)
    }
    /// The same with its cause, where the system is one that is being made.
    pub(crate) fn said(&self, with_cause: bool) -> Vec<u8> {
        if let Error::Failed(error) = &self.0 {
            tracing::error!(error = format!("{error:#}"), "request failed");
        }
        self.written(with_cause)
    }
    fn written(&self, with_cause: bool) -> Vec<u8> {
        let status = self.status();
        let refusal = self.refusal();
        let (trace, cause) = match &self.0 {
            Error::Refused(_) => (None, None),
            Error::Failed(error) => {
                let trace = roka_telemetry::trace_id(&tracing::Span::current());
                let cause = with_cause.then(|| format!("{error:#}"));
                (trace.map(|t| t.to_string()), cause)
            }
        };
        let body = Body {
            r#type: "about:blank",
            title: status.canonical_reason().unwrap_or_default(),
            status: status.as_u16(),
            refusal: refusal.as_deref().map(said),
            trace,
            cause,
        };
        serde_json::to_vec(&body).unwrap_or_default()
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut response = (self.status(), self.json()).into_response();
        if matches!(self.0, Error::Failed(_)) {
            let with_cause = WithCause(self.written(true));
            response.extensions_mut().insert(with_cause);
        }
        let headers = response.headers_mut();
        let json = HeaderValue::from_static("application/problem+json");
        headers.insert(header::CONTENT_TYPE, json);
        if let Some(no) = self.refusal() {
            if let Some(after) = no.after {
                let after = after.as_secs_f64().ceil().max(1.0);
                if let Ok(after) = HeaderValue::from_str(&after.to_string()) {
                    headers.insert(header::RETRY_AFTER, after);
                }
            }
            if no.replayed {
                headers.insert("idempotent-replayed", HeaderValue::from_static("true"));
            }
        }
        response
    }
}
