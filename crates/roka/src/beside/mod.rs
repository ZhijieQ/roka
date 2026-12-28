mod child;
mod decide;
mod keeper;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use http::{Request, Response};
pub use roka_calls::Body;
use roka_calls::{Failed, No, Twice};
use roka_core::Result;
use roka_tasks::{Job, Lane, given_back, outcome};
use serde::{Serialize, de::DeserializeOwned};
use tokio::sync::Notify;

pub use crate::machines::{How, Runs};
use crate::{EnvSetting, machines::Known};
pub(crate) use keeper::Keeper;

#[derive(Clone, Copy, Debug)]
pub struct Beside {
    pub name: &'static str,
    pub at: EnvSetting,
    pub memory: u64,
    pub args: &'static [&'static str],
    pub env: &'static [EnvSetting],
    pub at_once: usize,
    pub ready_at: &'static str,
    pub begins_within: Duration,
    pub runs: Runs,
    pub least: usize,
    pub most: usize,
    pub piles_within: Duration,
}

impl Beside {
    pub const fn new(name: &'static str, at: EnvSetting, memory: u64) -> Self {
        Self {
            name,
            at,
            memory,
            args: &[],
            env: &[],
            at_once: 1,
            ready_at: "/healthz",
            begins_within: Duration::from_mins(1),
            runs: Runs {
                how: How::Work,
                idle: 600,
                from: None,
                to: None,
            },
            least: 0,
            most: 1,
            piles_within: Duration::from_secs(10),
        }
    }
    #[must_use]
    pub const fn args(self, args: &'static [&'static str]) -> Self {
        Self { args, ..self }
    }
    #[must_use]
    pub const fn env(self, env: &'static [EnvSetting]) -> Self {
        Self { env, ..self }
    }
    #[must_use]
    pub const fn at_once(self, at_once: usize) -> Self {
        Self { at_once, ..self }
    }
    #[must_use]
    pub const fn ready_at(self, ready_at: &'static str) -> Self {
        Self { ready_at, ..self }
    }
    #[must_use]
    pub const fn begins_within(self, begins_within: Duration) -> Self {
        Self {
            begins_within,
            ..self
        }
    }
    #[must_use]
    pub const fn runs(self, runs: Runs) -> Self {
        Self { runs, ..self }
    }
    #[must_use]
    pub const fn between(self, least: usize, most: usize) -> Self {
        Self {
            least,
            most,
            ..self
        }
    }
    #[must_use]
    pub const fn piles_within(self, piles_within: Duration) -> Self {
        Self {
            piles_within,
            ..self
        }
    }

    pub const fn lane(&self) -> Lane {
        Lane::Own(self.name)
    }

    pub(crate) fn known(&self) -> Known {
        Known {
            name: self.name,
            usual: self.runs,
            least: self.least,
            most: self.most,
            memory: self.memory,
            at_once: self.at_once,
        }
    }

    pub(crate) fn wrong(&self) -> Option<String> {
        let no = |what: &str| Some(format!("the program {}: {what}", self.name));
        if let Some(wrong) = self.lane().wrong() {
            return Some(wrong);
        }
        if self.at_once == 0 || self.memory == 0 {
            return no("it does nothing at once, or may hold nothing");
        }
        if self.least > self.most {
            return no("the least of it are more than the most");
        }
        if !self.ready_at.starts_with('/') {
            return no("where it is asked whether it is ready begins with /");
        }
        let runs = &self.runs;
        let hours = runs.from.is_some() && runs.to.is_some();
        if runs.idle < 1 || (runs.how == How::Hours) != hours {
            return no("how it runs does not say for how long, or from when to when");
        }
        None
    }

    pub async fn send(&self, job: &Job, request: Request<Body>) -> Result<Response<bytes::Bytes>> {
        let there = job.shared::<There>()?;
        let lease = there.lease(self.name).await.ok_or_else(given_back)?;
        let done = lease.send(request, MOST).await.ok_or_else(given_back)?;
        let done = done.map_err(|no| match no {
            No::Refused(said) => Failed::Refused(anyhow::anyhow!(said)),
            No::NotDone(said) => Failed::NotDone(anyhow::anyhow!(said)),
            No::Unknown(said) => Failed::Unknown(anyhow::anyhow!(said)),
        });
        outcome(self.name, Twice::Harmless, done)
    }

    pub async fn post<I: Serialize + Sync, O: DeserializeOwned>(
        &self,
        job: &Job,
        path: &str,
        input: &I,
    ) -> Result<O> {
        let request = Request::post(path)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(input)?))
            .map_err(|error| anyhow::anyhow!("{path}: {error}"))?;
        let answer = self.send(job, request).await?;
        Ok(serde_json::from_slice(answer.body())?)
    }
}

const MOST: usize = 64 << 20;

#[derive(Default)]
pub(crate) struct There {
    all: Mutex<BTreeMap<&'static str, Vec<Arc<child::One>>>>,
    altered: Arc<Notify>,
}

impl There {
    fn all(&self) -> std::sync::MutexGuard<'_, BTreeMap<&'static str, Vec<Arc<child::One>>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn lease(&self, name: &str) -> Option<child::Lease> {
        loop {
            let altered = self.altered.notified();
            tokio::pin!(altered);
            altered.as_mut().enable();
            {
                let all = self.all();
                let mut ready: Vec<_> = all.get(name)?.iter().collect();
                ready.retain(|one| one.state() == child::State::Ready);
                ready.sort_by_key(|one| one.in_hand());
                if ready.is_empty() {
                    return None;
                }
                if let Some(lease) = ready.into_iter().find_map(|one| one.lease()) {
                    return Some(lease);
                }
            }
            altered.await;
        }
    }
}
