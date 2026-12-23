//! What was due and nobody does: said in the log and as a metric, by every instance.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use roka_core::Context;
use roka_tasks::{Late, Queue};

use crate::rounds::Rounds;

/// How often it is looked how much waits, for the metrics.
const MEASURED_EVERY: Duration = Duration::from_secs(15);

/// Looks for what nobody does.
pub(crate) struct Lates {
    pub cx: Context,
    pub queue: Arc<Queue>,
    pub rounds: Arc<Rounds>,
}

/// The same is said again in the log no sooner than after this.
const SAID_AGAIN: Duration = Duration::from_mins(10);

impl Lates {
    pub async fn all(&self) -> roka_core::Result<Vec<Late>> {
        let mut all = self.queue.measure(&self.cx).await?;
        all.extend(self.rounds.late(&self.cx).await?);
        #[cfg(feature = "streams")]
        if let Ok(streams) = self.cx.shared::<roka_streams::Streams>() {
            all.extend(streams.late(&self.cx).await?);
        }
        Ok(all)
    }

    /// Looks now and then, in every instance, for one that does it may be the one that is missing.
    pub async fn said(self) {
        let mut said = BTreeMap::<String, Instant>::new();
        // The rounds are known from here on, though no instance does any.
        if let Err(error) = self.rounds.known(&self.cx).await {
            tracing::warn!(%error, "rounds");
        }
        loop {
            match self.all().await {
                Ok(all) => {
                    said.retain(|_, at| at.elapsed() < SAID_AGAIN);
                    for one in all {
                        if said.contains_key(&one.what) {
                            continue;
                        }
                        tracing::error!(
                            what = one.what,
                            due = one.due,
                            oldest = one.oldest,
                            why = %one.why,
                            "this is not done"
                        );
                        said.insert(one.what, Instant::now());
                    }
                }
                Err(error) => tracing::warn!(%error, "what waits cannot be measured"),
            }
            tokio::time::sleep(MEASURED_EVERY).await;
        }
    }
}
