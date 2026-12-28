//! What is planned is asked: each address once for all the records that something is wanted of, those that do not wait for each other side
//! by side. What came is put together out of the bytes of the answers.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use bytes::{BufMut, Bytes, BytesMut};
use futures_util::future::{BoxFuture, join_all, try_join_all};
use roka_core::{Refusal, Result};
use roka_web::{Asked, Endpoint, InParts};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, SemaphorePermit};
use tracing::Instrument;
use uuid::Uuid;

use crate::{
    Limits,
    cut::{Cut, cut, cut_each},
    plan::{AT_ONCE, Chosen, Does, Plan, Takes},
};

/// What was asked for beside what an answer holds, for each picked of it.
type Fills = Vec<Fill>;

enum Fill {
    /// Nothing had to be.
    None,
    Inner(Fills),
    Came(Records),
    Failed(Value),
}

/// The records an address gave for others.
struct Records {
    json: Bytes,
    each: Vec<Cut>,
    /// Which of them is that of an id.
    by: HashMap<Uuid, usize>,
    fills: Fills,
}

pub struct Asking<'a> {
    parts: &'a InParts,
    limits: &'a Limits,
    /// Whether he is told what there is to ask for.
    told: Result<()>,
    places: Semaphore,
    asks: AtomicUsize,
    rows: AtomicUsize,
}

impl<'a> Asking<'a> {
    pub fn new(parts: &'a InParts, limits: &'a Limits, told: Result<()>) -> Self {
        Self {
            parts,
            limits,
            told,
            places: Semaphore::new(limits.together.max(1)),
            asks: AtomicUsize::new(0),
            rows: AtomicUsize::new(0),
        }
    }

    /// The whole answer, `{"data": {…}, "errors": […]}`.
    pub async fn answer(&self, plan: &Plan) -> Bytes {
        let came = join_all(plan.roots.iter().map(|root| self.root(&root.does))).await;
        let long = came
            .iter()
            .flatten()
            .map(|(json, ..)| json.len())
            .sum::<usize>();
        let mut writing = Writing {
            out: BytesMut::with_capacity(long + 256),
            path: Vec::new(),
            errors: Vec::new(),
        };
        writing.out.put_slice(b"{\"data\":{");
        for (nth, (root, came)) in plan.roots.iter().zip(&came).enumerate() {
            if nth > 0 {
                writing.out.put_u8(b',');
            }
            writing.out.put_u8(b'"');
            writing.out.put_slice(root.key.as_bytes());
            writing.out.put_slice(b"\":");
            writing.path.push(At::Key(&root.key));
            match (came, &root.does) {
                (Err(problem), _) => writing.fails(problem),
                (Ok((json, cut, fills)), Does::Asks { inner, .. }) => {
                    writing.value(json, cut, inner.as_ref(), fills);
                }
                (Ok((json, ..)), Does::Known(_) | Does::Tells(_)) => writing.out.put_slice(json),
            }
            writing.path.pop();
        }
        writing.out.put_u8(b'}');
        if !writing.errors.is_empty() {
            writing.out.put_slice(b",\"errors\":");
            let errors = Value::Array(writing.errors).to_string();
            writing.out.put_slice(errors.as_bytes());
        }
        writing.out.put_u8(b'}');
        writing.out.freeze()
    }

    async fn root(&self, does: &Does) -> Result<(Bytes, Cut, Fills), Value> {
        let whole = |value: &Value| (value.to_string().into(), Cut::Nothing, Vec::new());
        let (at, asked, inner) = match does {
            Does::Known(value) => return Ok(whole(value)),
            Does::Tells(value) => {
                return match self.told.as_ref().map_err(|error| error.refusal().cloned()) {
                    Ok(()) => Ok(whole(value)),
                    Err(no) => {
                        let no = no.unwrap_or_else(|| Refusal::new(503, "not_ready"));
                        Err(self.parts.problem(no.into()))
                    }
                };
            }
            Does::Asks { at, asked, inner } => (at, asked, inner.as_ref()),
        };
        let json = self.part(at, asked).await;
        let json = json.map_err(|error| self.parts.problem(error))?;
        if json.is_empty() {
            return Ok((json, Cut::Nothing, Vec::new()));
        }
        let cut = cut(&json, inner).map_err(|broken| self.parts.problem(broken.into()))?;
        let fills = match inner {
            Some(inner) if inner.goes_on => self.fills(&json, inner, objects([&cut])).await,
            _ => Vec::new(),
        };
        Ok((json, cut, fills))
    }

