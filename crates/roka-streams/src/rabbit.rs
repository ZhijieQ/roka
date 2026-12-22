//! RabbitMQ: a topic is an exchange that gives everything to every queue, a group is a queue of it. What was taken in is told it
//! only then; what comes twice, because we stopped in between, is known by its mark.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use futures_util::{StreamExt, future::BoxFuture};
use lapin::{
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, ErrorKind,
    ExchangeKind,
    message::Delivery,
    options::{
        BasicAckOptions, BasicConsumeOptions, BasicPublishOptions, BasicQosOptions,
        ConfirmSelectOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
    },
    protocol::{AMQPErrorKind, AMQPSoftError},
    types::{AMQPValue, FieldTable},
};
use roka_calls::No;
use roka_database::Batch;
use tokio::{
    sync::{Mutex, watch},
    time::{Instant, timeout, timeout_at},
};
use url::Url;

use crate::{Ear, Message, Other, Out, Running, WITHIN};

pub(crate) struct Rabbit {
    url: String,
    /// By which is said; made anew when it has broken.
    says: Mutex<Option<(Connection, Channel)>>,
}

/// What comes within so long is taken in together.
const TOGETHER: Duration = Duration::from_millis(50);
/// The most bytes of a routing key, or of a name, in AMQP.
const LONGEST_KEY: usize = 255;

impl Rabbit {
    pub fn open(url: &str) -> Result<Self> {
        let at = Url::parse(url)
            .map_err(|_| anyhow!("streams: not an address such as amqps://name:password@host"))?;
        let near = matches!(at.host_str(), Some("127.0.0.1" | "localhost"));
        ensure!(
            at.scheme() == "amqps" || near || at.password().is_none(),
            "streams: a password goes over TLS only: amqps://"
        );
        Ok(Self {
            url: url.to_owned(),
            says: Mutex::default(),
        })
    }

