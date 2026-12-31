use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::Url;

const LONGEST: Duration = Duration::from_secs(10);
const MOST: usize = 1 << 20;

/// Why a call was not made, or came to nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// The address is none, or not https, or names a port other than 443.
    #[error("not an address one may call: {0}")]
    Address(String),
    /// It leads into this machine or the inner network.
    #[error("{0} leads inward")]
    Inward(String),
    /// The name could not be looked up.
    #[error("{0} is not known")]
    Unknown(String),
    #[error("it took too long")]
    TooLong,
    #[error("the answer is larger than {0} bytes")]
    TooLarge(usize),
    /// No connection, or it broke.
    #[error("no answer: {0}")]
    Broken(String),
}

/// A request to be sent out.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: reqwest::Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    /// At most; none, ten seconds.
    pub within: Option<Duration>,
    /// Bytes of the answer read at most; none, a megabyte.
    pub most: Option<usize>,
}

impl Request {
    /// A POST of these bytes.
    pub fn post(url: impl Into<String>, body: impl Into<Bytes>) -> Self {
        Self {
            method: reqwest::Method::POST,
            url: url.into(),
            headers: Vec::new(),
            body: body.into(),
            within: None,
            most: None,
        }
    }
    /// A GET.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: reqwest::Method::GET,
            ..Self::post(url, Bytes::new())
        }
    }
    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    #[must_use]
    pub fn within(mut self, within: Duration) -> Self {
        self.within = Some(within);
        self
    }
    #[must_use]
    pub fn most(mut self, bytes: usize) -> Self {
        self.most = Some(bytes);
        self
    }
}

/// What came back. A redirect is an answer like any other: it is not followed.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Allowed {
    host: String,
    port: Option<u16>,
    plain: bool,
}

/// The way out.
#[derive(Clone)]
pub struct Outgoing {
    strict: reqwest::Client,
    open: reqwest::Client,
    allowed: Arc<Vec<Allowed>>,
}

impl std::fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outgoing")
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

impl Outgoing {
    /// Hosts of the inner network that may be called all the same: `erp.local`, `10.0.0.7:8443`, or with the scheme
    /// `http://erp.local:8080` for one that has no certificate.
    pub fn new(allowed: &[String]) -> Result<Self, String> {
        let allowed: Vec<Allowed> = allowed
            .iter()
            .enumerate()
            .map(|(n, one)| {
                allowed_host(one).ok_or_else(|| format!("number {} is no host such as erp.local, 10.0.0.7:8443 or http://erp.local:8080", n + 1))
            })
            .collect::<Result<_, _>>()?;
        let allowed = Arc::new(allowed);
        let client = |open: bool| {
            reqwest::Client::builder()
                .http1_only()
                .dns_resolver(Inward { open })
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .user_agent("Roka")
                .build()
                .map_err(|e| format!("the client to call out: {e}"))
        };
        Ok(Self {
            strict: client(false)?,
            open: client(true)?,
            allowed,
        })
    }

    /// Whether an address may be called, as far as can be told without looking up its name: to refuse it when it is typed.
    pub fn check(&self, address: &str) -> Result<Url, Refused> {
        self.judged(address).map(|(url, _)| url)
    }

    fn judged(&self, address: &str) -> Result<(Url, bool), Refused> {
        let no = |what: &str| Refused::Address(what.to_owned());
        let url = Url::parse(address).map_err(|_| no("no address"))?;
        let host = url
            .host_str()
            .ok_or_else(|| no("an address without a host"))?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        if !url.username().is_empty() || url.password().is_some() {
            return Err(no(&format!("{host}, with a login in it")));
        }
        let port = url.port_or_known_default();
        let allowed = self
            .allowed
            .iter()
            .find(|a| a.host == host && (a.port.is_none() || a.port == port));
        let scheme_fits = match url.scheme() {
            "https" => true,
            "http" => allowed.is_some_and(|a| a.plain),
            _ => false,
        };
        let port_fits = allowed.is_some() || port == Some(443);
        if !scheme_fits || !port_fits {
            let port = port.map(|port| format!(":{port}")).unwrap_or_default();
            return Err(no(&format!("{}://{host}{port}", url.scheme())));
        }
        if allowed.is_none()
            && let Ok(ip) = host.parse::<IpAddr>()
            && inward(ip)
        {
            return Err(Refused::Inward(host));
        }
        Ok((url, allowed.is_some()))
    }

