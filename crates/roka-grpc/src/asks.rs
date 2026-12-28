//! The other side of it: a call of another system, as the client of whoever calls it, and what comes back.

use std::collections::BTreeMap;

use axum::http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Version, header};
use base64::{
    Engine as _,
    alphabet::STANDARD,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use bytes::Bytes;
use percent_encoding::percent_decode;
use prost::Message;
use roka_calls::No;
use roka_core::Refusal;

use crate::{
    status::{DETAILS, ErrorInfo, KIND, Rich, SAID, STATUS},
    turn::{FRAME, framed},
};

/// What another system says no with, where that is something to go on with: there is none, it is there already, it may not be.
/// Whoever has nothing of his own to say to it passes it on with a second `?`: 422 `<partner>_refused`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub partner: &'static str,
    /// The status of gRPC: 5 where there is none, 6 where it is there already, 9 where it may not be as things are.
    pub status: i32,
    /// Its own code for it, where it tells one (`google.rpc.ErrorInfo`), and what is told with that.
    pub reason: String,
    pub values: BTreeMap<String, String>,
    pub said: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            partner,
            status,
            reason,
            said,
            ..
        } = self;
        write!(f, "{partner}: {status} {reason}: {said}")
    }
}

impl From<Refused> for roka_core::Error {
    fn from(refused: Refused) -> Self {
        Refusal::new(422, format!("{}_refused", refused.partner))
            .as_said(refused)
            .into()
    }
}

/// A call as it is sent: `method` is `/crm.CustomersService/GetCustomer`.
pub fn request(method: &str, message: &impl Message) -> anyhow::Result<Request<Bytes>> {
    let mut request = Request::new(whole(message));
    *request.method_mut() = Method::POST;
    *request.version_mut() = Version::HTTP_2;
    *request.uri_mut() = method.parse()?;
    let headers = request.headers_mut();
    headers.insert(header::CONTENT_TYPE, KIND);
    headers.insert(header::TE, HeaderValue::from_static("trailers"));
    Ok(request)
}

/// What a call brings: for what answers it in the place of another system.
pub fn asked<M: Message + Default>(request: &Request<Bytes>) -> anyhow::Result<M> {
    Ok(M::decode(message(request.body())?)?)
}

/// The answer to a call, for the same.
pub fn answered(message: &impl Message) -> Response<Bytes> {
    let mut answer = Response::new(whole(message));
    answer.headers_mut().insert(header::CONTENT_TYPE, KIND);
    answer.headers_mut().insert(STATUS, HeaderValue::from(0));
    answer
}

fn whole(message: &impl Message) -> Bytes {
    let mut out = vec![0; FRAME];
    let _ = message.encode(&mut out);
    framed(out).into()
}

fn message(sent: &Bytes) -> anyhow::Result<Bytes> {
    let head = sent.get(..FRAME).and_then(|head| head.split_first());
    match head {
        Some((0, size)) if u32::from_be_bytes(size.try_into()?) as usize == sent.len() - FRAME => {
            Ok(sent.slice(FRAME..))
        }
        _ => anyhow::bail!("it is no one message"),
    }
}

/// Reads what came back: its trailers stand with its headers.
pub fn read<A: Message + Default>(
    partner: &'static str,
    answer: &Response<Bytes>,
) -> Result<Result<A, Refused>, No<String>> {
    let headers = answer.headers();
    let status = headers.get(STATUS).and_then(|v| v.to_str().ok());
    let Some(status) = status.and_then(|status| status.parse::<i32>().ok()) else {
        // Something between here and there answered, or what was there broke off.
        return Err(match answer.status() {
            StatusCode::OK => No::Unknown("it does not say how it ended".to_owned()),
            StatusCode::TOO_MANY_REQUESTS => No::NotDone(answer.status().to_string()),
            status if status.is_client_error() => No::Refused(status.to_string()),
            status => No::Unknown(status.to_string()),
        });
    };
    if status == 0 {
        let read = message(answer.body()).and_then(|sent| Ok(A::decode(sent)?));
        return read
            .map(Ok)
            .map_err(|error| No::Unknown(format!("its answer cannot be read: {error}")));
    }
    let refused = refused(partner, status, headers);
    match status {
        // Cancelled, unknown, too late, broken, away, lost: nobody can say whether it was done.
        1 | 2 | 4 | 13 | 14 | 15 => Err(No::Unknown(refused.to_string())),
        8 => Err(No::NotDone(refused.to_string())),
        // It does not know the method, or us: nothing the business goes on with.
        12 | 16 => Err(No::Refused(refused.to_string())),
        _ => Ok(Err(refused)),
    }
}

/// Some pad what is binary in a header, and some do not.
const EITHER: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn refused(partner: &'static str, status: i32, headers: &HeaderMap) -> Refused {
    let said = headers.get(SAID).map(HeaderValue::as_bytes);
    let said = percent_decode(said.unwrap_or_default()).decode_utf8_lossy();
    let rich = headers.get(DETAILS);
    let rich = rich.and_then(|rich| Rich::decode(&*EITHER.decode(rich.as_bytes()).ok()?).ok());
    let details = rich.into_iter().flat_map(|rich| rich.details);
    let info = details
        .filter(|one| one.type_url.ends_with("/google.rpc.ErrorInfo"))
        .find_map(|one| ErrorInfo::decode(&*one.value).ok())
        .unwrap_or_default();
    Refused {
        partner,
        status,
        reason: info.reason,
        values: info.metadata,
        said: said.into_owned(),
    }
}
