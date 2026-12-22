//! The interface as OpenAPI 3.1 says it, worked out from the routes themselves: it cannot say anything else than the program does.

use std::sync::Arc;

use roka_core::Access;
use serde_json::{Map, Value, json};

use crate::endpoint::Endpoint;

/// The description of these routes.
pub fn openapi(title: &str, version: &str, endpoints: &[Arc<Endpoint>]) -> Value {
    let mut schemas = Map::new();
    schemas.insert("Problem".to_owned(), problem());
    let mut paths = Map::new();
    for endpoint in endpoints {
        let operation = operation(endpoint, &mut schemas);
        let path = paths
            .entry(endpoint.path.clone())
            .or_insert_with(|| json!({}));
        if let Some(path) = path.as_object_mut() {
            path.insert(endpoint.method.as_str().to_lowercase(), operation);
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": title, "version": version},
        "paths": paths,
        "components": {
            "schemas": schemas,
            "securitySchemes": {
                "session": {"type": "apiKey", "in": "cookie", "name": crate::COOKIE},
                "key": {"type": "http", "scheme": "bearer", "description": "The key of a program."}
            }
        }
    })
}

fn operation(endpoint: &Endpoint, schemas: &mut Map<String, Value>) -> Value {
    let name: &str = &endpoint.action.name;
    let module = name.split('.').next().unwrap_or_default();
    let problem = json!({"description": "It came to nothing.", "content": {"application/problem+json": {"schema": {"$ref": "#/components/schemas/Problem"}}}});
    let mut answer = json!({"description": if endpoint.answer.is_some() { "Done." } else { "Done; nothing to say." }});
    if let Some(schema) = &endpoint.answer {
        let schema = named(open(schema.clone()), schemas, "");
        answer["content"] = json!({"application/json": {"schema": schema.clone()}});
        if endpoint.options.live {
            answer["content"]["text/event-stream"] = json!({"schema": schema, "description": "Each event holds the answer as it has become."});
        }
    }
    let mut parameters = endpoint.described.parameters.clone();
    if endpoint.needs_key() {
        parameters.push(json!({
            "name": "Idempotency-Key", "in": "header", "required": true, "schema": {"type": "string", "maxLength": 255},
            "description": "The same request sent again with the same key gets the same answer and does nothing. Another request needs another."
        }));
    }
    let mut all = json!({"operationId": name, "tags": [module], "responses": {endpoint.status.to_string(): answer, "default": problem}});
    if endpoint.maybe {
        all["responses"]["204"] = json!({"description": "Done; it is not his to see any more."});
    }
    if !parameters.is_empty() {
        all["parameters"] = parameters.into();
    }
    if let Some(body) = &endpoint.described.body {
        let schema = named(body.clone(), schemas, "Input");
        let kind = if body.get("format") == Some(&json!("binary")) {
            "application/octet-stream"
        } else {
            "application/json"
        };
        all["requestBody"] = json!({"required": true, "content": {kind: {"schema": schema}}});
    }
    let signed_in = json!([{"session": []}, {"key": []}]);
    match endpoint.action.access {
        Access::Public => {}
        Access::SignedIn => all["security"] = signed_in,
        Access::Needs(permission) => {
            all["security"] = signed_in;
            all["description"] = format!(
                "Needs the permission `{}`: {}.",
                permission.name, permission.title
            )
            .into();
            all["x-permission"] = permission.name.into();
        }
    }
    all
}

/// What is sent may get more fields one day: who reads it is not told that there are no others.
fn open(mut schema: Value) -> Value {
    match &mut schema {
        Value::Object(all) => {
            if all.get("additionalProperties") == Some(&Value::Bool(false)) {
                all.remove("additionalProperties");
            }
            for inner in all.values_mut() {
                *inner = open(inner.take());
            }
        }
        Value::Array(all) => {
            for inner in all {
                *inner = open(inner.take());
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    schema
}

/// Puts everything that has a name among the schemas, and a reference in its place. Two that have the same name and differ are told
/// apart: what comes in by `Input` behind it, any other by a number.
fn named(mut schema: Value, schemas: &mut Map<String, Value>, behind: &str) -> Value {
    match &mut schema {
        Value::Object(all) => {
            for inner in all.values_mut() {
                *inner = named(inner.take(), schemas, behind);
            }
            let Some(title) = all.get("title").and_then(Value::as_str).map(str::to_owned) else {
                return schema;
            };
            let numbers = (2..).map(|n| format!("{title}{n}"));
            for name in [title.clone(), format!("{title}{behind}")]
                .into_iter()
                .chain(numbers)
            {
                match schemas.get(&name) {
                    Some(there) if *there != schema => {}
                    Some(_) => return reference(&name),
                    None => {
                        schemas.insert(name.clone(), schema);
                        return reference(&name);
                    }
                }
            }
            schema
        }
        Value::Array(all) => {
            for inner in all {
                *inner = named(inner.take(), schemas, behind);
            }
            schema
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => schema,
    }
}

fn reference(name: &str) -> Value {
    json!({"$ref": format!("#/components/schemas/{name}")})
}

fn problem() -> Value {
    json!({
        "type": "object", "required": ["type", "title", "status"], "description": "RFC 9457",
        "properties": {
            "type": {"type": "string"}, "title": {"type": "string"}, "status": {"type": "integer"},
            "code": {"type": "string", "description": "For programs: what it is."},
            "reason": {"type": "string", "description": "Why it is not allowed: no_permission, out_of_scope (he has it, but not here), not_yours, field_not_yours, not_yours_to_give."},
            "permission": {"type": "string", "description": "The one that is missing."},
            "faults": {"type": "array", "items": {"type": "object", "required": ["field", "code"], "properties": {
                "field": {"type": "string", "description": "The way to it, such as lines.0.quantity."},
                "code": {"type": "string", "enum": ["required", "invalid", "too_long", "too_short", "too_large", "too_small", "unknown"]},
                "given": {"type": "string", "description": "What was given there, where the code says so."}
            }}},
            "trace": {"type": "string", "description": "The number under which the failure is in the log."}
        }
    })
}