    /// Sends it, if the address may be called.
    pub async fn send(&self, request: Request) -> Result<Answer, Refused> {
        let (url, allowed) = self.judged(&request.url)?;
        let most = request.most.unwrap_or(MOST);
        let http = if allowed { &self.open } else { &self.strict };
        let mut asked = http
            .request(request.method, url)
            .timeout(request.within.unwrap_or(LONGEST))
            .body(request.body);
        for (name, value) in &request.headers {
            asked = asked.header(name, value);
        }
        let answer = asked.send().await.map_err(failed)?;
        let answer = crate::read(answer, most).await.map_err(|cut| match cut {
            crate::Cut::Off(error) => failed(error),
            crate::Cut::TooLarge => Refused::TooLarge(most),
        })?;
        let status = answer.status().as_u16();
        let headers = answer
            .headers()
            .iter()
            .map(|(n, v)| {
                (
                    n.as_str().to_owned(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        Ok(Answer {
            status,
            headers,
            body: answer.into_body(),
        })
    }
}

pub(crate) fn failed(error: reqwest::Error) -> Refused {
    if error.is_timeout() {
        return Refused::TooLong;
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(e) = source {
        if let Some(refused) = e.downcast_ref::<Refused>() {
            return refused.clone();
        }
        source = e.source();
    }
    Refused::Broken(error.without_url().to_string())
}

fn allowed_host(said: &str) -> Option<Allowed> {
    let said = said.trim().to_ascii_lowercase();
    let (plain, rest) = match said.split_once("://") {
        Some(("http", rest)) => (true, rest),
        Some(("https", rest)) => (false, rest),
        Some(_) => return None,
        None => (false, said.as_str()),
    };
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() || rest.contains('/') || rest.contains('@') {
        return None;
    }
    let url = Url::parse(&format!("http://{rest}")).ok()?;
    let host = url
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    Some(Allowed {
        host,
        port: url.port(),
        plain,
    })
}

struct Inward {
    open: bool,
}

impl Resolve for Inward {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_ascii_lowercase();
        let allowed = self.open;
        Box::pin(async move {
            let no = |refused: Refused| -> Box<dyn std::error::Error + Send + Sync> {
                Box::new(refused)
            };
            let found: Vec<SocketAddr> = match tokio::net::lookup_host((host.as_str(), 0)).await {
                Ok(found) => found.collect(),
                Err(_) => Vec::new(),
            };
            if found.is_empty() {
                return Err(no(Refused::Unknown(host)));
            }
            if !allowed && found.iter().any(|at| inward(at.ip())) {
                return Err(no(Refused::Inward(host)));
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Whether an address is of this machine, of a private or shared network, link-local, or no single host at all.
pub fn inward(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => inward_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return inward_v4(v4);
            }
            let first = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                // https://www.iana.org/assignments/iana-ipv6-special-registry/
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
                || (ip.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
                    && inward_v4(embedded(ip)))
                || ip.segments()[..6] == [0; 6]
                || (first == 0x2002 && inward_v4(six_to_four(ip)))
                || (first == 0x2001 && ip.segments()[1] == 0 && inward_v4(teredo(ip)))
                || (first == 0x2001 && ip.segments()[1] == 0x0db8)
                || ip.segments()[..4] == [0x100, 0, 0, 0]
        }
    }
}

fn six_to_four(ip: Ipv6Addr) -> Ipv4Addr {
    let [_, _, a, b, c, d, ..] = ip.octets();
    Ipv4Addr::new(a, b, c, d)
}

fn teredo(ip: Ipv6Addr) -> Ipv4Addr {
    let [.., a, b, c, d] = ip.octets();
    Ipv4Addr::new(!a, !b, !c, !d)
}

fn embedded(ip: Ipv6Addr) -> Ipv4Addr {
    let [.., a, b, c, d] = ip.octets();
    Ipv4Addr::new(a, b, c, d)
}

fn inward_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        // https://www.iana.org/assignments/iana-ipv4-special-registry/
        || a == 0
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && ip.octets()[2] == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(allowed: &[&str]) -> Outgoing {
        Outgoing::new(&allowed.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn inward_addresses_are_known() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a00:1",
            "::7f00:1",
            "2002:a00:1::",
            "2002:7f00:1::1",
            "2001:0:4136:e378:8000:63bf:3f57:fffe",
        ] {
            assert!(inward(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "64:ff9b::808:808",
        ] {
            assert!(!inward(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn only_https_to_443_and_no_address_by_number_inward() {
        let out = out(&["erp.local", "10.0.0.7:8443", "http://legacy.local:8080"]);
        for fine in [
            "https://hooks.example.com/in",
            "https://hooks.example.com:443/in",
            "https://erp.local:9000/x",
            "https://10.0.0.7:8443/x",
            "http://legacy.local:8080/x",
            "https://8.8.8.8/x",
        ] {
            assert!(out.check(fine).is_ok(), "{fine}");
        }
        for wrong in [
            "http://hooks.example.com/in",
            "https://hooks.example.com:8443/in",
            "ftp://hooks.example.com/in",
            "https://user:pw@hooks.example.com/in",
            "https://10.0.0.7:9000/x",
            "http://legacy.local:8081/x",
            "http://erp.local/x",
            "nonsense",
        ] {
            assert!(
                matches!(out.check(wrong), Err(Refused::Address(_))),
                "{wrong}"
            );
        }
        for wrong in [
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://169.254.169.254/latest/meta-data",
            "https://[::ffff:10.0.0.1]/",
        ] {
            assert!(
                matches!(out.check(wrong), Err(Refused::Inward(_))),
                "{wrong}"
            );
        }
    }

    #[test]
    fn an_allowed_host_has_to_be_one() {
        assert!(Outgoing::new(&["erp.local/path".to_owned()]).is_err());
        assert!(Outgoing::new(&["ftp://erp.local".to_owned()]).is_err());
        assert!(Outgoing::new(&["".to_owned()]).is_err());
    }

    #[tokio::test]
    async fn a_name_that_leads_inward_is_refused_after_it_is_looked_up() {
        let refused = out(&[]).send(Request::get("https://localhost/")).await;
        assert_eq!(
            refused.unwrap_err(),
            Refused::Inward("localhost".to_owned())
        );
    }

    async fn server(answer: &'static str, wait: Duration) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut asked = [0; 4096];
                    let _ = stream.read(&mut asked).await;
                    tokio::time::sleep(wait).await;
                    let _ = stream.write_all(answer.as_bytes()).await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn an_allowed_host_is_called_with_no_redirect_followed_and_limits_kept() {
        let moved = server(
            "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\nContent-Length: 0\r\n\r\n",
            Duration::ZERO,
        )
        .await;
        let out = out(&[&format!("http://127.0.0.1:{moved}")]);
        let answer = out
            .send(Request::post(
                format!("http://127.0.0.1:{moved}/hook"),
                "{}",
            ))
            .await
            .unwrap();
        assert_eq!(answer.status, 302);
        let large = server(
            "HTTP/1.1 200 OK\r\nContent-Length: 2000\r\n\r\n",
            Duration::ZERO,
        )
        .await;
        let out = self::out(&[&format!("http://127.0.0.1:{large}")]);
        let refused = out
            .send(Request::get(format!("http://127.0.0.1:{large}/")).most(1000))
            .await;
        assert_eq!(refused.unwrap_err(), Refused::TooLarge(1000));
        let slow = server("HTTP/1.1 200 OK\r\n\r\n", Duration::from_secs(5)).await;
        let out = self::out(&[&format!("http://127.0.0.1:{slow}")]);
        let refused = out
            .send(
                Request::get(format!("http://127.0.0.1:{slow}/"))
                    .within(Duration::from_millis(200)),
            )
            .await;
        assert_eq!(refused.unwrap_err(), Refused::TooLong);
        let named = self::out(&[&format!("http://localhost:{large}")]);
        assert_eq!(
            named
                .send(Request::get("https://localhost/"))
                .await
                .unwrap_err(),
            Refused::Inward("localhost".to_owned())
        );
        let refused = out
            .send(Request::get(format!("http://127.0.0.1:{large}/")))
            .await;
        assert!(matches!(refused, Err(Refused::Address(_))));
    }
}
