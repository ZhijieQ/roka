use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    panic::AssertUnwindSafe,
    sync::{
        Arc, LazyLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::extract::Query;
use futures_util::{
    FutureExt,
    future::{BoxFuture, join_all},
};
use jiff::Timestamp;
use opentelemetry::{KeyValue, global, metrics::Histogram};
use roka_core::{
    Access, Action, Error, Fault, ListQuery, Listing, Needs, Reader, Refusal, Resource, Result,
    SIGNED_IN, Schema, SentLive, Topic, Written,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};

use crate::{Module, Output, Reply, Visit, get, handler::InParts, openapi::OF_MODULES};

const MOST: usize = 50;
const LONGEST: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(30);

static TOOK: LazyLock<Histogram<f64>> = LazyLock::new(|| {
    let what = "how long a glance took, by its name and how it came out";
    global::meter("app")
        .f64_histogram("app.glances.duration")
        .with_unit("s")
        .with_description(what)
        .build()
});

type Works = dyn Fn(Reader) -> BoxFuture<'static, Result<Value>> + Send + Sync;

/// A number or a few rows of a module, by a name that says whose they are: `Glance::count("orders.waiting", VIEW, listing(),
/// "view=waiting")`. [`Module::glance`] takes it, and `GET /api/glances?names=orders.waiting,…` answers with those asked for.
pub struct Glance {
    name: &'static str,
    access: Access,
    schema: Value,
    needs: Vec<(&'static str, Needs)>,
    works: Box<Works>,
}

#[derive(Serialize)]
struct Counted {
    total: i64,
    total_is_capped: bool,
}
impl Schema for Counted {
    fn schema() -> Value {
        json!({"type": "object", "required": ["total", "total_is_capped"], "additionalProperties": false, "properties": {
            "total": {"type": "integer", "description": "Counted no further than 10000."},
            "total_is_capped": bool::schema()
        }})
    }
}

#[derive(Serialize)]
struct Firsts<T> {
    data: Vec<T>,
    more: bool,
}
impl<T: Schema> Schema for Firsts<T> {
    fn schema() -> Value {
        json!({"type": "object", "required": ["data", "more"], "additionalProperties": false, "properties": {
            "data": Vec::<T>::schema(),
            "more": {"type": "boolean", "description": "Whether there are others behind them."}
        }})
    }
}

impl Glance {
    /// Worked out in a way of its own, for what is neither the number of a list nor its first: a sum, something of several kinds. It reads as
    /// the caller, as any route does, says over what its permission is held, and has a transaction for itself. What it hangs on by SQL of
    /// its own it says with [`Reader::watch`].
    pub fn new<T, F, Fut>(name: &'static str, access: impl Into<Access>, works: F) -> Self
    where
        T: Serialize + Schema,
        F: Fn(Reader) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        let part = |part: &str| !part.is_empty() && part.chars().all(plain);
        assert!(
            name.contains('.') && name.split('.').all(part),
            "a glance is called {name:?}: small letters, digits and _, with whose it is before a point, as orders.waiting"
        );
        Self {
            name,
            access: access.into(),
            schema: T::schema(),
            needs: Vec::new(),
            works: Box::new(move |db| {
                let work = works(db.clone());
                Box::pin(async move {
                    let written = Written::of(&work.await?)?;
                    Ok(serde_json::from_slice(&db.labelled(written).await?)?)
                })
            }),
        }
    }

    /// How many the caller sees of a list, asked as the list is: `"view=waiting&store_id=…"`. He who goes on to the list finds as many.
    pub fn count<T: Resource>(
        name: &'static str,
        access: impl Into<Access>,
        listing: Listing<T>,
        asked: &str,
    ) -> Self {
        Self::of_list(name, access, listing, asked, |db, list| async move {
            let (total, total_is_capped) = db.count_of_list(&list.0, &list.1).await?;
            Ok(Counted {
                total,
                total_is_capped,
            })
        })
    }

    /// The first of a list as the caller sees it, so many (200 at most), in the order of the view or the `sort` it is asked with.
    pub fn first<T: Resource + Schema>(
        name: &'static str,
        access: impl Into<Access>,
        listing: Listing<T>,
        asked: &str,
        most: u8,
    ) -> Self {
        assert!(
            (1..=200).contains(&most),
            "the glance {name} is of 1 to 200 rows"
        );
        Self::of_list(name, access, listing, asked, move |db, list| async move {
            let (data, more) = db.first_of_list(&list.0, &list.1, most).await?;
            Ok(Firsts { data, more })
        })
    }

    /// What it needs an index for, by table.
    pub fn needs(&self) -> &[(&'static str, Needs)] {
        &self.needs
    }
    pub fn name(&self) -> &'static str {
        self.name
    }
    pub fn access(&self) -> Access {
        self.access
    }
}

#[derive(Deserialize)]
struct Asked {
    names: String,
}
impl Schema for Asked {
    fn schema() -> Value {
        json!({"type": "object", "required": ["names"], "additionalProperties": false, "properties": {"names": {"type": "string"}}})
    }
}

struct Glances {
    all: BTreeMap<&'static str, (Glance, Semaphore)>,
    places: Semaphore,
}

struct Came {
    said: Value,
    watched: BTreeSet<Topic>,
    until: Option<Timestamp>,
    again: Option<Instant>,
}

impl Came {
    fn value(value: Value) -> Self {
        Self {
            said: json!({"value": value, "code": null}),
            watched: BTreeSet::new(),
            until: None,
            again: None,
        }
    }
    fn code(code: &str) -> Self {
        Self {
            said: json!({"value": null, "code": code}),
            watched: BTreeSet::new(),
            until: None,
            again: None,
        }
    }
    fn again(self) -> Self {
        Self {
            again: Some(Instant::now() + AGAIN),
            ..self
        }
    }
}

impl Glances {
    async fn answer(&self, visit: Visit, asked: Asked) -> Result<Glanced> {
        let names: BTreeSet<&str> = asked.names.split(',').filter(|n| !n.is_empty()).collect();
        if names.is_empty() || names.len() > MOST {
            return Err(Refusal {
                faults: vec![Fault::new("names", "invalid")],
                ..Refusal::new(400, "query_invalid")
            }
            .into());
        }
        let between = visit.0.between.as_ref();
        let before = between.and_then(|between| between.before::<BTreeMap<String, Came>>());
        let (mut all, changed) = before.unwrap_or_default();
        all.retain(|_, came| {
            !changed.iter().any(|said| said.is_about(&came.watched))
                && came.until.is_none_or(|until| visit.context().now() < until)
                && came.again.is_none_or(|again| Instant::now() < again)
        });
        let within = visit.context().within_for(visit.caller()).await?;
        let closed = |name: &str| {
            let module = name.split('.').next().unwrap_or_default();
            within.lets(module, true).is_err()
        };
        all.retain(|name, _| !closed(name));
        let ends = Instant::now() + LONGEST;
        let missing = names
            .iter()
            .filter(|name| !all.contains_key(**name))
            .map(|name| {
                let visit = &visit;
                let closed = closed(name);
                async move {
                    let came = match closed {
                        true => Came::code("not_allowed"),
                        false => self.one(name, visit, ends).await,
                    };
                    ((*name).to_owned(), came)
                }
            });
        let new = visit.aside(join_all(missing)).await;
        all.extend(new);
        for came in all.values() {
            visit.watch(came.watched.iter().cloned());
        }
        let said = all
            .iter()
            .map(|(name, came)| (name.clone(), came.said.clone()));
        let said: Map<_, _> = said.collect();
        if let Some(between) = between {
            let again = all.values().filter_map(|came| came.again).min();
            let again = again.map(|again| again.saturating_duration_since(Instant::now()));
            let until = all.values().filter_map(|came| came.until).min();
            between.keeps(all, again, until);
        }
        Ok(Glanced(json!({ "glances": said })))
    }

    async fn one(&self, name: &str, visit: &Visit, ends: Instant) -> Came {
        let Some((glance, its)) = self.all.get(name) else {
            return Came::code("unknown");
        };
        let begun = Instant::now();
        let working = AtomicBool::new(false);
        let work = async {
            let _its = its.acquire().await?;
            let _place = self.places.acquire().await?;
            working.store(true, Ordering::Relaxed);
            Ok(glance.works_for(visit).await)
        };
        let (came, how) = if !glance.is_for(visit) {
            (Came::code("not_allowed"), "not_allowed")
        } else {
            match timeout_at(ends, AssertUnwindSafe(work).catch_unwind()).await {
                Err(_) => {
                    let working = working.load(Ordering::Relaxed);
                    tracing::warn!(
                        glance = name,
                        working,
                        "a glance took too long, or waited so long for a place among the others"
                    );
                    (Came::code("took_too_long").again(), "took_too_long")
                }
                Ok(Err(panic)) => {
                    let said = crate::around::said_by(&*panic);
                    tracing::error!(glance = name, error = said, "a glance panicked");
                    (Came::code("failed").again(), "failed")
                }
                Ok(Ok(Err(closed))) => {
                    let closed: tokio::sync::AcquireError = closed;
                    tracing::error!(glance = name, error = %closed, "a glance came to nothing");
                    (Came::code("failed").again(), "failed")
                }
                Ok(Ok(Ok((Ok(value), watched, until)))) => {
                    let came = Came::value(value);
                    let came = Came {
                        watched,
                        until,
                        ..came
                    };
                    (came, "done")
                }
                Ok(Ok(Ok((Err(error), watched, _)))) => {
                    let code = told(&error);
                    let mut came = Came::code(code);
                    if code != "not_allowed" {
                        came = came.again();
                        tracing::error!(glance = name, %error, "a glance came to nothing");
                    }
                    (Came { watched, ..came }, code)
                }
            }
        };
        let took = begun.elapsed().as_secs_f64();
        let which = KeyValue::new("glance", glance.name);
        TOOK.record(took, &[which, KeyValue::new("outcome", how)]);
        came
    }
}

fn told(error: &Error) -> &'static str {
    match error.refusal() {
        Some(no) if [401, 403, 404].contains(&no.status) => "not_allowed",
        Some(no) if no.status == 503 => "took_too_long",
        Some(_) => "failed",
        None if error.is_database_away() || error.is_held_up() => "took_too_long",
        None => "failed",
    }
}

impl Glance {
    fn of_list<T: Resource, V: Serialize + Schema, Fut>(
        name: &'static str,
        access: impl Into<Access>,
        listing: Listing<T>,
        asked: &str,
        reads: impl Fn(Reader, Arc<(Listing<T>, ListQuery)>) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<V>> + Send + 'static,
    {
        let asked = ListQuery(crate::endpoint::query(Some(asked)));
        let fits = listing.fits(&asked);
        assert!(
            fits.is_ok(),
            "the glance {name} asks the list of {} for what it does not give: {}",
            T::NAME,
            fits.err().map(|no| no.to_string()).unwrap_or_default()
        );
        let needs = listing.needs();
        let list = Arc::new((listing, asked));
        Self {
            needs,
            ..Self::new(name, access, move |db| reads(db, list.clone()))
        }
    }

    fn is_for(&self, visit: &Visit) -> bool {
        match self.access {
            Access::Public | Access::SignedIn => true,
            Access::Needs(permission) => visit.caller().has(permission),
        }
    }

    async fn works_for(
        &self,
        visit: &Visit,
    ) -> (Result<Value>, BTreeSet<Topic>, Option<Timestamp>) {
        let live = visit.0.between.is_some().then(Arc::<SentLive>::default);
        let action = Action {
            access: self.access,
            live: live.clone(),
            ..Action::new(self.name)
        };
        let begun = Reader::begin(visit.context(), visit.caller().clone(), action).await;
        let reader = match begun {
            Ok(reader) => reader,
            Err(error) => return (Err(error), BTreeSet::new(), None),
        };
        let value = (self.works)(reader.clone()).await;
        let value = value.and_then(|value| reader.check_weighed().map(|()| value));
        let until =
            live.and_then(|live| *live.until.lock().unwrap_or_else(PoisonError::into_inner));
        match reader.hangs_on() {
            Ok(watched) => (value, watched, until),
            Err(error) => (value.and(Err(error)), reader.watched(), until),
        }
    }
}

struct Glanced(Value);

impl Output for Glanced {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        Some(json!({"type": "object"}))
    }
    fn reply(self) -> Result<Reply> {
        Reply::json(200, &self.0)
    }
}

/// The module with the route that answers with these, in a system that may have so many connections to the database.
pub fn glances(all: Vec<Glance>, connections: usize) -> Module {
    let places = (connections / 3).max(1);
    let codes = ["not_allowed", "took_too_long", "failed", "unknown"];
    let codes = json!({"anyOf": [{"type": "string", "enum": codes}, {"type": "null"}], "description":
        "Why there is no value: it is not for him; it did not come in time, and may the next time; the program failed at it; there is no such."});
    let each = all.iter().map(|one| {
        let value = json!({"anyOf": [one.schema, {"type": "null"}]});
        let one_of = json!({"type": "object", "required": ["value", "code"], "additionalProperties": false, "properties": {"value": value, "code": codes}});
        (one.name.to_owned(), one_of)
    });
    let each: Map<_, _> = each.collect();
    let answer = json!({"type": "object", "required": ["glances"], "additionalProperties": false, "properties": {
        "glances": {"type": "object", "description": "Those that were asked for, each by its name.", "properties": each, (OF_MODULES): true}
    }});
    let about = format!("Names of what is in the answer with commas between, {MOST} at most.");
    let its = || Semaphore::new((places / 2).max(1));
    let known = Arc::new(Glances {
        all: all
            .into_iter()
            .map(|one| (one.name, (one, its())))
            .collect(),
        places: Semaphore::new(places),
    });
    let handler = move |InParts(visit): InParts, Query(asked): Query<Asked>| {
        let known = known.clone();
        async move { known.answer(visit, asked).await }
    };
    let mut route = get("/api/glances", SIGNED_IN, handler).live().named("look");
    let prepare = route.prepare;
    route.prepare = Box::new(move |described| {
        let mut prepared = prepare(described)?;
        for parameter in &mut prepared.described.parameters {
            parameter["description"] = about.as_str().into();
        }
        prepared.answer = Some(answer);
        Ok(prepared)
    });
    Module::new("glances").routes([route])
}
