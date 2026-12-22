//! What cannot be said, and what cannot be taken in: it waits for a person among the tasks (the command `tasks`), so that what
//! comes after it goes on. Tried again, it is done as a task: out of the order it was in.

use std::sync::Arc;

use anyhow::Context as _;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use roka_core::Result;
use roka_tasks::{Job, Queue, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{Ear, Message, Out, Running, Streams};

/// The kinds of work of this crate.
pub fn tasks(queue: &mut Queue) -> std::result::Result<(), String> {
    queue.add::<Say>()?;
    queue.add::<Hear>()
}

/// Something the other system refused.
#[derive(Serialize, Deserialize)]
pub(crate) struct Say {
    topic: String,
    key: String,
    mark: Uuid,
    body: Json,
}

impl Say {
    pub(crate) fn of(topic: &str, out: &Out) -> Result<Self> {
        Ok(Self {
            topic: topic.to_owned(),
            key: out.key.clone(),
            mark: out.mark,
            body: serde_json::from_slice(&out.body)?,
        })
    }
}

impl Task for Say {
    const NAME: &'static str = "roka.streams.say";

    async fn run(self, job: Job) -> Result<()> {
        let streams: Arc<Streams> = job.shared()?;
        let out = Out {
            id: 0,
            key: self.key,
            mark: self.mark,
            body: serde_json::to_vec(&self.body)?,
        };
        streams.say_one(&self.topic, out).await
    }
}

/// Something one that listens could not take in.
#[derive(Serialize, Deserialize)]
pub(crate) struct Hear {
    topic: String,
    group: String,
    mark: Option<String>,
    key: String,
    body: Body,
}

/// As it came: in words where it is any, so that who looks at it can read it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Body {
    Text(String),
    Base64(String),
}

impl Hear {
    pub(crate) fn of(ear: &Ear, m: &Message) -> Self {
        // A zero is a letter in words, and none the database keeps.
        let text = std::str::from_utf8(&m.body).ok();
        let body = match text.filter(|text| !text.contains('\0')) {
            Some(text) => Body::Text(text.to_owned()),
            None => Body::Base64(BASE64_STANDARD.encode(&m.body)),
        };
        Self {
            topic: ear.topic.to_owned(),
            group: ear.group.to_owned(),
            mark: m.mark.clone(),
            key: m.key.clone(),
            body,
        }
    }
}

impl Task for Hear {
    const NAME: &'static str = "roka.streams.hear";

    async fn run(self, job: Job) -> Result<()> {
        let streams: Arc<Streams> = job.shared()?;
        let ear = streams.ear(&self.topic, &self.group)?.clone();
        let one = Message {
            mark: self.mark,
            key: self.key,
            body: match self.body {
                Body::Text(text) => text.into_bytes(),
                Body::Base64(said) => BASE64_STANDARD.decode(said).context("its body")?,
            },
        };
        // Its mark was kept when it was put aside: it is done once, and here.
        Running::of(&streams, job.context())
            .taken_in(&ear, vec![one])
            .await
    }
}
