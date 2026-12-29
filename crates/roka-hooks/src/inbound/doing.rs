//! What was kept is done, and where that stops its module is told.

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Action, Caller, CallersOf, Id, Reader, Record, Refusal, Result, Tx, Way};
use roka_tasks::{Enqueue as _, Job, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{Received, Sources, Stopped, opened};
use crate::STUCK;

/// Does what came, as the source's account; where that is shut nothing is done in its name, and what came waits for a person.
#[derive(Serialize, Deserialize)]
pub(crate) struct Taking {
    pub(super) received: Uuid,
}

#[derive(Record)]
struct Kept {
    source: String,
    their_id: String,
    body: Option<Vec<u8>>,
    sealed: Option<Vec<u8>>,
    kept: Value,
    at: Timestamp,
    state: String,
    account_id: Option<Id<Account>>,
}

/// It is the same it stopped for, and whoever is told of it was told, so long ago.
const TOLD: SignedDuration = SignedDuration::from_hours(24);

impl Task for Taking {
    const NAME: &'static str = "hooks.take";

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context().clone();
        let id = self.received;
        let kept: Option<Kept> = Reader::begin(&cx, Caller::system("hooks"), Action::new(Self::NAME))
            .await?
            .maybe(
                "SELECT r.source, r.their_id, r.body, r.sealed, r.kept, r.at, r.state, s.account_id FROM roka_hooks.received r LEFT JOIN roka_hooks.source s ON s.name = r.source WHERE r.id = $1",
                &[&id],
            )
            .await?;
        let Some(kept) = kept.filter(|k| k.state != "done") else {
            return Ok(());
        };
        let sources: Arc<Sources> = cx.shared()?;
        let (Some(source), Some(account)) = (sources.get(&kept.source), kept.account_id) else {
            return Err(roka_core::refuse("source_unknown"));
        };
        let callers: Arc<CallersOf> = cx.shared()?;
        let caller = callers.0.caller(&cx, account).await?;
        let caller = Caller {
            way: Way::Program,
            // Not what it has by standing in for another, no more than a key does.
            held: caller.held.clone().by_himself(),
            ..caller
        };
        let received = Received {
            body: opened(&cx, id, kept.body, kept.sealed)?.into(),
            source: kept.source.clone(),
            id: kept.their_id,
            kept: serde_json::from_value(kept.kept)?,
            at: kept.at,
        };
        let take = source.taker(&received.body).map(|t| t.take.clone());
        let action = Action::new(format!("{}.inbound", kept.source));
        let work = |tx: Tx| {
            let (take, received) = (take.clone(), received.clone());
            async move {
                // Done once: whoever took it meanwhile has it.
                let state: String = tx
                    .scalar(
                        "SELECT state FROM roka_hooks.received WHERE id = $1 FOR UPDATE",
                        &[&id],
                    )
                    .await?;
                if state == "done" {
                    return Ok(());
                }
                let take = take.ok_or_else(|| roka_core::refuse("event_unknown"))?;
                take(tx.clone(), received).await?;
                tx.execute(
                    "UPDATE roka_hooks.received SET state = 'done', error = NULL, refusal = NULL WHERE id = $1",
                    &[&id],
                )
                .await?;
                Ok(())
            }
        };
        let done = if caller.shut {
            let shut = Refusal::new(403, "account_shut").into();
            cx.record_error(&caller, &action.name, true, &shut).await;
            Err(shut)
        } else {
            cx.transaction(&caller, &action, work).await
        };
        // Why it was not done, for the person who looks at what is stuck: what refused it, or the error.
        if let Err(error) = &done {
            let why: String = match error.refusal() {
                Some(no) => no.to_string(),
                None => format!("{error:#}"),
            }
            .chars()
            .take(500)
            .collect();
            let refusal = error.refusal().map(serde_json::to_value).transpose()?;
            cx.transaction(&Caller::system("hooks"), &Action::new(Self::NAME), |tx| {
                let (why, refusal) = (why.clone(), refusal.clone());
                async move {
                    tx.execute(
                        "UPDATE roka_hooks.received SET error = $2, refusal = $3 WHERE id = $1",
                        &[&id, &why, &refusal],
                    )
                    .await
                    .map(drop)
                }
            })
            .await?;
        }
        done
    }

    /// It stands among what is stuck, from where it is taken again.
    const WAITS: bool = false;

    async fn gave_up(self, tx: Tx) -> Result<()> {
        let anew: Option<Anew> = tx
            .maybe(
                "WITH was AS (SELECT id, source, body, sealed, code, coalesce(told_of = code AND told_at > $2, false) AS known FROM roka_hooks.received, LATERAL (SELECT coalesce(refusal->>'code', '') AS code) c WHERE id = $1 AND state = 'waiting'), stuck AS (UPDATE roka_hooks.received r SET state = 'stuck', told_of = was.code, told_at = CASE WHEN was.known THEN r.told_at ELSE $3 END FROM was WHERE r.id = was.id) SELECT source, body, sealed FROM was WHERE NOT known",
                &[&self.received, &(tx.now() - TOLD), &tx.now()],
            )
            .await?;
        tx.changed(STUCK);
        let sources: Arc<Sources> = tx.shared()?;
        let Some(Anew {
            source,
            body,
            sealed,
        }) = anew
        else {
            return Ok(());
        };
        let body = opened(tx.context(), self.received, body, sealed)?;
        let taker = sources.get(&source).and_then(|s| s.taker(&body));
        if taker.is_some_and(|t| t.stopped.is_some()) {
            tx.enqueue(Telling {
                received: self.received,
            })?;
        }
        Ok(())
    }
}

/// One that stopped for something its module was not told of yet.
#[derive(Record)]
struct Anew {
    source: String,
    body: Option<Vec<u8>>,
    sealed: Option<Vec<u8>>,
}

/// Tells the module whose message it is that it stopped.
#[derive(Serialize, Deserialize)]
pub(crate) struct Telling {
    received: Uuid,
}

#[derive(Record)]
struct Stuck {
    source: String,
    their_id: String,
    body: Option<Vec<u8>>,
    sealed: Option<Vec<u8>>,
    kept: Value,
    at: Timestamp,
    code: Option<String>,
}

impl Task for Telling {
    const NAME: &'static str = "hooks.tell_stopped";

    async fn run(self, job: Job) -> Result<()> {
        let id = self.received;
        job.transaction(|tx| async move {
            // Done again meanwhile, or not wanted any more: there is nothing to tell.
            let stuck: Option<Stuck> = tx
                .maybe(
                    "SELECT source, their_id, body, sealed, kept, at, refusal->>'code' AS code FROM roka_hooks.received WHERE id = $1 AND state = 'stuck' FOR SHARE",
                    &[&id],
                )
                .await?;
            let Some(stuck) = stuck else {
                return Ok(());
            };
            let sources: Arc<Sources> = tx.shared()?;
            let Some(source) = sources.get(&stuck.source) else {
                return Ok(());
            };
            let body = opened(tx.context(), id, stuck.body, stuck.sealed)?;
            let Some(told) = source.taker(&body).and_then(|t| t.stopped.clone()) else {
                return Ok(());
            };
            let about = source.said_of(&body);
            let received = Received {
                source: stuck.source,
                id: stuck.their_id,
                body: body.into(),
                kept: serde_json::from_value(stuck.kept)?,
                at: stuck.at,
            };
            told(
                tx,
                Stopped {
                    received,
                    about,
                    code: stuck.code,
                },
            )
            .await
        })
        .await
    }
}
