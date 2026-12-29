//! Telling many others, and hearing from them, through a system made for it: devices that report, what people do, every change for
//! a warehouse of data. Kafka or RabbitMQ, whichever address is given (APP_STREAMS_URL).
//!
//! What is said is written down in the transaction it belongs to, and carried over afterwards: it is said when the change is there,
//! and not when it is not. What is heard is taken in many at a time, in one transaction with how far was read: once, however often
//! it came. Work of the system's own needs none of this: it is in the database (tasks).

mod given_up;
#[cfg(feature = "kafka")]
mod kafka;
mod kept;
#[cfg(feature = "rabbitmq")]
mod line;
#[cfg(feature = "rabbitmq")]
mod rabbit;

pub use given_up::tasks;
pub use kept::Kept;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::anyhow;
use futures_util::{FutureExt as _, StreamExt as _, future::BoxFuture};
use roka_calls::No;
use roka_core::{
    Action, Caller, Context, Result, Tx,
    outside::{self, Answers, Outside, Stands, Way},
};
use roka_database::{Batch, Got, Param};
use roka_tasks::Late;
use serde_json::Value as Json;
use tokio::{sync::watch, task::JoinSet, time::sleep};
use uuid::Uuid;

/// Something that was heard, as it came: a key or a mark need not be words (with Kafka it is often a number of eight bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// What tells it from every other, where whoever said it gave it one (the header `mark`, or the message's own id).
    pub mark: Option<Vec<u8>>,
    pub key: Vec<u8>,
    pub body: Vec<u8>,
}

impl Message {
    /// The key, where it is words.
    pub fn key_in_words(&self) -> Result<&str> {
        let words = std::str::from_utf8(&self.key);
        words.map_err(|_| roka_core::refuse("key_not_words"))
    }
}

/// Takes in what was heard, in the transaction it is given: all of it, or with an error none.
pub type Takes = Arc<dyn Fn(Tx, Vec<Message>) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// One that listens to a topic. Every group hears everything; the instances of one share it among them.
#[derive(Clone)]
pub struct Ear {
    pub topic: &'static str,
    pub group: &'static str,
    /// So many at once at most.
    pub most: u16,
    pub takes: Takes,
}

impl Ear {
    pub fn new<F, Fut>(topic: &'static str, group: &'static str, takes: F) -> Self
    where
        F: Fn(Tx, Vec<Message>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            topic,
            group,
            most: 500,
            takes: Arc::new(move |tx, all| Box::pin(takes(tx, all))),
        }
    }
}

pub trait Say {
    /// Tells whoever listens to the topic, once this is committed. Those with the same key are heard in the order they were said,
    /// where the other system keeps one.
    fn say(&self, topic: &str, key: &str, body: Json) -> Result<()>;
}

pub const SERVICE: &str = "streams";

/// Whether this deployment tells others at all (APP_STREAMS_URL is set, or it is simulated): a system that tells only where
/// there is somebody to tell asks before it says, as [`Say::say`] refuses where nobody listens.
pub fn on(tx: &Tx) -> bool {
    tx.shared::<Streams>().is_ok()
}

impl Say for Tx {
    fn say(&self, topic: &str, key: &str, body: Json) -> Result<()> {
        if self.shared::<Streams>().is_err() {
            return Err(
                anyhow!("something is said to {topic}, and APP_STREAMS_URL is not set").into(),
            );
        }
        let (topic, key) = (topic.to_owned(), key.to_owned());
        let turn = outside::turn();
        self.with_commit(|last| {
            last.change(
                "say",
                Some(1),
                "INSERT INTO roka_streams.said (topic, key, mark, body, turn) VALUES ($1, $2, $3, $4, coalesce($5::bigint, roka.outside_turn()))",
                vec![
                    Box::new(topic),
                    Box::new(key),
                    Box::new(Uuid::new_v4()),
                    Box::new(body),
                    Box::new(turn),
                ],
            );
        });
        self.wakes();
        Ok(())
    }
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "streams");

/// One to be carried over.
pub(crate) struct Out {
    pub id: i64,
    pub key: String,
    pub mark: Uuid,
    pub body: Vec<u8>,
    pub turn: Option<i64>,
}

