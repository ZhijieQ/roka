//! How long the certificate is good that a site shows to whoever comes.

use std::time::Duration;

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use roka_guard::der;

use crate::outgoing::{Refused, failed};

/// From when until when a certificate is good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Good {
    pub from: Timestamp,
    pub until: Timestamp,
}

/// Asks a site for its certificate, whoever signed it. Nothing else of its answer is taken. Only for an
/// address whoever runs the system gave.
pub async fn certificate(of: &str, within: Duration) -> Result<Good, Refused> {
    let http = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .tls_info(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(within)
        .build()
        .map_err(failed)?;
    let answer = http.head(of).send().await.map_err(failed)?;
    let shown = answer.extensions().get::<reqwest::tls::TlsInfo>();
    let shown = shown.and_then(reqwest::tls::TlsInfo::peer_certificate);
    shown
        .and_then(good)
        .ok_or_else(|| Refused::Broken("it showed no certificate that can be read".to_owned()))
}

const SEQUENCE: u8 = 0x30;
const INTEGER: u8 = 0x02;
const VERSION: u8 = 0xa0;
const UTC_TIME: u8 = 0x17;
const TIME: u8 = 0x18;

/// `SEQUENCE { SEQUENCE { version?, serial, algorithm, issuer, SEQUENCE { from, until }, … }, … }`
fn good(certificate: &[u8]) -> Option<Good> {
    let (all, _) = der(SEQUENCE, certificate)?;
    let (signed, _) = der(SEQUENCE, all)?;
    let behind_version = der(VERSION, signed).map_or(signed, |(_, behind)| behind);
    let (_, behind) = der(INTEGER, behind_version)?;
    let (_, behind) = der(SEQUENCE, behind)?;
    let (_, behind) = der(SEQUENCE, behind)?;
    let (validity, _) = der(SEQUENCE, behind)?;
    let (from, behind) = moment(validity)?;
    let (until, _) = moment(behind)?;
    Some(Good { from, until })
}

/// `270104090000Z`, where the years from 50 on are of the last century, or `20270104090000Z`.
fn moment(from: &[u8]) -> Option<(Timestamp, &[u8])> {
    let (said, behind) = der(UTC_TIME, from).or_else(|| der(TIME, from))?;
    let said = std::str::from_utf8(said).ok()?;
    let whole = match (said.len(), said.get(..2)) {
        (13, Some(year)) if year >= "50" => format!("19{said}"),
        (13, _) => format!("20{said}"),
        _ => said.to_owned(),
    };
    let at = DateTime::strptime("%Y%m%d%H%M%SZ", whole).ok()?;
    Some((TimeZone::UTC.to_timestamp(at).ok()?, behind))
}

#[cfg(test)]
mod tests {
    use super::good;

    #[test]
    fn a_certificate_says_from_when_until_when_it_is_good() {
        let read =
            good(include_bytes!("site.der")).map(|it| (it.from.to_string(), it.until.to_string()));
        let is = ("2027-01-04T09:00:00Z", "2027-04-04T09:00:00Z");
        assert_eq!(read, Some((is.0.to_owned(), is.1.to_owned())));
        assert!(good(b"no certificate").is_none());
    }
}
