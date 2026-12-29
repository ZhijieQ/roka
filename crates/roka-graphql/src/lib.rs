//! The addresses of a system that read, asked in GraphQL: several of them at once, of each answer only what is wanted, and from a record on
//! to those it names and those that name it. What there is to ask for is worked out of the routes and the kinds of records; each part of a
//! question is asked of its address, through the same door and by the same rules as anybody asks it.
//!
//! The language is read and answered here, not by a library: those there are want each type written in Rust and give values one by one,
//! and here the types are known only once the program starts, and an answer is there as JSON already, out of which it is cut.

extern crate roka_core as roka;

mod answer;
mod cut;
mod plan;
mod question;
mod schema;
mod told;
mod wrong;

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use roka_core::{Access, Context, Refusal, Result};
use roka_web::{InParts, Json, Module, Output, PUBLIC, Query, Reply, Server, ask, get};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use answer::Asking;
use plan::Plan;
use schema::Schema;
use wrong::Wrong;

const AT: &str = "/api/graphql";
const TOLD_AT: &str = "/api/graphql/schema";

/// How large a question may be. What goes beyond it is refused before anything is asked.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How deep the fields stand one within the other.
    pub depth: usize,
    /// How many fields it has, those of a fragment as often as it is used.
    pub fields: usize,
    /// How many addresses are asked for it: each field of the question itself is one, and each way from records to others one for every
    /// 200 of them.
    pub asks: usize,
    /// How many records it comes to, reckoned by what each list is asked for.
    pub rows: usize,
    /// How many of its addresses are asked at the same time, each on a connection of its own.
    pub together: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 12,
            fields: 500,
            asks: 30,
            rows: 10_000,
            together: 4,
        }
    }
}

/// A question the system knows by a name: it is asked as `?id=desktop`, and one that does not fit what there is keeps the program from
/// starting.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub id: &'static str,
    pub question: &'static str,
}

/// What a page begins with, by a name (`?id=desktop`): these addresses are answered at once, each whole. `data` has each by what stands
/// here, `/api/changes?kinds=person` too. One that cannot be a part of a question keeps the program from starting.
#[derive(Clone, Copy, Debug)]
pub struct Whole {
    pub id: &'static str,
    pub addresses: &'static [&'static str],
}

/// How a system lets itself be asked.
#[derive(Clone, Debug, Default)]
pub struct Graphql {
    limits: Limits,
    known: &'static [Known],
    whole: &'static [Whole],
    only_known: bool,
}

impl Graphql {
    pub fn new() -> Self {
        Self::default()
    }
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
    /// Questions that are asked by their name.
    #[must_use]
    pub fn known(mut self, known: &'static [Known]) -> Self {
        self.known = known;
        self
    }
    /// Addresses that are asked at once by a name.
    #[must_use]
    pub fn whole(mut self, whole: &'static [Whole]) -> Self {
        self.whole = whole;
        self
    }
    /// No other question is answered than those.
    #[must_use]
    pub fn only_known(mut self) -> Self {
        self.only_known = true;
        self
    }
}

/// What answers the questions of a system.
pub struct Answers {
    how: Graphql,
    schema: OnceLock<Schema>,
    whole: OnceLock<HashMap<&'static str, Plan>>,
}

/// What is asked, as clients of GraphQL send it.
#[derive(Deserialize, roka_core::Schema)]
#[serde(rename_all = "camelCase")]
struct Question {
    query: Option<String>,
    /// The name of one the system knows, instead of the question itself.
    id: Option<String>,
    /// Which of its operations is meant, where it has several.
    operation_name: Option<String>,
    variables: Option<Value>,
    /// What a client says of itself; nothing of it is used.
    #[expect(
        dead_code,
        reason = "clients send it, and what is not known is refused"
    )]
    extensions: Option<Value>,
}

/// The same in an address, where the variables are JSON as text.
#[derive(Deserialize, roka_core::Schema)]
#[serde(rename_all = "camelCase")]
struct InAddress {
    query: Option<String>,
    id: Option<String>,
    operation_name: Option<String>,
    variables: Option<String>,
}

#[derive(Serialize, roka_core::Schema)]
struct Written {
    /// The types and their fields, as GraphQL writes them down (SDL).
    schema: String,
}

/// An answer of GraphQL: it says itself what went wrong with which part.
struct Answered(Reply);

impl Output for Answered {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        Some(
            json!({"type": "object", "description": "`data` holds what was asked for, by its names; `errors` what came to nothing, each with the way to it and in `extensions` what the address said. A question that is not asked at all is answered with 400 and `errors` alone.", "properties": {
                "data": {},
                "errors": {"type": "array", "items": {}}
            }}),
        )
    }
    fn reply(self) -> Result<Reply> {
        Ok(self.0)
    }
}