/// The other system, whichever it is.
pub(crate) trait Other: Send + Sync {
    /// Says all of these to one topic, in their order. Refused: it answers, and does not take one of them, however often it is
    /// said. Otherwise it may take them later.
    fn say<'a>(
        &'a self,
        topic: &'a str,
        all: &'a [Out],
    ) -> BoxFuture<'a, std::result::Result<(), No<anyhow::Error>>>;

    /// Listens until `stop` says so, or something goes wrong.
    fn hear<'a>(
        &'a self,
        s: &'a Running,
        ear: &'a Ear,
        stop: &'a watch::Receiver<bool>,
    ) -> BoxFuture<'a, anyhow::Result<()>>;
}

/// All there is to say and to hear, with one other system.
pub struct Streams {
    other: Option<Box<dyn Other>>,
    ears: Vec<Ear>,
    me: Uuid,
    /// Topics that were not taken lately: until when each is left alone.
    rests: Mutex<HashMap<String, Instant>>,
}

/// So long somebody has a turn without taking it again; and nothing done in one takes longer than a part of it.
pub(crate) const TURN: f64 = 30.0;
pub(crate) const WITHIN: Duration = Duration::from_secs(10);
/// So many of a topic are carried over at once, and so many topics.
const CARRIED: i64 = 500;
const TOPICS: usize = 8;
/// So long a topic that was not taken is left alone.
const REST: Duration = Duration::from_secs(5);
/// So often it is looked whether what is said is simulated and whether the system may only be looked at.
const LOOKS: Duration = Duration::from_secs(5);
/// What was said waits no longer than this where somebody carries it over and the other system takes it.
const LONG: Duration = Duration::from_mins(5);
/// After so many failures of one by itself it waits for a person.
const TRIES: u32 = 5;
/// Nobody says the same again after so long.
const HEARD_FOR: &str = "7 days";

impl Streams {
    /// `url` is `kafka://name:password@one:9092,two:9092?tls=required` (the password by SCRAM-SHA-512), or
    /// `amqps://name:password@host/vhost` for RabbitMQ.
    pub fn open(url: &str, ears: Vec<Ear>) -> anyhow::Result<Self> {
        let other: anyhow::Result<Box<dyn Other>> = match url.split_once("://") {
            #[cfg(feature = "kafka")]
            Some(("kafka", _)) => kafka::Kafka::open(url).map(|it| Box::new(it) as _),
            #[cfg(not(feature = "kafka"))]
            Some(("kafka", _)) => Err(anyhow!(
                "streams: this program is built without Kafka: the feature kafka of roka"
            )),
            #[cfg(feature = "rabbitmq")]
            Some(("amqp" | "amqps", _)) => rabbit::Rabbit::open(url).map(|it| Box::new(it) as _),
            #[cfg(not(feature = "rabbitmq"))]
            Some(("amqp" | "amqps", _)) => Err(anyhow!(
                "streams: this program is built without RabbitMQ: the feature rabbitmq of roka"
            )),
            // It holds a password: the error must not show it.
            _ => Err(anyhow!(
                "streams: not an address such as kafka://host:9092 or amqps://name:password@host"
            )),
        };
        Ok(Self::with(Some(other?), ears))
    }

    pub fn simulated(ears: Vec<Ear>) -> Self {
        Self::with(None, ears)
    }

    pub fn hosts(url: &str) -> Vec<String> {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        let there = rest.split(['/', '?']).next().unwrap_or_default();
        let hosts = there.rsplit('@').next().unwrap_or_default();
        let host = |one: &str| {
            let port = one
                .rsplit_once(':')
                .filter(|(_, port)| port.bytes().all(|c| c.is_ascii_digit()));
            port.map_or(one, |(host, _)| host).to_owned()
        };
        hosts.split(',').map(host).collect()
    }

    /// With a system in the memory of a test.
    pub fn kept(kept: Kept, ears: Vec<Ear>) -> Self {
        Self::with(Some(Box::new(kept)), ears)
    }

