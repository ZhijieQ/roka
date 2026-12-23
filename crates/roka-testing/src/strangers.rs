//! Every route that names a record, asked by somebody to whom it is nothing: what he must not see or change is refused, and its
//! answer says nothing of it.

use axum::http::Method;
use serde_json::{Value, json};

use crate::{Client, TestApp};

/// What came of asking every route about records that are not the stranger's.
#[derive(Debug, Default)]
pub struct Strangers {
    /// Routes that did what was asked, or told what is in the record: `GET /api/orders/{id} 200`.
    pub let_in: Vec<String>,
    /// Routes that answered something else than that he may not or that there is no such record, so that nothing was learnt:
    /// refused for what was sent (400, 422: give them a body that is right), for how things are (409), or gone wrong (500).
    pub not_reached: Vec<String>,
    /// The tables of the resources none of the records is of: a route about one of them answered that there is no such record,
    /// which says nothing. Give it one, or say in the test why a stranger may see them all.
    pub not_given: Vec<String>,
}

impl TestApp {
    /// Asks every route that has a part in its path, with each of `records` in every part, as `stranger`: for a `POST`, `PUT`
    /// or `PATCH` the body given for that route (`("POST", "/api/orders/{id}/cancel", json!({}))`), or `{}`. `shown` are things
    /// of the records no answer to him may hold (their names).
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
        let paths = described["paths"].as_object().cloned().unwrap_or_default();
        for (path, methods) in paths {
            if !path.contains('{') {
                continue;
            }
            for (method, operation) in methods.as_object().cloned().unwrap_or_default() {
                let method = method.to_uppercase();
                let Ok(asked) = Method::from_bytes(method.as_bytes()) else {
                    continue;
                };
                let body = bodies
                    .iter()
                    .find(|(m, p, _)| *m == method && *p == path)
                    .map_or_else(|| json!({}), |(_, _, b)| b.clone());
                for record in records {
                    let at = in_every_part(&path, record);
                    let sent =
                        (asked != Method::GET && asked != Method::DELETE).then(|| body.clone());
                    let key = (asked == Method::POST || asked == Method::PATCH)
                        .then(|| uuid::Uuid::new_v4().to_string());
                    let answer = stranger
                        .send(asked.clone(), &at, sent, key.as_deref())
                        .await;
                    let said = answer.body.to_string();
                    let tells = said.contains(record) || shown.iter().any(|s| said.contains(s));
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
        for kind in self.program.cx.kinds.all() {
            let sql = format!(
                "SELECT EXISTS (SELECT 1 FROM {} WHERE id::text = ANY($1))",
                kind.table
            );
            if !self.sql::<bool>(&sql, &[&records]).await[0] {
                found.not_given.push(kind.table.to_owned());
            }
        }
        found.not_given.sort();
        found.let_in.dedup();
        found.not_reached.dedup();
        found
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
