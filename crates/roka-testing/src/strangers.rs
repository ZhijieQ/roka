use std::collections::HashMap;

use axum::http::Method;
use futures_util::StreamExt as _;
use serde_json::{Value, json};

use crate::{Client, TestApp};

const AT_ONCE: usize = 8;

struct Asks<'a> {
    what: String,
    method: Method,
    at: String,
    body: Option<Value>,
    key: Option<String>,
    record: &'a str,
    named: bool,
    goes_on: &'a Value,
}

/// What came of asking every route about records that are not the stranger's.
#[derive(Debug, Default)]
pub struct Strangers {
    /// Routes that did what was asked, or told what is in the record: `GET /api/orders/{id} 200`.
    pub let_in: Vec<String>,
    /// Routes that answered something else than that he may not or that there is no such record, so that nothing was learnt:
    /// refused for what was sent (400, 422: give them what is right), for how things are (409), or gone wrong (500).
    pub not_reached: Vec<String>,
    /// The tables of the resources none of the records is of: a route about one of them answered that there is no such record,
    /// which says nothing. Give it one, or say in the test why a stranger may see them all.
    pub not_given: Vec<String>,
}

impl TestApp {
    /// Asks every route that names records as `stranger`: with each of `records` that is of the kind a part of its address is for, or in
    /// every part that does not say for which; and, where what it is sent holds ids of records, with each that is of such a kind in
    /// there. A route for other kinds alone is not asked: it can only say that there is none. What is sent is made from the description of the
    /// route; what cannot be made like that (a day that must be to come, a code) is given for it (`("POST",
    /// "/api/orders/{id}/cancel", json!({"reason": "late"}))`), as much of it as is needed. `shown` are things of the records no
    /// answer to him may hold (their names).
    pub async fn strangers(
        &self,
        stranger: &Client,
        records: &[&str],
        bodies: &[(&str, &str, Value)],
        shown: &[&str],
    ) -> Strangers {
        let described = self
            .program
            .server
            .describe(self.program.name, self.program.version);
        let mut found = Strangers::default();
        let mut kinds: HashMap<&str, &str> = HashMap::new();
        for kind in self.program.cx.kinds.all() {
            let sql = format!(
                "SELECT id::text FROM {} WHERE id::text = ANY($1)",
                kind.table
            );
            let of_it = self.sql::<String>(&sql, &[&records]).await;
            if of_it.is_empty() {
                found.not_given.push(kind.table.to_owned());
            }
            let of_it = records
                .iter()
                .filter(|one| of_it.iter().any(|id| id == **one));
            kinds.extend(of_it.map(|one| (*one, kind.name)));
        }
        let paths = described["paths"].as_object().cloned().unwrap_or_default();
        let mut asks = Vec::new();
        for (path, methods) in &paths {
            for (method, operation) in methods.as_object().into_iter().flatten() {
                let method = method.to_uppercase();
                let Ok(asked) = Method::from_bytes(method.as_bytes()) else {
                    continue;
                };
                let schema = &operation["requestBody"]["content"]["application/json"]["schema"];
                let sends = asked != Method::GET && asked != Method::DELETE;
                let given = bodies
                    .iter()
                    .find(|(m, p, _)| *m == method && p == path)
                    .map(|(_, _, body)| body);
                let parts = parts_of(path, &operation["parameters"]);
                let mut asked_already = Vec::new();
                for record in records {
                    let kind = kinds.get(record).copied().unwrap_or_default();
                    let mut made = Made {
                        described: &described,
                        first: (kind, record),
                        others: &kinds,
                        holds: false,
                    };
                    let mut body = made.of(schema, 0).unwrap_or_else(|| json!({}));
                    let holds = sends && body.to_string().contains(*record);
                    let is_for = |part: &Option<&str>| part.is_none_or(|of| of == kind);
                    let named = parts.iter().any(is_for);
                    if !named && !holds {
                        continue;
                    }
                    if let Some(given) = given {
                        lay_over(&mut body, given);
                    }
                    let mut at = path.clone();
                    for part in &parts {
                        let one = if is_for(part) {
                            record
                        } else {
                            first_of(&kinds, part, record)
                        };
                        let (open, close) = (at.find('{').unwrap(), at.find('}').unwrap());
                        at.replace_range(open..=close, one);
                    }
                    if asked_already.contains(&(at.clone(), body.clone())) {
                        continue;
                    }
                    asked_already.push((at.clone(), body.clone()));
                    let key = (asked == Method::POST || asked == Method::PATCH)
                        .then(|| uuid::Uuid::new_v4().to_string());
                    asks.push(Asks {
                        what: format!("{method} {path}"),
                        method: asked.clone(),
                        at,
                        body: sends.then_some(body),
                        key,
                        record,
                        named,
                        goes_on: &operation["responses"],
                    });
                }
            }
        }
        let mut answers = futures_util::stream::iter(&asks)
            .map(async |one| {
                let (body, key) = (one.body.clone(), one.key.as_deref());
                let answer = stranger.send(one.method.clone(), &one.at, body, key).await;
                (one, answer)
            })
            .buffered(AT_ONCE);
        while let Some((one, answer)) = answers.next().await {
            let (said, status) = (answer.body.to_string(), answer.status);
            let tells =
                (one.named && said.contains(one.record)) || shown.iter().any(|s| said.contains(s));
            let goes_on =
                (300..400).contains(&status) && one.goes_on.get(status.to_string()).is_some();
            if (200..300).contains(&status) || tells {
                found.let_in.push(format!("{} {status}", one.what));
            } else if !matches!(status, 401 | 403 | 404) && !goes_on {
                found.not_reached.push(format!("{} {status}", one.what));
            }
        }
        drop(answers);
        found.not_given.sort();
        found.let_in.dedup();
        found.not_reached.dedup();
        found
    }
}