    fn with(other: Option<Box<dyn Other>>, ears: Vec<Ear>) -> Self {
        Self {
            other,
            ears,
            me: Uuid::new_v4(),
            rests: Mutex::default(),
        }
    }

    pub(crate) fn ear(&self, topic: &str, group: &str) -> Result<&Ear> {
        let ear = self
            .ears
            .iter()
            .find(|e| e.topic == topic && e.group == group);
        Ok(ear.ok_or_else(|| anyhow!("nobody listens to {topic} as {group} any more"))?)
    }

    /// Says one that was refused before: refused again, it is given up again.
    pub(crate) async fn say_one(
        self: &Arc<Self>,
        cx: &Context,
        topic: &str,
        out: Out,
    ) -> Result<()> {
        let way = outside::way(cx, SERVICE).await?;
        let (running, out) = (Running::of(self, cx), [out]);
        let said = tokio::time::timeout(2 * WITHIN, running.says(way, topic, &out)).await;
        let failed = match said {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(No::Refused(why))) => roka_tasks::Failed::Refused(why),
            Ok(Err(No::NotDone(why))) => roka_tasks::Failed::NotDone(why),
            Ok(Err(No::Unknown(why))) => roka_tasks::Failed::Unknown(why),
            Err(_) => roka_tasks::Failed::TooLong,
        };
        roka_tasks::outcome("streams", roka_tasks::Twice::InIt, Err(failed))
    }

    /// Carries over and listens until `stop` says so, and finishes what it has begun.
    pub async fn run(self: &Arc<Self>, cx: &Context, stop: &watch::Receiver<bool>) {
        let running = Running::of(self, cx);
        let mut all = JoinSet::new();
        all.spawn(running.clone().carries(stop.clone()));
        for ear in &self.ears {
            let (running, ear, stop) = (running.clone(), ear.clone(), stop.clone());
            all.spawn(async move { running.hears(&ear, stop).await });
        }
        while let Some(ended) = all.join_next().await {
            if let Err(error) = ended {
                // One alone would be missing until the program is begun anew: whoever runs this sees that it ended.
                tracing::error!(%error, "streams");
                return;
            }
        }
    }

    /// Carries over some of what was said, one instance at a time; what cannot be carried over is left for later or for a person,
    /// and holds up no other topic. Gives how many went.
    pub async fn carry(self: &Arc<Self>, cx: &Context) -> Result<i64> {
        Running::of(self, cx).carry().await
    }

    /// What was said and has not been carried over for longer than it should wait, by topic.
    pub async fn late(self: &Arc<Self>, cx: &Context) -> Result<Vec<Late>> {
        Running::of(self, cx).late().await
    }

    fn rests(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.rests.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// TLS against the certificates this machine trusts.
#[cfg(any(feature = "kafka", feature = "rabbitmq"))]
fn tls() -> anyhow::Result<rustls::ClientConfig> {
    use rustls_platform_verifier::ConfigVerifierExt;
    // An error says only that it has been set before, to the same.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    Ok(rustls::ClientConfig::with_platform_verifier()?)
}

/// The streams of a running system.
#[derive(Clone)]
pub(crate) struct Running {
    cx: Context,
    streams: Arc<Streams>,
}

impl Running {
    pub(crate) fn of(streams: &Arc<Streams>, cx: &Context) -> Self {
        Self {
            cx: cx.clone(),
            streams: streams.clone(),
        }
    }

    /// Goes on whatever happens to the other system: after each failure it waits longer.
    async fn hears(&self, ear: &Ear, stop: watch::Receiver<bool>) {
        let mut wait = Duration::from_secs(1);
        while !*stop.borrow() {
            let Some(other) = self.other_there().await else {
                rest(&stop, LOOKS).await;
                continue;
            };
            let begun = Instant::now();
            let Err(error) = self.hears_until(other, ear, &stop).await else {
                continue;
            };
            if begun.elapsed() > Duration::from_mins(1) {
                wait = Duration::from_secs(1);
            }
            tracing::warn!(error = format!("{error:#}"), topic = ear.topic, again_in = ?wait, "not listening");
            rest(&stop, wait).await;
            wait = (wait * 2).min(Duration::from_mins(1));
        }
    }

    async fn other_there(&self) -> Option<&dyn Other> {
        let other = self.streams.other.as_deref()?;
        if self.only_looked_at().await {
            return None;
        }
        match self.stands().await {
            Ok(stands) => (stands.way(None) == Way::Real).then_some(other),
            Err(error) => {
                tracing::warn!(%error, "whether the streams are simulated is not known: not listening");
                None
            }
        }
    }

    async fn hears_until(
        &self,
        other: &dyn Other,
        ear: &Ear,
        stop: &watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        let (over, is_over) = watch::channel(false);
        let mut hearing = other.hear(self, ear, &is_over);
        loop {
            tokio::select! {
                heard = &mut hearing => return heard,
                () = rest(stop, LOOKS), if !*is_over.borrow() => {
                    if *stop.borrow() || self.other_there().await.is_none() {
                        over.send_replace(true);
                    }
                }
            }
        }
    }

    async fn stands(&self) -> Result<Stands> {
        self.cx.shared::<Outside>()?.stands(&self.cx, SERVICE).await
    }

    async fn says(
        &self,
        way: Way,
        topic: &str,
        all: &[Out],
    ) -> std::result::Result<(), No<anyhow::Error>> {
        let Some(answers) = way.answers() else {
            let Some(other) = &self.streams.other else {
                return Err(No::NotDone(anyhow!("APP_STREAMS_URL is not set")));
            };
            return other.say(topic, all).await;
        };
        if answers == Answers::Refuses && all.len() > 1 {
            return Err(No::Refused(anyhow!("the simulated side refuses")));
        }
        let hears = self.streams.ears.iter().any(|ear| ear.topic == topic);
        if hears && self.only_looked_at().await {
            return Err(No::NotDone(anyhow!("the system may only be looked at")));
        }
        for out in all {
            let said = outside::in_words(&out.body);
            let said = serde_json::json!({"key": out.key, "body": said});
            let kept = outside::sent(&self.cx, SERVICE, topic, &said, answers).await;
            kept.map_err(|error| No::NotDone(error.into_anyhow()))?;
        }
        answers.delays(WITHIN).await;
        if answers == Answers::Refuses {
            return Err(No::Refused(anyhow!("the simulated side refuses")));
        }
        let messages: Vec<_> = all
            .iter()
            .map(|out| Message {
                mark: Some(out.mark.to_string().into_bytes()),
                key: out.key.clone().into_bytes(),
                body: out.body.clone(),
            })
            .collect();
        let times = if answers == Answers::Twice { 2 } else { 1 };
        for ear in self.streams.ears.iter().filter(|ear| ear.topic == topic) {
            for some in messages.chunks(usize::from(ear.most.max(1))) {
                for _ in 0..times {
                    let taken = self.take(ear, some, &|_: usize, _: &mut Batch| {}).await;
                    taken.map_err(|error| No::Unknown(error.into_anyhow()))?;
                }
            }
        }
        Ok(())
    }

    /// Nothing new is taken in while the system may only be looked at: what others say stays with them until it is asked for again.
    async fn only_looked_at(&self) -> bool {
        let within = self.cx.within().await;
        within.is_ok_and(|within| within.only_looked_at)
    }

    async fn carries(self, stop: watch::Receiver<bool>) {
        let mut woken = self.cx.woken.subscribe();
        let mut pruned = None::<Instant>;
        while !*stop.borrow() {
            match self.carry().await {
                Ok(n) if n > 0 => continue,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "what was said is not carried over yet");
                    rest(&stop, REST).await;
                }
            }
            if pruned.is_none_or(|at| at.elapsed() > Duration::from_hours(1)) {
                pruned = Some(Instant::now());
                if let Err(error) = self.prune().await {
                    tracing::warn!(%error, "what was heard long ago");
                }
            }
            tokio::select! {
                () = rest(&stop, Duration::from_secs(1)) => {}
                _ = woken.changed() => {}
            }
        }
        self.leave("said").await;
    }

    async fn prune(&self) -> Result<()> {
        // By the database's clock, as they are written.
        let old = format!("at < now() - interval '{HEARD_FOR}'");
        roka_core::clear_out(&self.cx, "roka_streams.heard", &old, &[]).await
    }

    async fn carry(&self) -> Result<i64> {
        if !self.mine("said").await? {
            return Ok(0);
        }
        let mut ask = Batch::default();
        ask.read("said", TOPICS_SAID, Vec::new());
        let mut topics = Vec::new();
        for row in self.rows(ask).await? {
            topics.push(row.try_get::<_, String>(0)?);
        }
        {
            let mut rests = self.streams.rests();
            rests.retain(|_, until| *until > Instant::now());
            topics.retain(|topic| !rests.contains_key(topic));
        }
        let each: Vec<BoxFuture<'_, i64>> = topics
            .into_iter()
            .map(|topic| self.carry_or_rest(topic).boxed())
            .collect();
        let went: Vec<i64> = futures_util::stream::iter(each)
            .buffer_unordered(TOPICS)
            .collect()
            .await;
        Ok(went.into_iter().sum())
    }

    /// Where the other system does not take a topic now, it is left alone for a while.
    async fn carry_or_rest(&self, topic: String) -> i64 {
        match self.carry_topic(&topic).await {
            Ok(n) => n,
            Err(error) => {
                tracing::warn!(%error, topic, "what was said is not carried over yet");
                self.streams.rests().insert(topic, Instant::now() + REST);
                0
            }
        }
    }

    /// Carries over the first of one topic, in their order. An instance that stops after they were taken and before they are
    /// crossed off says them twice, with the same marks.
    async fn carry_topic(&self, topic: &str) -> Result<i64> {
        // Anew for each: among many slow ones the turn would run out.
        if !self.mine("said").await? {
            return Ok(0);
        }
        let mut ask = Batch::default();
        ask.read(
            "said",
            "SELECT id, key, mark, body::text, turn FROM roka_streams.said WHERE topic = $1 ORDER BY id LIMIT $2",
            vec![Box::new(topic.to_owned()), Box::new(CARRIED)],
        );
        let mut all = Vec::new();
        for row in self.rows(ask).await? {
            all.push(Out {
                id: row.try_get(0)?,
                key: row.try_get(1)?,
                mark: row.try_get(2)?,
                body: row.try_get::<_, String>(3)?.into_bytes(),
                turn: row.try_get(4)?,
            });
        }
        let (mut went, mut from) = (0, 0);
        // Together; where one of them is refused, one by one, so that it is known which.
        let mut most = all.len();
        let begun = Instant::now();
        while let Some(left) = all.get(from..(from + most).min(all.len())) {
            let stands = self.stands().await?;
            let turn = left.first().and_then(|out| out.turn);
            let way = stands.way(turn);
            let alike = left.iter().take_while(|out| stands.way(out.turn) == way);
            let some = &left[..alike.count()];
            // The turn is over soon: what is left goes in the next.
            if some.is_empty() || begun.elapsed() > WITHIN {
                break;
            }
            let says = tokio::time::timeout(WITHIN, self.says(way, topic, some));
            let said = match turn {
                Some(turn) => outside::as_of(turn, says).await,
                None => says.await,
            };
            let (mut done, mut waits) = (Batch::default(), None);
            match (said, some) {
                (Ok(Ok(())), _) => {}
                (Ok(Err(No::Refused(why))), [one]) => {
                    let why = format!("{why:#}");
                    tracing::error!(
                        why,
                        topic,
                        key = one.key,
                        "not taken: it waits for a person"
                    );
                    let task = given_up::Say::of(topic, one)?;
                    let cause = format!("said to {topic}");
                    let why = anyhow!(why).into();
                    waits = Some(roka_tasks::stopped(
                        &mut done,
                        &task,
                        &cause,
                        &why,
                        self.cx.now(),
                        one.turn,
                    )?);
                }
                (Ok(Err(No::Refused(_))), _) => {
                    most = 1;
                    continue;
                }
                (Ok(Err(No::NotDone(why) | No::Unknown(why))), _) => return Err(why.into()),
                (Err(_), _) => return Err(anyhow!("it takes too long").into()),
            }
            let ids: Vec<i64> = some.iter().map(|out| out.id).collect();
            done.change(
                "said",
                None,
                "DELETE FROM roka_streams.said WHERE id = ANY($1)",
                vec![Box::new(ids)],
            );
            self.together(done).await?;
            if let Some(waits) = waits {
                waits.told(&self.cx);
            }
            from += some.len();
            went += i64::try_from(some.len()).unwrap_or(CARRIED);
        }
        Ok(went)
    }

    async fn late(&self) -> Result<Vec<Late>> {
        let mut ask = Batch::default();
        ask.read(
            "said",
            "SELECT topic, count(*), extract(epoch FROM now() - min(at))::float8 FROM roka_streams.said GROUP BY topic HAVING min(at) < now() - $1 * interval '1 second'",
            vec![Box::new(LONG.as_secs_f64())],
        );
        let rows = self.rows(ask).await?;
        let one = |row: &tokio_postgres::Row| {
            Ok(Late {
                what: format!("said to {}", row.try_get::<_, &str>(0)?),
                due: row.try_get(1)?,
                oldest: row.try_get(2)?,
                why: "no instance carries it over (`rounds` in APP_DOES), or the other system does not take it: the log says".into(),
            })
        };
        rows.iter().map(one).collect()
    }

    /// Takes a turn, or takes it once more: by the clock of the database, the one all instances share.
    pub(crate) async fn mine(&self, name: &str) -> Result<bool> {
        let mut ask = Batch::default();
        ask.read(
            "a turn",
            "INSERT INTO roka_streams.turn (name, by, until) VALUES ($1, $2, now() + $3 * interval '1 second') ON CONFLICT (name) DO UPDATE SET by = $2, until = excluded.until WHERE turn.by = $2 OR turn.until < now() RETURNING 1",
            vec![Box::new(name.to_owned()), Box::new(self.streams.me), Box::new(TURN)],
        );
        Ok(!self.rows(ask).await?.is_empty())
    }
    /// Leaves it to another at once.
    pub(crate) async fn leave(&self, name: &str) {
        let mut ask = Batch::default();
        let with: Vec<Param> = vec![Box::new(name.to_owned()), Box::new(self.streams.me)];
        ask.change(
            "a turn",
            None,
            "DELETE FROM roka_streams.turn WHERE name = $1 AND by = $2",
            with,
        );
        let _ = self.alone(ask).await; // it runs out by itself
    }

    async fn alone(&self, batch: Batch) -> Result<Vec<Got>> {
        let db = self.cx.write.get().await?;
        Ok(batch.alone(&db).await?)
    }
    /// The rows of the last statement of these.
    pub(crate) async fn rows(&self, batch: Batch) -> Result<Vec<tokio_postgres::Row>> {
        let got = self.alone(batch).await?.pop();
        Ok(got.map(Got::rows).unwrap_or_default())
    }
    async fn together(&self, batch: Batch) -> Result<()> {
        let tx = roka_database::Tx::begin(&self.cx.write, roka_database::Mode::Write).await?;
        tx.commit(batch).await?;
        Ok(())
    }

    /// Takes in what was heard; `places` writes, for so many of them, how far was read. What goes wrong together is taken one by one,
    /// and one that goes wrong by itself, refused or again and again, waits for a person.
    pub(crate) async fn take(
        &self,
        ear: &Ear,
        all: &[Message],
        places: &(dyn Fn(usize, &mut Batch) + Sync),
    ) -> Result<()> {
        match self.new_in(ear, all, all.len(), places).await {
            Ok(()) => return Ok(()),
            Err(error) if no_fault_of_theirs(&error) => return Err(error),
            Err(_) => {}
        }
        for (nth, one) in all.iter().enumerate() {
            let mut tries = 0;
            while let Err(error) = self
                .new_in(ear, std::slice::from_ref(one), nth + 1, places)
                .await
            {
                // The database is away, not the message wrong: what is left is heard again when it is back.
                if no_fault_of_theirs(&error) {
                    return Err(error);
                }
                tries += 1;
                if tries >= TRIES || error.refusal().is_some() {
                    self.aside(ear, one, &error, nth + 1, places).await?;
                    break;
                }
                sleep(Duration::from_millis(200 << tries)).await;
            }
        }
        Ok(())
    }

    /// Takes in those that are new, in one transaction with their marks and with how far was read.
    async fn new_in(
        &self,
        ear: &Ear,
        all: &[Message],
        upto: usize,
        places: &(dyn Fn(usize, &mut Batch) + Sync),
    ) -> Result<()> {
        let caller = Caller::system(format!("heard on {}", ear.topic));
        let action = Action {
            audited: false,
            ..Action::new(format!("streams.{}", ear.topic))
        };
        let work = |tx: Tx| {
            let all = all.to_vec();
            // Each time it is done: a transaction another was in the way of is done again.
            tx.with_commit(|last| places(upto, last));
            async move {
                let marks: Vec<Vec<u8>> = all.iter().filter_map(|m| m.mark.clone()).collect();
                let mut new = all;
                if !marks.is_empty() {
                    let first: Vec<Heard> =
                        tx.all(HEARD, &[&ear.topic, &ear.group, &marks]).await?;
                    let mut first: std::collections::HashSet<Vec<u8>> =
                        first.into_iter().map(|h| h.mark).collect();
                    // One that is there twice among these counts once too.
                    new.retain(|m| m.mark.as_ref().is_none_or(|mark| first.remove(mark)));
                }
                if !new.is_empty() {
                    (ear.takes)(tx.clone(), new).await?;
                }
                Ok(())
            }
        };
        self.cx.transaction(&caller, &action, work).await
    }

    /// Has one wait for a person; it counts as heard, so that it comes once however often it is told.
    async fn aside(
        &self,
        ear: &Ear,
        m: &Message,
        error: &roka_core::Error,
        upto: usize,
        places: &(dyn Fn(usize, &mut Batch) + Sync),
    ) -> Result<()> {
        tracing::error!(%error, topic = ear.topic, group = ear.group, key = %String::from_utf8_lossy(&m.key), "not taken in: it waits for a person");
        let mut last = Batch::default();
        let task = given_up::Hear::of(ear, m);
        let cause = format!("heard on {}", ear.topic);
        let waits = roka_tasks::stopped(&mut last, &task, &cause, error, self.cx.now(), None)?;
        if let Some(mark) = &m.mark {
            let with: Vec<Param> = vec![
                Box::new(ear.topic),
                Box::new(ear.group),
                Box::new(vec![mark.clone()]),
            ];
            last.read("its mark", HEARD, with);
        }
        places(upto, &mut last);
        self.together(last).await?;
        waits.told(&self.cx);
        Ok(())
    }
}