/// The addresses it is asked at. `told`: who is told what there is to ask for; nobody where it is none.
pub fn module(how: Graphql, told: Option<Access>) -> (Module, Arc<Answers>) {
    let answers = Arc::new(Answers {
        how,
        schema: OnceLock::new(),
        whole: OnceLock::new(),
    });
    let (by_address, by_body, written) = (answers.clone(), answers.clone(), answers.clone());
    let mut module = Module::new("graphql").routes([
        get(
            AT,
            PUBLIC,
            move |parts: InParts, Query(it): Query<InAddress>| {
                let answers = by_address.clone();
                async move {
                    let read =
                        |text: String| serde_json::from_str(&text).unwrap_or(Value::String(text));
                    let question = Question {
                        query: it.query,
                        id: it.id,
                        operation_name: it.operation_name,
                        variables: it.variables.map(read),
                        extensions: None,
                    };
                    answers.answer(&parts, question).await
                }
            },
        )
        .named("asked_in_address")
        .for_guests()
        .live(),
        ask(
            AT,
            PUBLIC,
            move |parts: InParts, Json(question): Json<Question>| {
                let answers = by_body.clone();
                async move { answers.answer(&parts, question).await }
            },
        )
        .named("asked")
        .for_guests(),
    ]);
    if let Some(told) = told {
        module = module.routes([get(TOLD_AT, told, move |_: InParts| {
            let answers = written.clone();
            async move {
                let schema = told::written(answers.schema()?);
                Result::Ok(Json(Written { schema }))
            }
        })
        .named("told")]);
    }
    (module, answers)
}

impl Answers {
    /// Works out what there is to ask for, once all routes are there, and reads the questions the system knows: the first that does not
    /// fit is told.
    pub fn begins(&self, server: &Server, cx: &Context) -> anyhow::Result<()> {
        let schema = self.schema.get_or_init(|| Schema::of(server, cx));
        for known in self.how.known {
            let fits = question::read(known.question)
                .and_then(|questions| plan::fits(schema, &self.how.limits, &questions));
            if let Err(wrong) = fits {
                let wrong = wrong.json(known.question);
                anyhow::bail!(
                    "the question {} is not one that can be asked: {wrong}",
                    known.id
                );
            }
        }
        let mut wholes = HashMap::new();
        for Whole { id, addresses } in self.how.whole {
            let plan = plan::whole(server, &self.how.limits, addresses);
            let plan = plan.map_err(|wrong| {
                let wrong = wrong.json("");
                anyhow::anyhow!("what is asked at once as {id} cannot be: {wrong}")
            })?;
            let twice = self.how.known.iter().any(|known| known.id == *id);
            if wholes.insert(*id, plan).is_some() || twice {
                anyhow::bail!("two questions are called {id}");
            }
        }
        self.whole.get_or_init(|| wholes);
        Ok(())
    }

    fn schema(&self) -> Result<&Schema> {
        let schema = self.schema.get();
        schema.ok_or_else(|| Refusal::new(503, "not_ready").into())
    }

    async fn answer(&self, parts: &InParts, question: Question) -> Result<Answered> {
        let schema = self.schema()?;
        let whole = self.whole.get().zip(question.id.as_deref());
        if let Some(plan) = whole.and_then(|(whole, id)| whole.get(id)) {
            return self.asked(parts, plan).await;
        }
        let text = match self.text(&question) {
            Ok(text) => text,
            Err(wrong) => return refused(&wrong, ""),
        };
        let variables = match &question.variables {
            None | Some(Value::Null) => &Map::new(),
            Some(Value::Object(variables)) => variables,
            Some(_) => return refused(&Wrong::new("variables is an object, each by its name"), ""),
        };
        let named = question.operation_name.as_deref();
        let planned = question::read(text).and_then(|questions| {
            plan::plan(schema, &self.how.limits, &questions, named, variables)
        });
        let plan = match planned {
            Ok(plan) => plan,
            Err(wrong) => return refused(&wrong, text),
        };
        self.asked(parts, &plan).await
    }

    async fn asked(&self, parts: &InParts, plan: &Plan) -> Result<Answered> {
        parts.counts(u32::try_from(plan.asks.saturating_sub(1)).unwrap_or(u32::MAX))?;
        let told = match plan.asks_what_there_is() {
            true => lets_know(parts).await,
            false => Ok(()),
        };
        let asking = Asking::new(parts, &self.how.limits, told);
        Ok(Answered(Reply::written(200, asking.answer(plan).await)))
    }

    fn text<'q>(&self, question: &'q Question) -> Result<&'q str, Wrong> {
        let known = |id: &str| self.how.known.iter().find(|known| known.id == id);
        match (&question.id, &question.query) {
            (Some(id), _) => match known(id) {
                Some(known) => Ok(known.question),
                None => Err(Wrong::with(
                    "question_unknown",
                    format!("there is no question called {id}"),
                )),
            },
            (None, _) if self.how.only_known => Err(Wrong::with(
                "question_unknown",
                "only the questions the system knows are answered, each asked by its id",
            )),
            (None, Some(text)) => Ok(text),
            (None, None) => Err(Wrong::new(
                "query says what is asked, or id which of those known",
            )),
        }
    }
}

/// Whether he is told what there is to ask for: whoever may read it as it is written.
async fn lets_know(parts: &InParts) -> Result<()> {
    let server = parts.server()?;
    let mut all = server.endpoints().iter();
    match all.find(|at| at.path() == TOLD_AT) {
        Some(at) => parts.lets(at).await,
        None => Err(Refusal::new(403, "not_told").into()),
    }
}

fn refused(wrong: &Wrong, text: &str) -> Result<Answered> {
    let errors = json!({"errors": [wrong.json(text)]});
    Ok(Answered(Reply::written(400, errors.to_string().into())))
}