const DEEP: u8 = 8;

struct Made<'a> {
    described: &'a Value,
    first: (&'a str, &'a str),
    others: &'a HashMap<&'a str, &'a str>,
    holds: bool,
}
impl Made<'_> {
    fn of(&mut self, schema: &Value, deep: u8) -> Option<Value> {
        let schema = match schema.get("$ref").and_then(Value::as_str) {
            Some(at) => self.described.pointer(at.trim_start_matches('#'))?,
            None => schema,
        };
        if deep > DEEP {
            return None;
        }
        if let Some(kind) = schema.get("x-of").and_then(Value::as_str) {
            return Some(self.id_of(kind));
        }
        let one = |of: &str| schema.get(of).and_then(Value::as_array);
        if let Some(one) = one("enum").and_then(|all| all.first()) {
            return Some(one.clone());
        }
        if let Some(one) = schema.get("const") {
            return Some(one.clone());
        }
        if let Some(all) = one("oneOf").or_else(|| one("anyOf")) {
            return all
                .iter()
                .find(|one| one["type"] != "null")
                .and_then(|one| self.of(one, deep + 1));
        }
        if let Some(all) = one("allOf") {
            let mut whole = json!({});
            for part in all {
                lay_over(&mut whole, &self.of(part, deep + 1)?);
            }
            return Some(whole);
        }
        let is_anything = schema.is_object() && schema.get("type").is_none();
        if is_anything {
            return Some(1.into());
        }
        let least = |of: &str| schema.get(of).and_then(Value::as_u64).unwrap_or_default();
        Some(match kind_of(schema)? {
            "object" => {
                let needs = one("required").cloned().unwrap_or_default();
                let mut whole = serde_json::Map::new();
                for (name, inner) in schema.get("properties").and_then(Value::as_object)? {
                    let before = std::mem::take(&mut self.holds);
                    let made = self.of(inner, deep + 1);
                    let is_needed = needs.iter().any(|one| one == name);
                    if let Some(made) = made.filter(|_| is_needed || self.holds) {
                        whole.insert(name.clone(), made);
                    }
                    self.holds |= before;
                }
                Value::Object(whole)
            }
            "array" => {
                let before = std::mem::take(&mut self.holds);
                let made = schema
                    .get("items")
                    .and_then(|inner| self.of(inner, deep + 1));
                let wants = self.holds || least("minItems") > 0;
                self.holds |= before;
                made.filter(|_| wants).into_iter().collect()
            }
            "string" => match schema.get("format").and_then(Value::as_str) {
                Some("uuid") => uuid::Uuid::new_v4().to_string().into(),
                Some("date") => "2030-01-01".into(),
                Some("date-time") => "2030-01-01T00:00:00Z".into(),
                Some("email") => "somebody@example.com".into(),
                Some("local-time") => "09:00".into(),
                Some("local-date-time") => "2030-01-01T09:00".into(),
                Some("decimal" | "rate") => "1".into(),
                _ => "x"
                    .repeat(usize::try_from(least("minLength").max(1)).ok()?)
                    .into(),
            },
            "integer" | "number" => match schema.get("minimum").and_then(Value::as_i64) {
                Some(least) => least.max(1).into(),
                None => 1.into(),
            },
            "boolean" => false.into(),
            _ => return None,
        })
    }

    fn id_of(&mut self, kind: &str) -> Value {
        let others = self.others.iter().filter(|(_, of)| **of == kind);
        let one = match self.first {
            (of, record) if of == kind => Some(record),
            _ => others.map(|(record, _)| *record).min(),
        };
        self.holds |= one.is_some();
        one.map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned)
            .into()
    }
}

fn kind_of(schema: &Value) -> Option<&str> {
    let kind = schema.get("type")?;
    let several = kind.as_array().map(Vec::as_slice);
    several
        .unwrap_or(std::slice::from_ref(kind))
        .iter()
        .filter_map(Value::as_str)
        .find(|one| *one != "null")
}

fn lay_over(made: &mut Value, given: &Value) {
    match (made, given) {
        (Value::Object(made), Value::Object(given)) => {
            for (name, given) in given {
                lay_over(made.entry(name).or_insert(Value::Null), given);
            }
        }
        (made, given) => *made = given.clone(),
    }
}

pub(crate) fn parts_of<'a>(path: &str, described: &'a Value) -> Vec<Option<&'a str>> {
    let all = described.as_array().map(Vec::as_slice).unwrap_or_default();
    let kind = |name: &str| {
        let one = all
            .iter()
            .find(|one| one["in"] == "path" && one["name"] == name);
        one.and_then(|one| one["schema"]["x-of"].as_str())
    };
    names_in(path).map(kind).collect()
}

pub(crate) fn names_in(path: &str) -> impl Iterator<Item = &str> {
    let parts = path.split('{').skip(1);
    parts.filter_map(|rest| rest.split('}').next())
}

pub(crate) fn made(described: &Value, schema: &Value) -> Option<Value> {
    let mut made = Made {
        described,
        first: ("", ""),
        others: &HashMap::new(),
        holds: false,
    };
    made.of(schema, 0)
}

fn first_of<'a>(kinds: &HashMap<&'a str, &str>, kind: &Option<&str>, else_: &'a str) -> &'a str {
    let its = kinds.iter().filter(|(_, of)| Some(**of) == *kind);
    its.map(|(record, _)| *record).min().unwrap_or(else_)
}
