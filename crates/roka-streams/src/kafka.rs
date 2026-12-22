//! Kafka. How far was read is kept in our database, not in Kafka: in the transaction of what was read.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use chrono::Utc;
use futures_util::future::BoxFuture;
use roka_calls::No;
use roka_core::Error as Stop;
use roka_database::{Batch, Param};
use rskafka::{
    client::{
        Client, ClientBuilder, Credentials, SaslConfig,
        error::{Error, ProtocolError},
        partition::{Compression, OffsetAt, PartitionClient, UnknownTopicHandling},
    },
    record::{Record, RecordAndOffset},
};
use tokio::{
    sync::{OnceCell, watch},
    time::timeout,
};

use crate::{Ear, Message, Other, Out, Running, TURN, WITHIN, rest};

pub(crate) struct Kafka {
    at: Vec<String>,
    tls: bool,
    who: Option<(String, String)>,
    client: OnceCell<Client>,
    /// The parts of the topics it says something to, each with the connection to who leads it, and since when.
    known: Mutex<HashMap<String, (Instant, Parts)>>,
}

/// The parts of one topic.
type Parts = Arc<Vec<PartitionClient>>;

/// Looked for new parts so often.
const PARTS: Duration = Duration::from_mins(1);
const BYTES: i32 = 4 << 20;

/// TLS against the certificates this machine trusts.
fn tls() -> Result<rustls::ClientConfig> {
    use rustls_platform_verifier::ConfigVerifierExt;
    // An error says only that it has been set before, to the same.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    Ok(rustls::ClientConfig::with_platform_verifier()?)
}

impl Kafka {
    pub fn open(url: &str) -> Result<Self> {
        // Not read as an address: that has one host.
        let rest = url.strip_prefix("kafka://").unwrap_or_default();
        let (at, asked) = rest.split_once('?').unwrap_or((rest, ""));
        let (who, at) = at
            .rsplit_once('@')
            .map_or((None, at), |(who, at)| (Some(who), at));
        let wrong =
            || anyhow!("streams: not an address such as kafka://name:password@host:9092,host:9092");
        let who = match who {
            None => None,
            Some(who) => {
                let both = url::Url::parse(&format!("x://{who}@x")).map_err(|_| wrong())?;
                let plain = |s: &str| {
                    let said = format!("x={}", s.replace('+', "%2B"));
                    url::form_urlencoded::parse(said.as_bytes())
                        .next()
                        .map(|(_, v)| v.into_owned())
                };
                Some((plain(both.username()), both.password().and_then(plain)))
            }
        };
        let who = match who {
            None => None,
            Some((Some(name), Some(password))) => Some((name, password)),
            Some(_) => return Err(wrong()),
        };
        let at: Vec<String> = at
            .trim_end_matches('/')
            .split(',')
            .map(str::to_owned)
            .collect();
        ensure!(at.iter().all(|a| a.contains(':')), wrong());
        let tls = asked.split('&').any(|a| a == "tls=required");
        ensure!(
            asked.is_empty() || asked == "tls=required",
            "streams: kafka://…?tls=required, and nothing else there"
        );
        ensure!(
            tls || who.is_none(),
            "streams: a password goes over TLS only: ?tls=required"
        );
        Ok(Self {
            at,
            tls,
            who,
            client: OnceCell::new(),
            known: Mutex::default(),
        })
    }

    async fn client(&self) -> Result<&Client> {
        let made = async {
            let mut make = ClientBuilder::new(self.at.clone()).client_id("app");
            if self.tls {
                make = make.tls_config(Arc::new(tls()?));
            }
            if let Some((name, password)) = &self.who {
                make = make.sasl_config(SaslConfig::ScramSha512(Credentials::new(
                    name.clone(),
                    password.clone(),
                )));
            }
            anyhow::Ok(make.build().await?)
        };
        // It keeps on trying by itself; we look at the clock.
        let made = self.client.get_or_try_init(|| async {
            timeout(WITHIN, made)
                .await
                .context("Kafka does not answer")?
        });
        made.await
    }

