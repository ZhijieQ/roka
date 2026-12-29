//! Several addresses asked for one answer: a handler that takes [`InParts`] asks each of them for whoever asks it, through the same door
//! and by the same checks as if he had asked it himself, and knows him once for all of them.

use std::sync::{Arc, PoisonError, atomic::Ordering};

use axum::http::Method;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use roka_core::{
    Access, Action, Error, Part, Reader, Refusal, Resource, Result, Schema, SentLive, Written,
};
use serde_json::Value;
use uuid::Uuid;

use crate::{Asked, Endpoint, InParts, Problem, Server, Visit, handler::Answered, visit::Inner};

type Read = fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Written>>;

/// Rows that belong to records of a kind and are read of many of them at once ([`crate::Module::part_of_each`]).
#[derive(Clone)]
pub struct Rows {
    /// The kind they belong to.
    pub of: &'static str,
    /// What they are called where they stand with one of it.
    pub name: &'static str,
    pub schema: Value,
    read: Read,
}

#[derive(serde::Serialize)]
struct OfOne<P> {
    of: Uuid,
    rows: Vec<P>,
}

impl Rows {
    pub(crate) fn of<P: Part + serde::Serialize + Schema>(name: &'static str) -> Self {
        Self {
            of: <P::Of as Resource>::NAME,
            name,
            schema: P::schema(),
            read: |db, ids| {
                Box::pin(async move {
                    let ids: Vec<_> = ids.into_iter().map(Into::into).collect();
                    let all = db.parts_of_all::<P>(&ids).await?.into_iter();
                    let all = all.map(|(of, rows)| OfOne {
                        of: of.uuid(),
                        rows,
                    });
                    Written::of(&all.collect::<Vec<_>>())
                })
            },
        }
    }
}

impl Endpoint {
    /// `/api/orders/{id}`.
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn access(&self) -> Access {
        self.action.access
    }
    /// What stands in its address and behind the question mark, as OpenAPI has it.
    pub fn parameters(&self) -> &[Value] {
        &self.described.parameters
    }
    /// What it answers, as JSON Schema; none where that is no JSON.
    pub fn answers(&self) -> Option<&Value> {
        self.answer.as_ref()
    }
    /// So many bytes are taken of what is sent to it.
    pub fn most_sent(&self) -> usize {
        self.options.body_limit
    }
    /// The kind of record it lists, all of them that he sees.
    pub fn lists(&self) -> Option<&'static str> {
        self.lists
    }
    /// Whether its answer can stand in another: not where he has to show anew that it is he, or is asked as somebody else than all
    /// the rest, and not what is shown once.
    pub fn may_be_a_part(&self) -> bool {
        self.may_stand_beside() && !self.options.as_himself
    }
    /// Whether it can be answered beside others for one who asks for just these: also what is asked as who he is himself, and then not
    /// while he sits in the seat of another (`not_a_part`).
    pub fn may_stand_beside(&self) -> bool {
        let apart = self.options.confirmed || self.options.shown_once;
        self.method == Method::GET && self.answer.is_some() && !self.described.streamed && !apart
    }
}

impl Server {
    /// The rows that are read of many records at once.
    pub fn rows(&self) -> &[Rows] {
        &self.rows
    }
}

impl InParts {
    pub fn server(&self) -> Result<Arc<Server>> {
        let server = self.0.server();
        server.ok_or_else(|| Refusal::new(503, "not_ready").into())
    }

    /// Counts so many requests more as his ([`Problem`] 429 where that is too many): one that asks for ten is no way past what he may
    /// ask. What is sent live by itself is no request of his.
    pub fn counts(&self, more: u32) -> Result<()> {
        if self.0.0.action.live.is_some() {
            return Ok(());
        }
        self.server()?.limits.take_more(self.0.caller(), more)
    }

    /// Whether he is let in there.
    pub async fn lets(&self, at: &Endpoint) -> Result<()> {
        let (server, caller) = (self.server()?, at.stands_as(self.0.caller()));
        at.door(false).lets_in(&server, &caller, at.reads()).await
    }