    /// Asks for what is wanted beside these objects, and for what is wanted beside that.
    fn fills<'s>(
        &'s self,
        json: &'s [u8],
        chosen: &'s Chosen,
        of: Vec<&'s [Cut]>,
    ) -> BoxFuture<'s, Fills> {
        let picks = chosen.picks.iter().enumerate();
        let each: Vec<_> = picks
            .map(|(nth, pick)| {
                let there: Vec<&Cut> = of.iter().filter_map(|object| object.get(nth)).collect();
                self.fill(json, &pick.takes, there)
            })
            .collect();
        Box::pin(join_all(each))
    }

    async fn fill<'s>(&'s self, json: &'s [u8], takes: &'s Takes, there: Vec<&'s Cut>) -> Fill {
        let inner = match takes {
            Takes::Known(_) | Takes::Id | Takes::Field(None) => return Fill::None,
            Takes::Field(Some(inner)) if !inner.goes_on => return Fill::None,
            Takes::Field(Some(inner)) => {
                return Fill::Inner(self.fills(json, inner, objects(there)).await);
            }
            Takes::One { inner, .. } | Takes::Many { inner, .. } | Takes::Rows { inner, .. } => {
                inner
            }
        };
        let mut ids: Vec<Uuid> = there.iter().filter_map(|cut| id(json, cut)).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Fill::None;
        }
        match self.records(takes, inner, &ids).await {
            Ok(records) => Fill::Came(records),
            Err(error) => Fill::Failed(self.parts.problem(error)),
        }
    }

    /// The records of these ids, in as many parts as an address gives them in.
    async fn records(&self, takes: &Takes, inner: &Chosen, ids: &[Uuid]) -> Result<Records> {
        let (at_once, each, within) = match takes {
            Takes::Many { each, .. } => (AT_ONCE / each, *each, Some("groups")),
            Takes::Rows { .. } => (AT_ONCE, 1, None),
            Takes::One { .. } | Takes::Known(_) | Takes::Id | Takes::Field(_) => {
                (AT_ONCE, 1, Some("data"))
            }
        };
        let rows = ids.len() * each;
        let rows = self.rows.fetch_add(rows, Ordering::Relaxed) + rows;
        keeps_to("rows", rows, self.limits.rows)?;
        let came = ids.chunks(at_once).map(|ids| self.some(takes, ids));
        let (json, begins) = one_after_the_other(try_join_all(came).await?);
        let mut each = Vec::with_capacity(ids.len());
        for at in begins {
            each.append(&mut cut_each(&json, at, within, inner)?);
        }
        let by = each.iter().enumerate().filter_map(|(nth, one)| match one {
            Cut::Object(picks) => Some((id(&json, picks.last()?)?, nth)),
            Cut::Nothing | Cut::Is(_) | Cut::List(_) => None,
        });
        let by = by.collect();
        let fills = match inner.goes_on {
            true => self.fills(&json, inner, objects(&each)).await,
            false => Vec::new(),
        };
        Ok(Records {
            json,
            each,
            by,
            fills,
        })
    }

    /// The answer about so many as an address takes at once.
    async fn some(&self, takes: &Takes, ids: &[Uuid]) -> Result<Bytes> {
        let named: Vec<_> = ids.iter().map(Uuid::to_string).collect();
        let named = Value::from(named.join(","));
        match takes {
            Takes::One { list, .. } => {
                let mut asked = Asked::default();
                asked.query.insert("id".to_owned(), named);
                asked.query.insert("limit".to_owned(), ids.len().into());
                self.part(list, &asked).await
            }
            Takes::Many {
                list,
                by,
                each,
                asked,
                ..
            } => {
                let mut asked = Asked::clone(asked);
                asked.query.insert(by.clone(), named);
                asked.query.insert("group".to_owned(), by.as_str().into());
                asked.query.insert("each".to_owned(), (*each).into());
                asked.query.insert("limit".to_owned(), ids.len().into());
                self.part(list, &asked).await
            }
            Takes::Rows { rows, list, .. } => {
                let _place = self.place().await?;
                let span = tracing::info_span!("asked", otel.name = rows.name);
                let rows = self.parts.rows(list, rows, ids.to_vec());
                rows.instrument(span).await
            }
            Takes::Known(_) | Takes::Id | Takes::Field(_) => Ok(Bytes::new()),
        }
    }

    async fn part(&self, at: &Arc<Endpoint>, asked: &Asked) -> Result<Bytes> {
        let _place = self.place().await?;
        let span = tracing::info_span!("asked", otel.name = at.name());
        self.parts.part(at, asked).instrument(span).await
    }

    /// Counts one address more, and waits until it may be asked beside the others.
    async fn place(&self) -> Result<SemaphorePermit<'_>> {
        let asks = self.asks.fetch_add(1, Ordering::Relaxed) + 1;
        keeps_to("asks", asks, self.limits.asks)?;
        let place = self.places.acquire().await;
        Ok(place.map_err(anyhow::Error::from)?)
    }
}

