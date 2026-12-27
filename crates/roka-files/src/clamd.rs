//! Asks a ClamAV that whoever runs the system installed whether there is a virus in what is sent to it, by the protocol of its daemon
//! (`INSTREAM`). The bytes go through as they come: no more than a piece of a file is in memory.

use std::{net::IpAddr, path::PathBuf, time::Duration};

use anyhow::{Context as _, anyhow, bail, ensure};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use roka_calls::inward;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpStream, lookup_host},
    time::timeout,
};

const PORT: u16 = 3310;
const REACHED: Duration = Duration::from_secs(5);
/// It takes nothing more for so long, or does not answer a question that is none.
const STUCK: Duration = Duration::from_secs(60);
/// It has all of a file, and says nothing for so long.
const SILENT: Duration = Duration::from_mins(10);
/// The most it ever looks at in one file, whatever it is set to.
pub const MOST: u64 = (2 << 30) - 3;
const LONGEST_ANSWER: u64 = 4096;
/// Archives in archives, deeper than it can be set to look.
const NESTED: &[u8] = include_bytes!("nested.gz");
/// The file every scanner is tried with. Written the other way round: a scanner on this machine would take the program for it.
const TRIED_WITH: &str = r"*H+H$!ELIF-TSET-SURIVITNA-DRADNATS-RACIE$}7)CC7)^P(45XZP\4[PA@%P!O5X";

/// What every scanner takes for a virus, and is none.
pub fn eicar() -> Vec<u8> {
    TRIED_WITH.bytes().rev().collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum At {
    Net { host: String, port: u16 },
    Socket(PathBuf),
}

/// Where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clamd(At);

/// What it says of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Clean,
    Virus(String),
    /// Larger than it takes, or than it looks at.
    TooLarge,
    /// Too deep, too many in it, too long to look at.
    OverLimits,
    Encrypted,
}

/// Why it said nothing of a file.
#[derive(Debug)]
pub enum No {
    /// It was not reached.
    Away(anyhow::Error),
    /// It broke off, or said that something went wrong: whether that is the file or the scanner, a look at the scanner says.
    Broke(anyhow::Error),
    /// The file did not come to its end.
    NotRead(anyhow::Error),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub program: Option<String>,
    /// The day of what it knows viruses by.
    pub signatures: Option<Timestamp>,
}

/// Why nothing it says counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    Away,
    NoSignatures,
    LimitsNotSaid,
}

impl Unfit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Away => "away",
            Self::NoSignatures => "no_signatures",
            Self::LimitsNotSaid => "limits_not_said",
        }
    }
    pub fn of(said: &str) -> Self {
        match said {
            "no_signatures" => Self::NoSignatures,
            "limits_not_said" => Self::LimitsNotSaid,
            _ => Self::Away,
        }
    }
    /// What to change.
    pub fn told(self) -> &'static str {
        match self {
            Self::Away => "it does not answer",
            Self::NoSignatures => {
                "it does not know the file every scanner is tried with: let freshclam fetch its signatures"
            }
            Self::LimitsNotSaid => {
                "it says that nothing is wrong with what it did not look at: set AlertExceedsMax yes in clamd.conf"
            }
        }
    }
}

trait Both: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Both for T {}

impl Clamd {
    /// `tcp://host:3310` or `unix:/path`. What goes there is not encrypted, and it lets in whoever comes: an address of the open
    /// internet is refused.
    pub fn open(at: &str) -> anyhow::Result<Self> {
        let no = "not a place such as tcp://clamav:3310 or unix:/run/clamav/clamd.sock";
        if let Some(path) = at.strip_prefix("unix:") {
            ensure!(path.starts_with('/'), no);
            return Ok(Self(At::Socket(path.into())));
        }
        let rest = at.strip_prefix("tcp://").context(no)?;
        ensure!(
            !rest.is_empty() && !rest.contains(['/', '@', '?', '#', ' ']),
            no
        );
        let url = url::Url::parse(&format!("http://{rest}")).context(no)?;
        let host = url.host_str().context(no)?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if let Ok(ip) = host.parse::<IpAddr>() {
            ensure!(
                inward(ip),
                "{ip} is an address of the open internet: what is sent to ClamAV is not encrypted, and it lets in whoever comes"
            );
        }
        // The address of a site has a port of its own that is left out.
        let port = if rest.ends_with(":80") {
            80
        } else {
            url.port().unwrap_or(PORT)
        };
        Ok(Self(At::Net { host, port }))
    }

    pub fn called(&self) -> String {
        match &self.0 {
            At::Net { host, port } if host.contains(':') => format!("tcp://[{host}]:{port}"),
            At::Net { host, port } => format!("tcp://{host}:{port}"),
            At::Socket(path) => format!("unix:{}", path.display()),
        }
    }

