//! What a refusal is in gRPC: a status, and beside it all that the address said, as `google.rpc.Status` has it.

use std::collections::BTreeMap;

use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Response, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use prost::Message;
use roka_core::Refusal;
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) const STATUS: HeaderName = HeaderName::from_static("grpc-status");
pub(crate) const SAID: HeaderName = HeaderName::from_static("grpc-message");
pub(crate) const DETAILS: HeaderName = HeaderName::from_static("grpc-status-details-bin");
pub(crate) const KIND: HeaderValue = HeaderValue::from_static("application/grpc");

/// What a message stands as in a header: a percent sign and what is not printed in another way.
const PRINTED: AsciiSet = CONTROLS.add(b'%');

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Code {
    Ok = 0,
    InvalidArgument = 3,
    DeadlineExceeded = 4,
    NotFound = 5,
    AlreadyExists = 6,
    PermissionDenied = 7,
    ResourceExhausted = 8,
    FailedPrecondition = 9,
    Aborted = 10,
    Unimplemented = 12,
    Internal = 13,
    Unavailable = 14,
    Unauthenticated = 16,
}

/// How a call ends that came to nothing.
#[derive(Debug)]
pub(crate) struct Ended {
    pub code: Code,
    said: String,
    details: Vec<u8>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Problem {
    title: String,
    status: u16,
    code: String,
    reason: String,
    permission: String,
    faults: Vec<Fault>,
    values: Map<String, Value>,
    trace: String,
    cause: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Fault {
    field: String,
    code: String,
    values: Map<String, Value>,
}

/// `google.rpc.Status`, and the three of `google/rpc/error_details.proto` that are told with it.
#[derive(Clone, PartialEq, Message)]
pub(crate) struct Rich {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    pub details: Vec<prost_types::Any>,
}
#[derive(Clone, PartialEq, Message)]
pub(crate) struct ErrorInfo {
    #[prost(string, tag = "1")]
    pub reason: String,
    #[prost(string, tag = "2")]
    domain: String,
    #[prost(btree_map = "string, string", tag = "3")]
    pub metadata: BTreeMap<String, String>,
}
#[derive(Clone, PartialEq, Message)]
struct RetryInfo {
    #[prost(message, optional, tag = "1")]
    retry_delay: Option<prost_types::Duration>,
}
#[derive(Clone, PartialEq, Message)]
struct BadRequest {
    #[prost(message, repeated, tag = "1")]
    field_violations: Vec<FieldViolation>,
}
#[derive(Clone, PartialEq, Message)]
struct FieldViolation {
    #[prost(string, tag = "1")]
    field: String,
    #[prost(string, tag = "2")]
    description: String,
    #[prost(string, tag = "3")]
    reason: String,
}

fn detail(name: &str, one: &impl Message) -> prost_types::Any {
    prost_types::Any {
        type_url: format!("type.googleapis.com/google.rpc.{name}"),
        value: one.encode_to_vec(),
    }
}

/// A value as text: what is text already as it is.
fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

impl Ended {
    pub(crate) fn new(code: Code, said: impl Into<String>) -> Self {
        Self {
            code,
            said: said.into(),
            details: Vec::new(),
        }
    }

    /// What an address of `system` said when it came to nothing: a problem (RFC 9457).
    pub(crate) fn of_problem(json: &[u8], again: Option<i64>, system: &str) -> Self {
        let problem: Problem = serde_json::from_slice(json).unwrap_or_default();
        let code = match (problem.status, problem.code.as_str()) {
            (401, _) => Code::Unauthenticated,
            (403, _) => Code::PermissionDenied,
            (404, _) => Code::NotFound,
            (409, "already_exists") => Code::AlreadyExists,
            (409, "changed_meanwhile" | "idempotency_conflict") => Code::Aborted,
            (422, "input_invalid") | (400 | 405 | 413 | 415, _) => Code::InvalidArgument,
            (429, _) => Code::ResourceExhausted,
            (408, _) | (503, "took_too_long") => Code::DeadlineExceeded,
            (503, _) => Code::Unavailable,
            (409 | 422, _) => Code::FailedPrecondition,
            (0..500, _) => Code::FailedPrecondition,
            _ => Code::Internal,
        };
        let mut metadata: BTreeMap<_, _> = problem
            .values
            .iter()
            .map(|(name, value)| (name.clone(), text(value)))
            .collect();
        let of_problem = [
            ("problem.status", problem.status.to_string()),
            ("problem.permission", problem.permission),
            ("problem.reason", problem.reason),
            ("problem.trace", problem.trace),
            ("problem.cause", problem.cause.clone()),
        ];
        let of_problem = of_problem.into_iter().filter(|(_, is)| !is.is_empty());
        metadata.extend(of_problem.map(|(name, is)| (name.to_owned(), is)));
        let info = ErrorInfo {
            reason: problem.code.clone(),
            domain: system.to_owned(),
            metadata,
        };
        let mut details = vec![detail("ErrorInfo", &info)];
        if !problem.faults.is_empty() {
            let each = problem.faults.into_iter().map(|fault| {
                let values = fault.values.iter();
                let values = values.map(|(name, value)| format!("{name}: {}", text(value)));
                let values: Vec<_> = values.collect();
                FieldViolation {
                    field: fault.field,
                    description: values.join(", "),
                    reason: fault.code,
                }
            });
            let bad = BadRequest {
                field_violations: each.collect(),
            };
            details.push(detail("BadRequest", &bad));
        }
        if let Some(seconds) = again {
            let retry = RetryInfo {
                retry_delay: Some(prost_types::Duration { seconds, nanos: 0 }),
            };
            details.push(detail("RetryInfo", &retry));
        }
        let said = [problem.cause, problem.code, problem.title];
        let said = said.into_iter().find(|one| !one.is_empty());
        let said = said.unwrap_or_default();
        let rich = Rich {
            code: code as i32,
            message: said.clone(),
            details,
        };
        Self {
            code,
            said,
            details: rich.encode_to_vec(),
        }
    }

    pub(crate) fn of(no: Refusal, system: &str) -> Self {
        let again = no.after.map(|after| {
            let whole = after.as_secs() + u64::from(after.subsec_nanos() > 0);
            i64::try_from(whole).unwrap_or(i64::MAX)
        });
        Self::of_problem(&roka_web::Problem::from(no).json(), again, system)
    }

    /// As it stands behind what was sent, or in its place.
    pub(crate) fn headers(&self) -> HeaderMap {
        let mut all = HeaderMap::new();
        all.insert(STATUS, HeaderValue::from(self.code as u8 as u16));
        if !self.said.is_empty() {
            let said = utf8_percent_encode(&self.said, &PRINTED).to_string();
            if let Ok(said) = HeaderValue::from_str(&said) {
                all.insert(SAID, said);
            }
        }
        if !self.details.is_empty()
            && let Ok(details) = HeaderValue::from_str(&STANDARD_NO_PAD.encode(&self.details))
        {
            all.insert(DETAILS, details);
        }
        all
    }

    /// The whole answer, where nothing else is said.
    pub(crate) fn alone(&self) -> Response<Body> {
        let mut answer = Response::new(Body::empty());
        *answer.headers_mut() = self.headers();
        answer.headers_mut().insert(header::CONTENT_TYPE, KIND);
        answer
    }
}

/// How a call ends that went well.
pub(crate) fn well() -> HeaderMap {
    Ended::new(Code::Ok, "").headers()
}