/// The topics something was said to, each found by the index: there may be a million of one and one of another.
const TOPICS_SAID: &str = "WITH RECURSIVE t AS ((SELECT topic FROM roka_streams.said ORDER BY topic LIMIT 1) UNION ALL SELECT (SELECT s.topic FROM roka_streams.said s WHERE s.topic > t.topic ORDER BY s.topic LIMIT 1) FROM t WHERE t.topic IS NOT NULL) SELECT topic FROM t WHERE topic IS NOT NULL";
/// Keeps marks, and gives those that were not there.
const HEARD: &str = "INSERT INTO roka_streams.heard (topic, grp, mark) SELECT $1, $2, m FROM unnest($3::bytea[]) m ON CONFLICT DO NOTHING RETURNING mark";

#[derive(roka_core::Record)]
struct Heard {
    mark: Vec<u8>,
}

/// It went wrong for what the database was just then, not for what was heard.
fn no_fault_of_theirs(error: &roka_core::Error) -> bool {
    error.is_database_away() || error.is_held_up() || error.collided()
}

extern crate roka_core as roka;

pub(crate) async fn rest(stop: &watch::Receiver<bool>, how_long: Duration) {
    let mut stop = stop.clone();
    tokio::select! {
        () = sleep(how_long) => {}
        _ = stop.wait_for(|stop| *stop) => {}
    }
}
