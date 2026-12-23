//! Another system in the memory of a test: it keeps what is said to it and tells it to whoever listens, each once.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use futures_util::future::BoxFuture;
use roka_calls::No;
use roka_database::Batch;
use tokio::sync::watch;

use crate::{Ear, Message, Other, Out, Running};

/// What was said, by topic, and what the test makes of it.
#[derive(Clone, Default)]
pub struct Kept(Arc<Inner>);

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    said: BTreeMap<String, Vec<Message>>,
    /// Topics that are not there.
    missing: BTreeSet<String>,
    /// Keys whose messages are refused.
    refused: BTreeSet<String>,
    /// How far each group has taken in each topic.
    taken: BTreeMap<(&'static str, &'static str), usize>,
}

impl Kept {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn changed(&self) {
        self.0.changed.send_modify(|n| *n += 1);
    }

    /// There is no such topic, or there is again.
    pub fn missing(&self, topic: &str, missing: bool) {
        let mut state = self.state();
        if missing {
            state.missing.insert(topic.to_owned());
        } else {
            state.missing.remove(topic);
        }
    }
    /// It takes nothing with this key, or it does again.
    pub fn refuses(&self, key: &str, refuses: bool) {
        let mut state = self.state();
        if refuses {
            state.refused.insert(key.to_owned());
        } else {
            state.refused.remove(key);
        }
    }
    /// The keys of what was said to a topic, in the order it came, in words.
    pub fn said(&self, topic: &str) -> Vec<String> {
        let state = self.state();
        let all = state.said.get(topic).into_iter().flatten();
        all.map(|m| String::from_utf8_lossy(&m.key).into_owned())
            .collect()
    }
    /// Somebody else says something to a topic.
    pub fn tell(&self, topic: &str, one: Message) {
        self.state()
            .said
            .entry(topic.to_owned())
            .or_default()
            .push(one);
        self.changed();
    }
    /// Waits until a group has taken in all that was said to a topic, or put it aside.
    pub async fn heard(&self, topic: &'static str, group: &'static str) {
        let mut changed = self.0.changed.subscribe();
        loop {
            {
                let state = self.state();
                let all = state.said.get(topic).map_or(0, Vec::len);
                if state.taken.get(&(topic, group)).copied().unwrap_or(0) >= all {
                    return;
                }
            }
            if changed.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Other for Kept {
    fn say<'a>(
        &'a self,
        topic: &'a str,
        all: &'a [Out],
    ) -> BoxFuture<'a, Result<(), No<anyhow::Error>>> {
        Box::pin(async move {
            {
                let mut state = self.state();
                if state.missing.contains(topic) {
                    return Err(No::NotDone(anyhow::anyhow!("there is no topic {topic}")));
                }
                if let Some(no) = all.iter().find(|out| state.refused.contains(&out.key)) {
                    return Err(No::Refused(anyhow::anyhow!("{} is not taken", no.key)));
                }
                let said = state.said.entry(topic.to_owned()).or_default();
                said.extend(all.iter().map(|out| Message {
                    mark: Some(out.mark.to_string().into_bytes()),
                    key: out.key.clone().into_bytes(),
                    body: out.body.clone(),
                }));
            }
            self.changed();
            Ok(())
        })
    }

    fn hear<'a>(
        &'a self,
        s: &'a Running,
        ear: &'a Ear,
        stop: &'a watch::Receiver<bool>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let (mut changed, mut stop) = (self.0.changed.subscribe(), stop.clone());
            while !*stop.borrow_and_update() {
                let at = (ear.topic, ear.group);
                let (from, some): (usize, Vec<Message>) = {
                    let state = self.state();
                    let from = state.taken.get(&at).copied().unwrap_or(0);
                    let all = state.said.get(ear.topic).into_iter().flatten();
                    let some = all.skip(from).take(usize::from(ear.most.max(1)));
                    (from, some.cloned().collect())
                };
                if some.is_empty() {
                    tokio::select! {
                        _ = changed.changed() => {}
                        _ = stop.changed() => {}
                    }
                    continue;
                }
                s.take(ear, &some, &|_: usize, _: &mut Batch| {})
                    .await
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                self.state().taken.insert(at, from + some.len());
                self.changed();
            }
            Ok(())
        })
    }
}