/// How many an answer holds that is no list by pages is known only once it is there: it may make the question larger than was reckoned.
fn keeps_to(what: &'static str, is: usize, most: usize) -> Result<()> {
    if is <= most {
        return Ok(());
    }
    let mut no = Refusal::new(422, "question_too_large");
    for (name, value) in [
        ("what", json!(what)),
        ("is", is.into()),
        ("most", most.into()),
    ] {
        no.values.insert(name.to_owned(), value);
    }
    Err(no.into())
}

/// All of them in one, and where each begins.
fn one_after_the_other(mut came: Vec<Bytes>) -> (Bytes, Vec<usize>) {
    if came.len() == 1
        && let Some(one) = came.pop()
    {
        return (one, vec![0]);
    }
    let mut all = BytesMut::with_capacity(came.iter().map(Bytes::len).sum());
    let mut begins = Vec::with_capacity(came.len());
    for one in &came {
        begins.push(all.len());
        all.put_slice(one);
    }
    (all.freeze(), begins)
}

/// The id that stands there.
fn id(json: &[u8], cut: &Cut) -> Option<Uuid> {
    let Cut::Is(span) = cut else { return None };
    let text = json.get(span.start + 1..span.end.checked_sub(1)?)?;
    Uuid::try_parse_ascii(text).ok()
}

/// The objects among these, those in lists too.
fn objects<'c>(all: impl IntoIterator<Item = &'c Cut>) -> Vec<&'c [Cut]> {
    let mut there = Vec::new();
    for one in all {
        match one {
            Cut::Object(picks) => there.push(picks.as_slice()),
            Cut::List(all) => there.append(&mut objects(all)),
            Cut::Nothing | Cut::Is(_) => {}
        }
    }
    there
}

enum At<'a> {
    Key(&'a str),
    Nth(usize),
}

struct Writing<'a> {
    out: BytesMut,
    path: Vec<At<'a>>,
    errors: Vec<Value>,
}

impl<'a> Writing<'a> {
    /// Nothing stands here, and why is among the errors.
    fn fails(&mut self, problem: &Value) {
        self.out.put_slice(b"null");
        let path = self.path.iter().map(|at| match at {
            At::Key(key) => Value::from(*key),
            At::Nth(nth) => (*nth).into(),
        });
        let path: Vec<Value> = path.collect();
        let mut told = problem.clone();
        if let Some(told) = told.as_object_mut() {
            told.retain(|name, _| !["type", "title"].contains(&name.as_str()));
        }
        let message = problem.get("code").or(problem.get("title"));
        self.errors
            .push(json!({"message": message, "path": path, "extensions": told}));
    }