    async fn reached(&self) -> anyhow::Result<Box<dyn Both>> {
        let connects = async {
            let (host, port) = match &self.0 {
                At::Socket(path) => {
                    let there = tokio::net::UnixStream::connect(path).await?;
                    return anyhow::Ok(Box::new(there) as Box<dyn Both>);
                }
                At::Net { host, port } => (host.as_str(), *port),
            };
            let all: Vec<_> = lookup_host((host, port)).await?.collect();
            let within: Vec<_> = all.iter().filter(|at| inward(at.ip())).copied().collect();
            ensure!(
                !within.is_empty() || all.is_empty(),
                "{host} is an address of the open internet: what is sent to ClamAV is not encrypted"
            );
            Ok(Box::new(TcpStream::connect(within.as_slice()).await?) as Box<dyn Both>)
        };
        match timeout(REACHED, connects).await {
            Ok(done) => done,
            Err(_) => Err(anyhow!(
                "it was not reached in {} seconds",
                REACHED.as_secs()
            )),
        }
    }

    async fn ask(&self, what: &str) -> anyhow::Result<String> {
        let mut there = self.reached().await?;
        let asks = async {
            there.write_all(format!("z{what}\0").as_bytes()).await?;
            answer(&mut there).await
        };
        timeout(STUCK, asks)
            .await
            .map_err(|_| anyhow!("no answer to {what}"))?
    }

    pub async fn version(&self) -> anyhow::Result<Version> {
        Ok(read_version(&self.ask("VERSION").await?))
    }

    /// Whether what it says counts, and what it is.
    pub async fn look(&self) -> Result<Version, (Unfit, anyhow::Error)> {
        let away = |error| (Unfit::Away, error);
        let version = self.version().await.map_err(away)?;
        for (bytes, unfit) in [
            (eicar(), Unfit::NoSignatures),
            (NESTED.to_vec(), Unfit::LimitsNotSaid),
        ] {
            let said = match self.scan(crate::whole(bytes)).await {
                Ok(said) => said,
                Err(No::Away(error) | No::Broke(error) | No::NotRead(error)) => {
                    return Err(away(error));
                }
            };
            let right = match unfit {
                Unfit::NoSignatures => matches!(said, Said::Virus(_)),
                Unfit::Away | Unfit::LimitsNotSaid => said == Said::OverLimits,
            };
            if !right {
                return Err((unfit, anyhow!(unfit.told())));
            }
        }
        Ok(version)
    }

    /// Sends it a file, a piece at a time, and gives what it says.
    pub async fn scan<S>(&self, bytes: S) -> Result<Said, No>
    where
        S: Stream<Item = anyhow::Result<Bytes>> + Send + Unpin,
    {
        let there = self.reached().await.map_err(No::Away)?;
        let (mut from, mut to) = tokio::io::split(there);
        // It may answer before it has all, and closes then: what it says is read while the rest still goes.
        let mut says = std::pin::pin!(answer(&mut from));
        let mut early = None;
        let mut broke = None;
        {
            let begins = stream::iter([Ok(Bytes::from_static(b"zINSTREAM\0"))]);
            let pieces = bytes
                .map_err(No::NotRead)
                .try_filter(|piece| std::future::ready(!piece.is_empty()))
                .map_ok(|piece| {
                    let long = u32::try_from(piece.len()).unwrap_or(u32::MAX);
                    [Bytes::copy_from_slice(&long.to_be_bytes()), piece]
                })
                .map_ok(|two| stream::iter(two.map(Ok::<_, No>)))
                .try_flatten();
            let ends = stream::iter([Ok(Bytes::from_static(&[0; 4]))]);
            let mut all = std::pin::pin!(begins.chain(pieces).chain(ends));
            while let Some(piece) = all.next().await {
                let piece = piece?;
                tokio::select! {
                    biased;
                    said = &mut says => {
                        early = Some(said);
                        break;
                    }
                    went = timeout(STUCK, to.write_all(&piece)) => match went {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            broke = Some(anyhow::Error::from(error));
                            break;
                        }
                        Err(_) => return Err(No::Broke(anyhow!("it takes nothing any more"))),
                    }
                }
            }
        }
        let said = match early {
            Some(Ok(said)) if matches!(read_answer(&said), Ok(Said::Clean)) => Err(anyhow!(
                "it says that all is well with what it did not have yet"
            )),
            Some(said) => said,
            None => match timeout(SILENT, async {
                if broke.is_none() {
                    to.flush().await?;
                }
                says.await
            })
            .await
            {
                Ok(said) => said,
                Err(_) => Err(anyhow!("it has all of it, and does not answer")),
            },
        };
        match (said, broke) {
            (Ok(said), _) => read_answer(&said).map_err(No::Broke),
            (Err(_), Some(error)) | (Err(error), None) => Err(No::Broke(error)),
        }
    }
}

