//! What devices report, told to a Kafka or a RabbitMQ and heard back by two instances of a group: each once. Run by hand with the
//! two running (APP_TEST_KAFKA_URL, APP_TEST_AMQP_URL): `cargo nextest run -p roka-tests --run-ignored all -E "test(brokers::)"`.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use roka::{prelude::Ear, streams::Streams};
use roka_testing::{SignedDuration, TestApp, json};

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
    tokio::time::sleep(Duration::from_secs(2)).await; // a queue is there once somebody listens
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
    all_of_it(
        &at(
            "APP_TEST_AMQP_URL",
            "amqp://guest:guest@127.0.0.1:55672/%2f",
        ),
        topic(),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "wants a Kafka"]
async fn by_kafka() {
    let url = at("APP_TEST_KAFKA_URL", "kafka://127.0.0.1:59092");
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
