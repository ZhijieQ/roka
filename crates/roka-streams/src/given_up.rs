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

use crate::{Ear, Message, Out, Streams};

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
            turn: roka_core::outside::turn(),
        };
        streams.say_one(job.context(), &self.topic, out).await
    }
}

/// Something one that listens could not take in.
#[derive(Serialize, Deserialize)]
pub(crate) struct Hear {
    topic: String,
    group: String,
    mark: Option<Bytes>,
    key: Bytes,
    body: Bytes,
}

/// As it came: in words where it is any, so that who looks at it can read it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Bytes {
    Text(String),
    Base64(String),
}

impl Bytes {
    fn of(bytes: &[u8]) -> Self {
        // A zero is a letter in words, and none the database keeps.
        let text = std::str::from_utf8(bytes).ok();
        match text.filter(|text| !text.contains('\0')) {
            Some(text) => Self::Text(text.to_owned()),
            None => Self::Base64(BASE64_STANDARD.encode(bytes)),
        }
    }
    fn back(self) -> anyhow::Result<Vec<u8>> {
        match self {
            Self::Text(text) => Ok(text.into_bytes()),
            Self::Base64(said) => BASE64_STANDARD.decode(said).context("no base64"),
        }
    }
}

impl Hear {
    pub(crate) fn of(ear: &Ear, m: &Message) -> Self {
        Self {
            topic: ear.topic.to_owned(),
            group: ear.group.to_owned(),
            mark: m.mark.as_deref().map(Bytes::of),
            key: Bytes::of(&m.key),
            body: Bytes::of(&m.body),
        }
    }
}

impl Task for Hear {
    const NAME: &'static str = "roka.streams.hear";

    async fn run(self, job: Job) -> Result<()> {
        let streams: Arc<Streams> = job.shared()?;
        let ear = streams.ear(&self.topic, &self.group)?.clone();
        let one = Message {
            mark: self.mark.map(Bytes::back).transpose()?,
            key: self.key.back()?,
            body: self.body.back()?,
        };
        // Its mark was kept when it was put aside: it is done once, and here.
        job.finish(|tx| (ear.takes)(tx, vec![one.clone()])).await
    }
}