    async fn connect(&self) -> Result<(Connection, Channel)> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let made = async {
            let connection =
                Connection::connect(&self.url, ConnectionProperties::default()).await?;
            let channel = connection.create_channel().await?;
            anyhow::Ok((connection, channel))
        };
        timeout(WITHIN, made)
            .await
            .context("RabbitMQ does not answer")?
    }

    /// Says these to one topic: refused where RabbitMQ answers that it takes no such thing.
    async fn publish(&self, topic: &str, all: &[Out]) -> Result<(), No<anyhow::Error>> {
        if let Some(long) = all.iter().find(|out| out.key.len() > LONGEST_KEY) {
            return Err(No::Refused(anyhow!(
                "RabbitMQ takes keys of {LONGEST_KEY} bytes at most, not {}",
                long.key.len()
            )));
        }
        if topic.len() > LONGEST_KEY {
            return Err(No::Broken(anyhow!(
                "RabbitMQ takes no name of a topic longer than {LONGEST_KEY} bytes"
            )));
        }
        let mut says = self.says.lock().await;
        if says.as_ref().is_none_or(|(connection, channel)| {
            !connection.status().connected() || !channel.status().connected()
        }) {
            let made = self.connect().await.map_err(No::Broken)?;
            made.1
                .confirm_select(ConfirmSelectOptions::default())
                .await
                .map_err(broken)?;
            *says = Some(made);
        }
        let Some((_, channel)) = &*says else {
            return Ok(());
        };
        let said = async {
            exchange(channel, topic).await.map_err(No::Broken)?;
            let mut taken = Vec::with_capacity(all.len());
            for out in all {
                let about = BasicProperties::default()
                    .with_message_id(out.mark.to_string().into())
                    .with_content_type("application/json".into())
                    .with_delivery_mode(2); // kept on its disk
                let one = channel.basic_publish(
                    topic.into(),
                    out.key.as_str().into(),
                    BasicPublishOptions::default(),
                    &out.body,
                    about,
                );
                taken.push(one.await.map_err(no)?);
            }
            for one in taken {
                if !matches!(one.await.map_err(no)?, Confirmation::Ack(_)) {
                    return Err(No::Broken(anyhow!("RabbitMQ did not take it")));
                }
            }
            Ok(())
        };
        let said = said.await;
        if said.is_err() {
            *says = None;
        }
        said
    }

    async fn listen(&self, s: &Running, ear: &Ear, stop: &watch::Receiver<bool>) -> Result<()> {
        let (connection, channel) = self.connect().await?;
        exchange(&channel, ear.topic).await?;
        let queue = format!("{}.{}", ear.topic, ear.group);
        // On several machines at once, where there are several.
        let kind = AMQPValue::LongString("quorum".into());
        let mut how = FieldTable::default();
        how.insert("x-queue-type".into(), kind);
        let lasts = QueueDeclareOptions {
            durable: true,
            ..QueueDeclareOptions::default()
        };
        channel
            .queue_declare(queue.as_str().into(), lasts, how)
            .await?;
        let all = QueueBindOptions::default();
        channel
            .queue_bind(
                queue.as_str().into(),
                ear.topic.into(),
                "".into(),
                all,
                FieldTable::default(),
            )
            .await?;
        let most = ear.most.max(1);
        channel.basic_qos(most, BasicQosOptions::default()).await?;
        let mut comes = channel
            .basic_consume(
                queue.as_str().into(),
                "".into(),
                BasicConsumeOptions::default(),
                FieldTable::default(),
            )
            .await?;
        let mut ends = stop.clone();
        loop {
            let first = tokio::select! {
                one = comes.next() => one.context("RabbitMQ has let go of us")??,
                _ = ends.wait_for(|stop| *stop) => break,
            };
            let mut some = vec![first];
            let until = Instant::now() + TOGETHER;
            while some.len() < usize::from(most) {
                match timeout_at(until, comes.next()).await {
                    Ok(Some(one)) => some.push(one?),
                    Ok(None) | Err(_) => break,
                }
            }
            let all: Vec<Message> = some.iter().map(message).collect();
            let nothing = |_: usize, _: &mut Batch| {};
            s.take(ear, &all, &nothing)
                .await
                .map_err(|stop| anyhow!("{stop}"))?;
            if let Some(last) = some.last() {
                let to_here = BasicAckOptions { multiple: true };
                last.acker.ack(to_here).await?;
            }
        }
        // What was sent and not told is given to another.
        let _ = timeout(Duration::from_secs(2), connection.close(200, "".into())).await;
        Ok(())
    }
}

fn broken(error: lapin::Error) -> No<anyhow::Error> {
    No::Broken(error.into())
}

/// How it says that it does not take one, which is then no better later: it is too large. That we may not say anything there,
/// or that the topic is gone, is said in the same way, and is no fault of the message.
fn no(error: lapin::Error) -> No<anyhow::Error> {
    let refused = matches!(
        error.kind(),
        ErrorKind::ProtocolError(why) if matches!(
            why.kind(),
            AMQPErrorKind::Soft(AMQPSoftError::PRECONDITIONFAILED | AMQPSoftError::CONTENTTOOLARGE)
        )
    );
    if refused {
        No::Refused(error.into())
    } else {
        No::Broken(error.into())
    }
}

impl Other for Rabbit {
    fn say<'a>(
        &'a self,
        topic: &'a str,
        all: &'a [Out],
    ) -> BoxFuture<'a, Result<(), No<anyhow::Error>>> {
        Box::pin(self.publish(topic, all))
    }

    fn hear<'a>(
        &'a self,
        s: &'a Running,
        ear: &'a Ear,
        stop: &'a watch::Receiver<bool>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.listen(s, ear, stop))
    }
}

async fn exchange(channel: &Channel, topic: &str) -> Result<()> {
    let lasts = ExchangeDeclareOptions {
        durable: true,
        ..ExchangeDeclareOptions::default()
    };
    channel
        .exchange_declare(
            topic.into(),
            ExchangeKind::Fanout,
            lasts,
            FieldTable::default(),
        )
        .await?;
    Ok(())
}

fn message(d: &Delivery) -> Message {
    Message {
        mark: d.properties.message_id().as_ref().map(ToString::to_string),
        key: d.routing_key.to_string(),
        body: d.data.clone(),
    }
}
