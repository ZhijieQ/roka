//! Every route that names a record, in its address or in what it is sent, asked by somebody to whom it is nothing: what he must not see or change is refused, and its
//! answer says nothing of it.

use std::collections::HashMap;

use axum::http::Method;
use serde_json::{Value, json};

use crate::{Client, TestApp};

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
    /// Asks every route that names records as `stranger`: with each of `records` in every part of its address; and, where what it
    /// is sent holds ids of records, with each that is of such a kind in there. What is sent is made from the description of the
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
        // Of which kind each is: what is sent names records of one kind in one place.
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
        for (path, methods) in paths {
            for (method, operation) in methods.as_object().cloned().unwrap_or_default() {
                let method = method.to_uppercase();
                let Ok(asked) = Method::from_bytes(method.as_bytes()) else {
                    continue;
                };
                let schema = &operation["requestBody"]["content"]["application/json"]["schema"];
                let sends = asked != Method::GET && asked != Method::DELETE;
                let given = bodies
                    .iter()
                    .find(|(m, p, _)| *m == method && *p == path)
                    .map(|(_, _, body)| body);
                let named = path.contains('{');
                let mut sent_already = Vec::new();
                for record in records {
                    let kind = kinds.get(record).copied().unwrap_or_default();
                    let mut made = Made {
                        described: &described,
                        first: (kind, record),
                        others: &kinds,
                        holds: false,
                    };
                    let mut body = made.of(schema, 0).unwrap_or_else(|| json!({}));
                    if !named && !(sends && made.holds) {
                        continue;
                    }
                    if let Some(given) = given {
                        lay_over(&mut body, given);
                    }
                    if !named {
                        if sent_already.contains(&body) {
                            continue;
                        }
                        sent_already.push(body.clone());
                    }
                    let at = in_every_part(&path, record);
                    let key = (asked == Method::POST || asked == Method::PATCH)
                        .then(|| uuid::Uuid::new_v4().to_string());
                    let answer = stranger
                        .send(asked.clone(), &at, sends.then_some(body), key.as_deref())
                        .await;
                    let said = answer.body.to_string();
                    // Refused for a record he sent himself, he may be told which.
                    let tells =
                        (named && said.contains(record)) || shown.iter().any(|s| said.contains(s));
                    if (200..300).contains(&answer.status) || tells {
                        found
                            .let_in
                            .push(format!("{method} {path} {}", answer.status));
                    } else if !matches!(answer.status, 401 | 403 | 404)
                        // What only sends a browser on somewhere looks nothing up.
                        && !((300..400).contains(&answer.status) && operation["responses"].get(answer.status.to_string()).is_some())
                    {
                        found
                            .not_reached
                            .push(format!("{method} {path} {}", answer.status));
                    }
                }
            }
        }
        found.not_given.sort();
        found.let_in.dedup();
        found.not_reached.dedup();
        found
    }
}

/// So deep things stand within each other in what is sent; a thing within itself ends here.
const DEEP: u8 = 8;

/// What a route may be sent, made from its description: what it must have, and every id of a record.
struct Made<'a> {
    described: &'a Value,
    /// The record it is about, by its kind; for another kind the first of the others that is one.
    first: (&'a str, &'a str),
    others: &'a HashMap<&'a str, &'a str>,
    /// Whether one of the records stands in it.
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

/// What it is, where it may be nothing too.
fn kind_of(schema: &Value) -> Option<&str> {
    let kind = schema.get("type")?;
    let several = kind.as_array().map(Vec::as_slice);
    several
        .unwrap_or(std::slice::from_ref(kind))
        .iter()
        .filter_map(Value::as_str)
        .find(|one| *one != "null")
}

/// What is given stands before what was made.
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

fn in_every_part(path: &str, record: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}').map_or(rest.len(), |c| open + c + 1);
        out.push_str(record);
        rest = &rest[close..];
    }
    out.push_str(rest);
    out
}