    /// The answer of an address, as it would be sent; empty where there is nothing to say.
    pub async fn part(&self, at: &Arc<Endpoint>, asked: &Asked) -> Result<Bytes> {
        let server = self.server()?;
        let live = self.goes_live(at)?;
        let caller = at.stands_as(self.0.caller());
        if at.options.as_himself && caller.seat.is_some() {
            return Err(Refusal::new(409, "not_a_part").into());
        }
        let (visit, incoming, _) = at
            .asked(&server, caller, asked, None, false)
            .await
            .map_err(|error| at.told(error, server.strict))?;
        let visit = self.inner(&visit, live.clone());
        let answered = at.seen(visit, incoming).await;
        let answered = answered.map_err(|error| at.told(error, server.strict))?;
        self.hangs_on(answered, live.as_deref())
    }

    /// The rows of each of these, `[{"of": "…", "rows": […]}]`, for whoever is let in where such records are listed (`at`); one he does
    /// not see is not among them.
    pub async fn rows(&self, at: &Arc<Endpoint>, rows: &Rows, ids: Vec<Uuid>) -> Result<Bytes> {
        let server = self.server()?;
        let live = self.goes_live(at)?;
        let caller = at.stands_as(self.0.caller());
        at.door(false).lets_in(&server, &caller, true).await?;
        let of = Visit::new(None, server.cx.clone(), caller, at.action.clone());
        let visit = self.inner(&of, live.clone());
        let work = async {
            let reader = visit.reader().await?;
            let written = (rows.read)(reader.clone(), ids).await?;
            reader.check_weighed()?;
            let answer = Bytes::from(reader.labelled(written).await?);
            Ok((answer, reader.hangs_on()))
        };
        let (answer, watched) = match work.await {
            Ok(done) => done,
            Err(error) => {
                let (caller, name) = (visit.caller(), visit.action());
                server.cx.record_error(caller, name, false, &error).await;
                return Err(error);
            }
        };
        match watched {
            Ok(topics) => self.watch(topics),
            Err(error) if live.is_some() => return Err(error),
            Err(_) => {}
        }
        self.holds(live.as_deref());
        Ok(answer)
    }

    /// What went wrong with one of them, as its own answer would say it.
    pub fn problem(&self, error: Error) -> Value {
        let said = Problem(error).said(self.0.is_strict());
        serde_json::from_slice(&said).unwrap_or_default()
    }

    /// What this part knows of being sent live, where the whole is: by itself, for what one keeps from one time to the next is not
    /// another's.
    fn goes_live(&self, at: &Endpoint) -> Result<Option<Arc<SentLive>>> {
        if self.0.0.action.live.is_none() {
            return Ok(None);
        }
        if at.works_by_itself() {
            return Err(Refusal::new(422, "not_sent_live").into());
        }
        Ok(Some(Arc::default()))
    }

    /// The same as a part of this request: it takes no longer, and has its place.
    fn inner(&self, visit: &Visit, live: Option<Arc<SentLive>>) -> Visit {
        let Inner {
            cx, caller, action, ..
        } = &*visit.0;
        let coming = self.0.0.coming.upgrade();
        let action = Action {
            live,
            ..action.clone()
        };
        Visit::new(coming.as_ref(), cx.clone(), caller.clone(), action)
    }

    fn hangs_on(&self, answered: Answered, live: Option<&SentLive>) -> Result<Bytes> {
        match answered.watched {
            Ok(topics) => self.watch(topics),
            Err(error) if live.is_some() => return Err(error),
            Err(_) => {}
        }
        self.holds(live);
        Ok(answered.reply.body)
    }

    /// The whole is good no longer than a part of it.
    fn holds(&self, part: Option<&SentLive>) {
        let (Some(part), Some(whole)) = (part, &self.0.0.action.live) else {
            return;
        };
        if part.not_all.load(Ordering::Relaxed) {
            whole.not_all.store(true, Ordering::Relaxed);
        }
        let until = *part.until.lock().unwrap_or_else(PoisonError::into_inner);
        let mut whole = whole.until.lock().unwrap_or_else(PoisonError::into_inner);
        *whole = whole.into_iter().chain(until).min();
    }
}