async fn answer(from: &mut (impl AsyncRead + Unpin)) -> anyhow::Result<String> {
    let mut said = Vec::new();
    let mut from = from.take(LONGEST_ANSWER);
    loop {
        let came = from.read_buf(&mut said).await?;
        if let Some(end) = said.iter().position(|&b| b == 0) {
            said.truncate(end);
            break;
        }
        if came == 0 {
            break;
        }
    }
    ensure!(!said.is_empty(), "it broke off without an answer");
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

fn read_answer(said: &str) -> anyhow::Result<Said> {
    let rest = said.strip_prefix("stream:").unwrap_or(said).trim();
    if rest == "OK" {
        return Ok(Said::Clean);
    }
    if rest.starts_with("INSTREAM size limit exceeded") {
        return Ok(Said::TooLarge);
    }
    let Some(name) = rest.strip_suffix("FOUND") else {
        bail!("it says: {rest}");
    };
    let name = name.trim();
    Ok(match name.strip_prefix("Heuristics.") {
        Some(what) if what.starts_with("Limits.Exceeded.MaxFileSize") => Said::TooLarge,
        Some(what) if what.starts_with("Limits.Exceeded") => Said::OverLimits,
        Some(what) if what.starts_with("Encrypted") => Said::Encrypted,
        _ => Said::Virus(name.to_owned()),
    })
}

/// `ClamAV 1.4.7/27500/Sat Dec 26 10:24:33 2026`; without signatures of its own only the first of the three.
fn read_version(said: &str) -> Version {
    let mut parts = said.splitn(3, '/');
    let program = parts.next().filter(|one| one.starts_with("ClamAV"));
    let day = parts.nth(1).and_then(|day| {
        let day = day.split_whitespace().collect::<Vec<_>>().join(" ");
        let day = DateTime::strptime("%a %b %d %H:%M:%S %Y", day).ok()?;
        Some(day.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
    });
    Version {
        program: program.map(str::to_owned),
        signatures: day,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_for_what_it_is() {
        for (said, is) in [
            ("stream: OK", Said::Clean),
            (
                "stream: Win.Test.EICAR_HDB-1 FOUND",
                Said::Virus("Win.Test.EICAR_HDB-1".to_owned()),
            ),
            (
                "stream: Heuristics.Phishing.Email FOUND",
                Said::Virus("Heuristics.Phishing.Email".to_owned()),
            ),
            (
                "stream: Heuristics.Limits.Exceeded.MaxFileSize FOUND",
                Said::TooLarge,
            ),
            (
                "stream: Heuristics.Limits.Exceeded.MaxRecursion FOUND",
                Said::OverLimits,
            ),
            ("stream: Heuristics.Encrypted.Zip FOUND", Said::Encrypted),
            ("INSTREAM size limit exceeded. ERROR", Said::TooLarge),
        ] {
            assert_eq!(read_answer(said).unwrap(), is, "{said}");
        }
        assert!(read_answer("stream: Can't allocate memory ERROR").is_err());
    }

    #[test]
    fn its_signatures_have_a_day_or_none_is_known() {
        let known = read_version("ClamAV 1.4.7/27500/Sun Dec  6 10:24:33 2026");
        assert_eq!(known.program.as_deref(), Some("ClamAV 1.4.7"));
        assert_eq!(known.signatures, "2026-12-06T10:24:33Z".parse().ok());
        assert_eq!(read_version("ClamAV 1.5.5").signatures, None);
        assert_eq!(read_version("COMMAND UNAVAILABLE"), Version::default());
    }

    #[test]
    fn nothing_is_sent_over_the_open_internet() {
        for (at, called) in [
            ("tcp://clamav", "tcp://clamav:3310"),
            ("tcp://10.0.0.7:4000", "tcp://10.0.0.7:4000"),
            ("tcp://[fd00::7]:80", "tcp://[fd00::7]:80"),
            ("unix:/run/clamd.sock", "unix:/run/clamd.sock"),
        ] {
            assert_eq!(Clamd::open(at).unwrap().called(), called);
        }
        for at in [
            "tcp://8.8.8.8:3310",
            "http://clamav:3310",
            "clamav:3310",
            "tcp://",
            "tcp://clamav/x",
            "unix:clamd.sock",
        ] {
            assert!(Clamd::open(at).is_err(), "{at}");
        }
    }
}
