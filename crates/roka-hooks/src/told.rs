use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use roka_core::{Context, Result, Said, Topic};
use tokio::{
    sync::{
        Notify,
        broadcast::{Receiver, error::RecvError},
    },
    time::{Instant, sleep},
};

pub(crate) const TOLD: &str = "hooks.told";

const WAITED_FOR: Duration = Duration::from_mins(15);
const SOON: Duration = Duration::from_millis(100);
const LATE: Duration = Duration::from_secs(1);

pub(crate) fn told(kind: &str) -> Topic {
    Topic::new(format!("{TOLD}/{kind}"))
}

/// The kinds somebody listens to at this instance, each with when that was said last.
#[derive(Default)]
pub struct Told {
    waited: Mutex<HashMap<String, Instant>>,
    new: Notify,
}

struct Looked {
    up_to: u64,
    held: bool,
}

impl Told {
    pub(crate) fn waits(&self, kinds: &[String]) {
        let mut waited = self.waited.lock().unwrap_or_else(PoisonError::into_inner);
        let mut new = false;
        for kind in kinds {
            new |= waited.insert(kind.clone(), Instant::now()).is_none();
        }
        drop(waited);
        if new {
            self.new.notify_one();
        }
    }

    fn kinds(&self) -> Vec<String> {
        let mut waited = self.waited.lock().unwrap_or_else(PoisonError::into_inner);
        waited.retain(|_, since| since.elapsed() < WAITED_FOR);
        waited.keys().cloned().collect()
    }

    /// Looks when something somebody listens to has changed, and while something is held back again and again, for as long as the
    /// program runs.
    pub async fn run(&self, cx: &Context) {
        let mut heard = cx.events.listen();
        let (mut before, mut rest): (Option<Looked>, _) = (None, SOON);
        loop {
            if before.as_ref().is_some_and(|before| before.held) {
                sleep(rest).await;
            } else {
                tokio::select! {
                    () = self.new.notified() => {}
                    () = self.concerned(&mut heard) => {}
                }
            }
            heard = heard.resubscribe();
            let kinds = self.kinds();
            if kinds.is_empty() {
                before = None;
                continue;
            }
            match look(cx, before.as_ref(), &kinds).await {
                Ok(now) => {
                    let moved = before.is_none_or(|before| before.up_to != now.up_to);
                    rest = if moved { SOON } else { LATE.min(rest * 2) };
                    before = Some(now);
                }
                Err(error) => {
                    tracing::warn!(%error, "how far what has changed can be told is not known; again in a second");
                    sleep(LATE).await;
                    self.new.notify_one();
                    if let Some(before) = &mut before {
                        before.held = false;
                    }
                }
            }
        }
    }

    async fn concerned(&self, heard: &mut Receiver<Said>) {
        loop {
            match heard.recv().await {
                Ok(Said::Changed(topics)) => {
                    let waited = self.waited.lock().unwrap_or_else(PoisonError::into_inner);
                    let kind = |topic: &Topic| topic.as_str().split('/').next().map(str::to_owned);
                    if (topics.iter().filter_map(kind)).any(|kind| waited.contains_key(&kind)) {
                        return;
                    }
                }
                Ok(Said::Anything) | Err(RecvError::Lagged(_)) => return,
                Err(RecvError::Closed) => std::future::pending().await,
            }
        }
    }
}

async fn look(cx: &Context, before: Option<&Looked>, kinds: &[String]) -> Result<Looked> {
    let db = cx.write.get().await?;
    let row = db
        .query_one("SELECT roka_hooks.horizon()::text", &[])
        .await?;
    let up_to: String = row.try_get(0)?;
    let now: u64 = up_to.parse()?;
    if let Some(before) = before.filter(|before| before.held && before.up_to == now) {
        return Ok(Looked { ..*before });
    }
    let from = before.map(|before| before.up_to.to_string());
    let sql = "SELECT ARRAY (SELECT DISTINCT kind FROM roka.audit
           WHERE op IS NOT NULL AND xid >= $1::text::xid8 AND xid < $2::text::xid8),
         EXISTS (SELECT FROM roka.audit WHERE op IS NOT NULL AND xid >= $2::text::xid8 AND kind = ANY ($3))";
    let row = db.query_one(sql, &[&from, &up_to, &kinds]).await?;
    let (passed, held): (Vec<String>, bool) = (row.try_get(0)?, row.try_get(1)?);
    drop(db);
    let passed = if before.is_none() { kinds } else { &passed };
    if !passed.is_empty() {
        let topics: BTreeSet<Topic> = passed.iter().map(|kind| told(kind)).collect();
        cx.events.hear(Said::Changed(Arc::new(topics)));
    }
    Ok(Looked { up_to: now, held })
}
