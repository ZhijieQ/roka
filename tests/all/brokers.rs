//! What devices report, told to a Kafka or a RabbitMQ and heard back by two instances of a group: each once. Run by hand with the
//! two running (APP_TEST_KAFKA_URL, APP_TEST_AMQP_URL): `cargo nextest run -p roka-tests --run-ignored all -E "test(brokers::)"`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering::SeqCst},
    },
    time::Duration,
};

use roka::{
    core::{Action, Caller},
    prelude::{Ear, Tx},
    streams::{Say as _, Streams},
};
use roka_testing::{SignedDuration, TestApp, json};

use crate::until;

fn heard_by(topic: &'static str, heard: &Arc<Mutex<Vec<String>>>) -> Ear {
    let heard = heard.clone();
    Ear::new(topic, "warehouse", move |_tx, all| {
        let heard = heard.clone();
        async move {
            let mut kept = heard.lock().unwrap();
            kept.extend(
                all.into_iter()
                    .map(|m| String::from_utf8_lossy(&m.body).into_owned()),
            );
            Ok(())
        }
    })
}

/// The same, where the database goes away so many times while something is taken in: more often than a RabbitMQ gives one again by
/// itself (twenty times).
fn heard_at_last(
    topic: &'static str,
    heard: &Arc<Mutex<Vec<String>>>,
    tries: &Arc<AtomicU32>,
) -> Ear {
    let (heard, tries) = (heard.clone(), tries.clone());
    Ear::new(topic, "warehouse", move |_tx, all| {
        let (heard, tries) = (heard.clone(), tries.clone());
        async move {
            if tries.fetch_add(1, SeqCst) < 25 {
                return Err(roka_database::Error::Unreached(Duration::ZERO).into());
            }
            let said = all.into_iter().map(|m| String::from_utf8(m.body).unwrap());
            heard.lock().unwrap().extend(said);
            Ok(())
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "wants a RabbitMQ"]
async fn rabbitmq_lets_nothing_go_however_often_it_was_given() {
    let (topic, tries) = (topic(), Arc::new(AtomicU32::new(0)));
    let heard = Arc::new(Mutex::new(Vec::new()));
    let url = at("APP_TEST_AMQP_URL", RABBIT);
    let settings = [("APP_STREAMS_URL", url.as_str())];
    let app = readings::app().hear(heard_at_last(topic, &heard, &tries));
    let app = TestApp::start(app, &settings).await;
    let (streams, cx) = (
        app.context().shared::<Streams>().unwrap(),
        app.context().clone(),
    );
    let mut said = false;
    // Listens anew each time, for by itself it would wait longer and longer.
    for nth in 1..=26 {
        let (stop, stops) = tokio::sync::watch::channel(false);
        let (streams, cx) = (streams.clone(), cx.clone());
        let runs = tokio::spawn(async move { streams.run(&cx, &stops).await });
        if !std::mem::replace(&mut said, true) {
            listened_to(&url, topic, 1).await;
            let (who, action) = (Caller::system("test"), Action::new("test.say"));
            let say = |tx: Tx| async move { tx.say(topic, "a", json!({"n": 1})) };
            app.context().transaction(&who, &action, say).await.unwrap();
        }
        for _ in 0..100 {
            if tries.load(SeqCst) >= nth {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        stop.send_replace(true);
        runs.await.unwrap();
    }
    assert_eq!(*heard.lock().unwrap(), [r#"{"n": 1}"#]);
    assert_eq!(tries.load(SeqCst), 26);
}

async fn listened_to(url: &str, topic: &str, by: u32) {
    let how = lapin::ConnectionProperties::default();
    let asks = lapin::Connection::connect(url, how).await.unwrap();
    let queue = format!("{topic}.warehouse");
    let only_look = lapin::options::QueueDeclareOptions {
        passive: true,
        ..Default::default()
    };
    until::holds("a queue that is listened to", async || {
        let channel = asks.create_channel().await.unwrap();
        let there = channel.queue_declare(
            queue.as_str().into(),
            only_look,
            lapin::types::FieldTable::default(),
        );
        there.await.is_ok_and(|queue| queue.consumer_count() == by)
    })
    .await;
}

const RABBIT: &str = "amqp://guest:guest@127.0.0.1:15673/%2f";

async fn all_of_it(url: &str, topic: &'static str) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let settings = [("APP_STREAMS_URL", url), ("READINGS_FORWARD_TOPIC", topic)];
    let one = TestApp::start(readings::app().hear(heard_by(topic, &heard)), &settings).await;
    let two = one
        .again(readings::app().hear(heard_by(topic, &heard)), &[])
        .await;
    let (_stop, stops) = tokio::sync::watch::channel(false);
    for app in [&one, &two] {
        let (streams, cx, stops) = (
            app.context().shared::<Streams>().unwrap(),
            app.context().clone(),
            stops.clone(),
        );
        tokio::spawn(async move { streams.run(&cx, &stops).await });
    }
    if url.starts_with("amqp") {
        listened_to(url, topic, 2).await;
    }
    let admin = one.admin().await;
    let site = admin
        .post("/api/sites", json!({"name": "North"}))
        .await
        .ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sensor = admin
        .post(
            &format!("/api/sites/{site}/sensors"),
            json!({"name": "a", "unit": "°C"}),
        )
        .await
        .ok();
    let sensor = sensor["id"].as_str().unwrap().to_owned();
    let (device, account) = one.program("gateway").await;
    one.grant(&account.to_string(), "device", Some(("site", &site)))
        .await;
    for n in 0..20 {
        let at = one.now() + SignedDuration::from_secs(n);
        let one = json!({"readings": [{"sensor_id": sensor, "at": at, "value": 1.0}]});
        device
            .post(&format!("/api/sites/{site}/readings"), one)
            .await
            .ok();
    }
    for _ in 0..200 {
        if heard.lock().unwrap().len() >= 20 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let all = heard.lock().unwrap().clone();
    assert_eq!(all.len(), 20, "each once: {all:?}");
}

fn at(name: &str, usual: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| usual.to_owned())
}
fn topic() -> &'static str {
    Box::leak(format!("t-{}", uuid::Uuid::new_v4()).into_boxed_str())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "wants a RabbitMQ"]
async fn by_rabbitmq() {
    all_of_it(&at("APP_TEST_AMQP_URL", RABBIT), topic()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "wants a Kafka"]
async fn by_kafka() {
    let url = at("APP_TEST_KAFKA_URL", "kafka://127.0.0.1:19092");
    let topic = topic();
    let host = url.trim_start_matches("kafka://").to_owned();
    let client = rskafka::client::ClientBuilder::new(vec![host])
        .build()
        .await
        .unwrap();
    client
        .controller_client()
        .unwrap()
        .create_topic(topic, 4, 1, 5_000)
        .await
        .unwrap();
    all_of_it(&url, topic).await;
}
