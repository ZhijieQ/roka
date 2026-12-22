use std::{borrow::Cow, time::Duration};

use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use roka_core::{Error, Refusal};
use serde::Serialize;

/// What every request that came to nothing is answered with, in the form of RFC 9457. What went wrong inside is only in the log,
/// under the number given here.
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
}

#[derive(Serialize)]
struct Said<'a> {
    code: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    reason: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    permission: &'a str,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    faults: &'a [roka_core::Fault],
}

fn said(no: &Refusal) -> Said<'_> {
    Said {
        code: &no.code,
        reason: &no.reason,
        permission: &no.permission,
        faults: &no.faults,
    }
}

impl Problem {
    /// The no it is told as: that the database is away passes, and who asked may ask the same again.
    fn refusal(&self) -> Option<Cow<'_, Refusal>> {
        match self.0.refusal() {
            Some(no) => Some(Cow::Borrowed(no)),
            None => self.0.is_database_away().then(|| {
                let no = Refusal::new(503, "database_away").again_in(Duration::from_secs(1));
                Cow::Owned(no)
            }),
        }
    }

    pub fn status(&self) -> StatusCode {
        let status = self.refusal().map_or(500, |no| no.status);
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// As it is sent, without the rest of an answer.
    pub fn json(&self) -> Vec<u8> {
        let status = self.status();
        let refusal = self.refusal();
        let trace = match &self.0 {
            Error::Refused(_) => None,
            Error::Failed(error) => {
                let trace = roka_telemetry::trace_id(&tracing::Span::current());
                tracing::error!(error = format!("{error:#}"), "request failed");
                trace.map(|t| t.to_string())
            }
        };
        let body = Body {
            r#type: "about:blank",
            title: status.canonical_reason().unwrap_or_default(),
            status: status.as_u16(),
            refusal: refusal.as_deref().map(said),
            trace,
        };
        serde_json::to_vec(&body).unwrap_or_default()
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut response = (self.status(), self.json()).into_response();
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