    fn value(&mut self, json: &[u8], cut: &Cut, chosen: Option<&'a Chosen>, fills: &[Fill]) {
        match (cut, chosen) {
            (Cut::Is(span), _) => self
                .out
                .put_slice(json.get(span.clone()).unwrap_or(b"null")),
            (Cut::List(all), _) => {
                self.out.put_u8(b'[');
                for (nth, one) in all.iter().enumerate() {
                    if nth > 0 {
                        self.out.put_u8(b',');
                    }
                    self.path.push(At::Nth(nth));
                    self.value(json, one, chosen, fills);
                    self.path.pop();
                }
                self.out.put_u8(b']');
            }
            (Cut::Object(picks), Some(chosen)) => self.object(json, picks, chosen, fills),
            (Cut::Nothing | Cut::Object(_), _) => self.out.put_slice(b"null"),
        }
    }

    fn object(&mut self, json: &[u8], picks: &[Cut], chosen: &'a Chosen, fills: &[Fill]) {
        self.out.put_u8(b'{');
        let mut first = true;
        for (nth, (cut, pick)) in picks.iter().zip(&chosen.picks).enumerate() {
            let Some(key) = &pick.key else { continue };
            if !std::mem::take(&mut first) {
                self.out.put_u8(b',');
            }
            self.out.put_slice(key.as_bytes());
            self.path.push(At::Key(key.trim_matches(['"', ':'])));
            let fill = fills.get(nth).unwrap_or(&Fill::None);
            self.pick(json, cut, &pick.takes, fill);
            self.path.pop();
        }
        self.out.put_u8(b'}');
    }

    fn pick(&mut self, json: &[u8], cut: &Cut, takes: &'a Takes, fill: &Fill) {
        let inner = match takes {
            Takes::Known(known) => return self.out.put_slice(known.as_bytes()),
            Takes::Id => return self.value(json, cut, None, &[]),
            Takes::Field(inner) => {
                let fills = match fill {
                    Fill::Inner(fills) => fills.as_slice(),
                    Fill::None | Fill::Came(_) | Fill::Failed(_) => &[],
                };
                return self.value(json, cut, inner.as_ref(), fills);
            }
            Takes::One { inner, .. } | Takes::Many { inner, .. } | Takes::Rows { inner, .. } => {
                inner
            }
        };
        let Some(id) = id(json, cut) else {
            return self.out.put_slice(b"null");
        };
        let records = match fill {
            Fill::Failed(problem) => return self.fails(problem),
            Fill::None | Fill::Inner(_) => return self.out.put_slice(b"null"),
            Fill::Came(records) => records,
        };
        let one = records.by.get(&id).and_then(|nth| records.each.get(*nth));
        match (one, takes) {
            (Some(Cut::Object(picks)), Takes::Rows { .. }) => {
                if let (Some(rows), Some(pick)) = (picks.first(), inner.picks.first()) {
                    let fill = records.fills.first().unwrap_or(&Fill::None);
                    self.pick(&records.json, rows, &pick.takes, fill);
                }
            }
            (Some(one), _) => self.value(&records.json, one, Some(inner), &records.fills),
            (None, Takes::Many { .. }) => self.none_of(inner),
            (None, _) => self.out.put_slice(b"null"),
        }
    }

    /// Of a record that nothing names there is no group.
    fn none_of(&mut self, chosen: &Chosen) {
        self.out.put_u8(b'{');
        let mut before = "";
        for pick in &chosen.picks {
            let Some(key) = &pick.key else { continue };
            let is = match (&pick.takes, pick.name.as_str()) {
                (Takes::Known(known), _) => known.as_str(),
                (_, "data") => "[]",
                (_, "total") => "0",
                (_, "total_is_capped") => "false",
                _ => "null",
            };
            for part in [before, key, is] {
                self.out.put_slice(part.as_bytes());
            }
            before = ",";
        }
        self.out.put_u8(b'}');
    }
}
