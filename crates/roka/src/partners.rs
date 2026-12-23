//! Another system the program calls at an address the deployment sets (a carrier, a payment provider, a text-message service):
//! said once as a `Partner`, put in with `App::partner`, called by a task with `roka::partners::ask`, or `post` where it is JSON
//! there and back. Each has a breaker and a time a call may take (the `Side` of roka-calls), its trace goes along, every call that
//! changes something carries the key that makes it one however often the task tries it, and the answer is told apart: a refusal
//! waits for a person, a fault is tried again later. One without an address set is refused at once (`<its setting>_not_set`):
//! nothing gets better by waiting.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use bytes::Bytes;
use http::{HeaderName, HeaderValue, Method, Request, Response, header};
use roka_calls::Side;
pub use roka_calls::{Body, No, usual};
use roka_core::{Error, Result, refuse};
use roka_tasks::Job;
use serde_json::Value;

use crate::{EnvSetting, Settings};

/// A system outside at a fixed address: `Partner::new("payments", PAYMENTS_URL).key(OUR_KEY)`.
#[derive(Clone, Copy, Debug)]
pub struct Partner {
    /// What its breaker, its trace and its metrics are called.
    pub name: &'static str,
    /// The setting of the deployment that says where it is (optional: unset, its calls wait for a person).
    pub address: EnvSetting,
    /// The setting that holds what it knows us by, and how it is shown; none: nothing is sent.
    pub key: Option<(EnvSetting, Shown)>,
    /// How long one call may take.
    pub within: Duration,
    /// How many bytes of an answer are taken.
    pub most: usize,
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
            key: None,
            within: Duration::from_secs(10),
            most: 16 << 20,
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
    address: &'static str,
    at: Option<(String, Side)>,
    key: Option<(String, Shown)>,
    most: usize,
}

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

    pub(crate) fn of(partners: &[Partner], settings: &Settings) -> Self {
        let all = partners
            .iter()
            .map(|p| {
                let at = settings.get(&p.address).map(|url| {
                    let url = url.trim_end_matches('/');
                    (url.to_owned(), Side::new(p.name, p.within))
                });
                let key = p.key.and_then(|(setting, shown)| {
                    let key = settings.get(&setting)?;
                    Some((key.to_owned(), shown))
                });
                let made = Made {
                    address: p.address.name,
                    at,
                    key,
                    most: p.most,
                };
                (p.name, made)
            })
            .collect();
        Self {
            all,
            http: roka_calls::Http::default(),
        }
    }

    fn made(&self, partner: &Partner) -> Result<(&Made, &str, &Side)> {
        let made = self.all.get(partner.name).ok_or_else(|| {
            Error::from(anyhow::anyhow!(
                "the partner {} is not put in: App::partner",
                partner.name
            ))
        })?;
        let (at, side) = made
            .at
            .as_ref()
            .ok_or_else(|| refuse(format!("{}_not_set", made.address.to_lowercase())))?;
        Ok((made, at, side))
    }
}

/// Where a partner is and what it knows us by, for what makes a request that is signed.
pub struct Access {
    pub address: String,
    pub key: Option<String>,
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access").finish_non_exhaustive()
    }
}

/// See [`Access`]: to sign a request by, not to send it oneself.
pub fn access(job: &Job, partner: &Partner) -> Result<Access> {
    let partners: Arc<Partners> = job.shared()?;
    let (made, at, _) = partners.made(partner)?;
    Ok(Access {
        address: at.to_owned(),
        key: made.key.as_ref().map(|(key, _)| key.clone()),
    })
}

/// Sends a partner a request as whoever knows it made it (its path or its whole address, method, headers, a body of bytes or of a
/// stream), and has the answer read by whoever knows it: `read` is given any answer that came, whatever its status, and says what
/// it is. `Ok` is one to go on with, a refusal the business goes on with (a card that is declined) too; [`No::Refused`] gives the
/// task up to a person; [`No::Broken`] is tried again later, through the breaker, as no answer is. [`usual`] reads by the status.
///
/// `key` goes along as the Idempotency-Key, the same for every try of the same thing; only a request that changes nothing or that
/// may come twice by its method (not POST, not PATCH) does without. One that would go anywhere but to the partner, or lacks its
/// key, is refused (`<partner>_request_unfit`): it would be the same the next time.
pub async fn ask<B, O>(
    job: &Job,
    partner: &Partner,
    key: Option<&str>,
    request: Request<B>,
    read: impl FnOnce(Response<Bytes>) -> std::result::Result<O, No<String>>,
) -> Result<O>
where
    B: Into<Body>,
{
    let partners: Arc<Partners> = job.shared()?;
    let (made, at, side) = partners.made(partner)?;
    let mut request = request.map(Into::into);
    let unfit = |why: &str| {
        tracing::error!(partner = partner.name, why, "a request that is not sent");
        refuse(format!("{}_request_unfit", partner.name))
    };
    let to = roka_calls::within(at, request.uri()).ok_or_else(|| unfit("it goes elsewhere"))?;
    let secret = |value: &str| {
        let mut value = HeaderValue::from_str(value).ok()?;
        value.set_sensitive(true);
        Some(value)
    };
    match key {
        Some(key) => {
            let key = HeaderValue::from_str(key).map_err(|_| unfit("its key is no header"))?;
            request.headers_mut().insert("idempotency-key", key);
        }
        None if [Method::POST, Method::PATCH].contains(request.method()) => {
            return Err(unfit("it has no key, and may be done twice"));
        }
        None => {}
    }
    if let Some((key, shown)) = &made.key {
        let header = match shown {
            Shown::Bearer => Some((header::AUTHORIZATION, format!("Bearer {key}"))),
            Shown::In(name) => Some((HeaderName::from_static(name), key.clone())),
            Shown::Kept => None,
        };
        if let Some((name, value)) = header {
            let value = secret(&value).ok_or_else(|| unfit("what it knows us by is no header"))?;
            request.headers_mut().insert(name, value);
        }
    }
    // What the other side said may hold what we sent it.
    let known = made.key.as_ref().map(|(key, _)| key.as_str());
    let plain = |said: String| match known {
        Some(key) if !key.is_empty() => anyhow::anyhow!(said.replace(key, "…")),
        _ => anyhow::anyhow!(said),
    };
    job.call(side, || async {
        let answer = roka_calls::send(&partners.http, to, request, made.most)
            .await
            .map_err(|said| No::Broken(plain(said)))?;
        read(answer).map_err(|no| match no {
            No::Refused(said) => No::Refused(plain(said)),
            No::Broken(said) => No::Broken(plain(said)),
        })
    })
    .await
}

/// Posts JSON to a partner as a task does, with `key` as the Idempotency-Key (the same for every try of the same thing): its
/// answer as JSON (null where it said nothing), told apart by its status ([`usual`]).
pub async fn post(
    job: &Job,
    partner: &Partner,
    path: &str,
    key: &str,
    body: &Value,
) -> Result<Value> {
    let request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(body)?)?;
    let answer = ask(job, partner, Some(key), request, usual).await?;
    Ok(serde_json::from_slice(answer.body()).unwrap_or(Value::Null))
}