    async fn parts(&self, topic: &str) -> Result<Vec<i32>> {
        let all = timeout(WITHIN, self.client().await?.list_topics())
            .await
            .context("the topics")??;
        let one = all.into_iter().find(|t| t.name == topic);
        Ok(one
            .with_context(|| format!("there is no topic {topic}"))?
            .partitions
            .into_iter()
            .collect())
    }

    async fn part(&self, topic: &str, part: i32) -> Result<PartitionClient> {
        let there = self
            .client()
            .await?
            .partition_client(topic, part, UnknownTopicHandling::Error);
        Ok(timeout(WITHIN, there)
            .await
            .context("a part of the topic")??)
    }

    /// The parts of a topic it says something to: looked for anew after a while, and once something went wrong with them.
    async fn there(&self, topic: &str) -> Result<Parts> {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((since, parts)) = known().get(topic)
            && since.elapsed() < PARTS
        {
            return Ok(parts.clone());
        }
        let mut parts = Vec::new();
        for part in self.parts(topic).await? {
            parts.push(self.part(topic, part).await?);
        }
        let parts = Arc::new(parts);
        known().insert(topic.to_owned(), (Instant::now(), parts.clone()));
        Ok(parts)
    }

    /// Says these to one topic: refused where Kafka answers that it takes no such thing.
    async fn produce(&self, topic: &str, all: &[Out]) -> Result<(), No<anyhow::Error>> {
        let parts = self.there(topic).await.map_err(No::Broken)?;
        let mut to: BTreeMap<usize, Vec<Record>> = BTreeMap::new();
        for out in all {
            let nth = hash(out.key.as_bytes()) % (parts.len().max(1) as u64);
            let part = usize::try_from(nth).unwrap_or(0);
            let mark = out.mark.to_string().into_bytes();
            to.entry(part).or_default().push(Record {
                key: Some(out.key.clone().into_bytes()),
                value: Some(out.body.clone()),
                headers: BTreeMap::from([("mark".to_owned(), mark)]),
                #[allow(
                    clippy::disallowed_methods,
                    reason = "when Kafka got it, by which it lets go of it"
                )]
                timestamp: Utc::now(),
            });
        }
        for (part, records) in to {
            let Some(there) = parts.get(part) else {
                return Err(No::Broken(anyhow!("the topic {topic} has no part")));
            };
            let said = timeout(WITHIN, there.produce(records, Compression::NoCompression))
                .await
                .context("Kafka does not take it")
                .map_err(No::Broken)
                .and_then(|said| said.map(drop).map_err(no));
            if let Err(why) = said {
                if matches!(why, No::Broken(_)) {
                    let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
                    known.remove(topic);
                }
                return Err(why);
            }
        }
        Ok(())
    }

    /// Until there may be new parts.
    async fn hear_part(
        &self,
        s: &Running,
        ear: &Ear,
        part: i32,
        stop: &watch::Receiver<bool>,
    ) -> Result<()> {
        let name = format!("{}/{}/{part}", ear.topic, ear.group);
        let begun = Instant::now();
        let there = self.part(ear.topic, part).await?;
        let mut next = None;
        // Since when the turn is ours: taken once more when half of it is over. Should another have it by then, it is he who writes
        // how far was read, and what we take in is undone.
        let mut ours: Option<Instant> = None;
        while !*stop.borrow() && begun.elapsed() < PARTS {
            if ours.is_none_or(|since| since.elapsed().as_secs_f64() > TURN / 2.0) {
                let asked = Instant::now();
                if !s.mine(&name).await.map_err(gone)? {
                    (next, ours) = (None, None);
                    rest(stop, Duration::from_secs(5)).await;
                    continue;
                }
                ours = Some(asked);
            }
            let at = match next {
                Some(at) => at,
                None => self.place(s, ear, part, &there).await?,
            };
            let got = timeout(2 * WITHIN, there.fetch_records(at, 1..BYTES, 500))
                .await
                .context("Kafka does not answer")?;
            let records = match got {
                Ok((records, _)) => records,
                Err(Error::ServerError {
                    protocol_error: ProtocolError::OffsetOutOfRange,
                    ..
                }) => {
                    let first = there.get_offset(OffsetAt::Earliest).await?;
                    tracing::error!(
                        topic = ear.topic,
                        part,
                        at,
                        first,
                        "Kafka has let go of what was not read yet"
                    );
                    next = Some(first.max(at.min(there.get_offset(OffsetAt::Latest).await?)));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            for some in records.chunks(usize::from(ear.most.max(1))) {
                let all: Vec<Message> = some.iter().map(message).collect();
                let places = |upto: usize, into: &mut Batch| {
                    let Some(last) = some.get(upto - 1) else {
                        return;
                    };
                    let with: Vec<Param> = vec![
                        Box::new(ear.topic),
                        Box::new(part),
                        Box::new(ear.group),
                        Box::new(last.offset + 1),
                    ];
                    // Where another has read it meanwhile this is an error, and all of ours is undone.
                    let sql = roka_database::sure(
                        "INSERT INTO roka_streams.place (topic, part, grp, next) VALUES ($1, $2, $3, $4) ON CONFLICT (topic, part, grp) DO UPDATE SET next = $4 WHERE place.next < $4",
                    );
                    into.read("how far was read", sql, with);
                };
                s.take(ear, &all, &places).await.map_err(gone)?;
                next = some.last().map(|r| r.offset + 1);
            }
            if records.is_empty() {
                next = Some(at);
            }
        }
        if *stop.borrow() {
            s.leave(&name).await;
        }
        Ok(())
    }

    /// Where the group goes on; one that is new begins with the oldest there is.
    async fn place(
        &self,
        s: &Running,
        ear: &Ear,
        part: i32,
        there: &PartitionClient,
    ) -> Result<i64> {
        let mut ask = Batch::default();
        let with: Vec<Param> = vec![Box::new(ear.topic), Box::new(part), Box::new(ear.group)];
        ask.read(
            "how far was read",
            "SELECT next FROM roka_streams.place WHERE topic = $1 AND part = $2 AND grp = $3",
            with,
        );
        match s.rows(ask).await.map_err(gone)?.first() {
            Some(row) => Ok(row.try_get(0)?),
            None => Ok(timeout(WITHIN, there.get_offset(OffsetAt::Earliest))
                .await
                .context("Kafka does not answer")??),
        }
    }
}

/// How it says that it does not take what it was given, which is then no better later.
fn no(error: Error) -> No<anyhow::Error> {
    let refused = matches!(
        error,
        Error::ServerError {
            protocol_error: ProtocolError::MessageTooLarge
                | ProtocolError::RecordListTooLarge
                | ProtocolError::InvalidRecord,
            ..
        }
    );
    if refused {
        No::Refused(error.into())
    } else {
        No::Broken(error.into())
    }
}

impl Other for Kafka {
    fn say<'a>(
        &'a self,
        topic: &'a str,
        all: &'a [Out],
    ) -> BoxFuture<'a, Result<(), No<anyhow::Error>>> {
        Box::pin(self.produce(topic, all))
    }

    /// Reads every part of the topic that no other program reads.
    fn hear<'a>(
        &'a self,
        s: &'a Running,
        ear: &'a Ear,
        stop: &'a watch::Receiver<bool>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            while !*stop.borrow() {
                let parts = self.parts(ear.topic).await?;
                let reads = parts.iter().map(|part| self.hear_part(s, ear, *part, stop));
                futures_util::future::try_join_all(reads).await?;
            }
            Ok(())
        })
    }
}

fn gone(stop: Stop) -> anyhow::Error {
    anyhow!("{stop}")
}

fn message(r: &RecordAndOffset) -> Message {
    let words = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Message {
        mark: r.record.headers.get("mark").map(|m| words(m)),
        key: r.record.key.as_deref().map(words).unwrap_or_default(),
        body: r.record.value.clone().unwrap_or_default(),
    }
}

/// The same in every program and every version (FNV-1a): those with one key stay in one part.
fn hash(key: &[u8]) -> u64 {
    key.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}
