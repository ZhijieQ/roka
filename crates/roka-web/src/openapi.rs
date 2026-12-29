//! The interface as OpenAPI 3.1 says it, worked out from the routes themselves: it cannot say anything else than the program does.

use std::{collections::BTreeSet, sync::Arc};

use axum::http::Method;
use roka_core::{
    __private::{ABOUT, AMOUNT, ANSWERED_FOR, IN, is_nullable},
    Access, By, Code, Did, Kinds, Money, Old, OldInList, Quantity, Schema as _, WhyNot,
};
use serde_json::{Map, Value, json};

use crate::{
    codes::{GENERAL, of_kinds, telling},
    endpoint::Endpoint,
};

/// Of what an answer holds: each field is a module's, whose name it begins with.
pub const OF_MODULES: &str = "x-of-modules";
/// What stands beside the fields of any record, or in them: described whether or not a route says it yet.
pub const COMMON: [&str; 6] = ["ByWhich", "Did", "Money", "Old", "OldInList", "Quantity"];

/// The description of these routes, and of the addresses plain axum routers describe themselves. The types of these modules go by the
/// name of the module, whoever else has one of that name: `orders.Line`.
pub(crate) fn openapi(
    title: &str,
    version: &str,
    endpoints: &[Arc<Endpoint>],
    described: &[(&str, Value)],
    modules: &[&str],
    kinds: &Kinds,
) -> Value {
    let mut schemas = Map::new();
    schemas.insert("Problem".to_owned(), problem());
    for mut one in [
        By::schema(),
        Did::schema(),
        Money::schema(),
        Old::schema(),
        OldInList::schema(),
        Quantity::schema(),
    ] {
        if of_kinds(&mut one, kinds).is_ok() {
            named(open(one), &mut schemas, "", modules);
        }
    }
    // What goes on by itself may follow from any that changes something.
    let goes_on: Vec<_> = endpoints.iter().flat_map(|one| &one.goes_on).collect();
    let any = goes_on
        .iter()
        .map(|one| one.name())
        .chain(GENERAL.iter().copied());
    let any: BTreeSet<_> = any.collect();
    let mut any = json!({"type": "string", "description": "What any address may be refused with.", "enum": any});
    let telling = telling();
    let told = goes_on.into_iter().chain(&telling);
    if let Some(values) = values(told, &mut schemas, modules) {
        any["x-values"] = values;
    }
    schemas.insert("AnyCode".to_owned(), any);
    let mut paths = Map::new();
    let mut put = |method: &str, path: &str, operation| {
        let path = paths.entry(path.to_owned()).or_insert_with(|| json!({}));
        if let Some(path) = path.as_object_mut() {
            path.insert(method.to_lowercase(), operation);
        }
    };
    for endpoint in endpoints {
        let operation = operation(endpoint, &mut schemas, modules);
        put(endpoint.method.as_str(), &endpoint.path, operation);
    }
    for (at, operation) in described {
        let (method, path) = at.split_once(' ').unwrap_or(("GET", at));
        put(method, path, operation.clone());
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

/// Which types of these routes have the name of another of the same module that is not the same: whoever reads the description would not know one from the
/// other, and a client made of it does not have them both.
pub(crate) fn called_the_same(endpoints: &[Arc<Endpoint>], modules: &[&str]) -> Vec<String> {
    let (mut schemas, mut wrong) = (Map::new(), Vec::new());
    for endpoint in endpoints {
        let before: BTreeSet<String> = schemas.keys().cloned().collect();
        operation(endpoint, &mut schemas, modules);
        for (name, schema) in &schemas {
            let title = schema.get("title").and_then(Value::as_str).unwrap_or(name);
            let said = name.rsplit('.').next().unwrap_or(name);
            let its_own = said == title || said.strip_suffix("Input") == Some(title);
            if !its_own && !before.contains(name) {
                wrong.push(format!(
                    "{}: there is another type called {title}, which is not the same: #[schema(name = \"…\")] gives one of them a name of its own",
                    endpoint.at()
                ));
            }
        }
    }
    wrong
}

fn operation(endpoint: &Endpoint, schemas: &mut Map<String, Value>, modules: &[&str]) -> Value {
    let name: &str = &endpoint.action.name;
    let module = name.split('.').next().unwrap_or_default();
    let mut problem = reference("Problem");
    if !endpoint.options.refuses.is_empty() {
        let codes: Vec<_> = endpoint.options.refuses.iter().map(Code::name).collect();
        let mut own = json!({"enum": codes});
        if let Some(values) = values(&endpoint.options.refuses, schemas, modules) {
            own["x-values"] = values;
        }
        problem = json!({"allOf": [problem, {"properties": {"code": {"anyOf": [reference("AnyCode"), own]}}}]});
    }
    let problem = json!({"description": "It came to nothing.", "content": {"application/problem+json": {"schema": problem}}});
    let mut answer = json!({"description": if endpoint.answer.is_some() { "Done." } else { "Done; nothing to say." }});
    if let Some(schema) = &endpoint.answer {
        let schema = named(open(schema.clone()), schemas, "", modules);
        answer["content"] = json!({"application/json": {"schema": schema.clone()}});
        if endpoint.described.exported {
            answer["content"]["text/csv"] = json!({"schema": {"type": "string"}, "description": "All of them, as a file for a spreadsheet."});
        }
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
    if endpoint.versioned {
        parameters.push(json!({
            "name": "If-Match", "in": "header", "required": false, "schema": {"type": "string", "examples": ["\"3\""]},
            "description": "The version of the record that was seen, in quotes: where it has changed since, 409 changed_meanwhile."
        }));
    }
    if endpoint.options.tried {
        parameters.push(json!({
            "name": "Try", "in": "header", "required": false, "schema": {"type": "string", "enum": ["true"]},
            "description": "Says what would come of it, and leaves nothing behind: 204, or why not. It takes no Idempotency-Key."
        }));
    }
    let mut all = json!({"operationId": name, "tags": [module], "responses": {endpoint.status.to_string(): answer, "default": problem}});
    if let Some(about) = &endpoint.about {
        all["description"] = about.as_str().into();
    }
    if let Some(old) = endpoint.options.deprecated {
        all["deprecated"] = true.into();
        all["description"] =
            format!("Goes on {}: {} is there instead.", old.goes, old.instead).into();
    }
    if endpoint.maybe {
        all["responses"]["204"] = json!({"description": "Done; it is not his to see any more."});
    }
    if endpoint.options.tried && all["responses"].get("204").is_none() {
        all["responses"]["204"] =
            json!({"description": "It was only tried, and would be done.", "x-tried": true});
    }
    if !parameters.is_empty() {
        all["parameters"] = parameters.into();
    }
    if let Some(body) = &endpoint.described.body {
        let schema = named(body.clone(), schemas, "Input", modules);
        let kind = if body.get("format") == Some(&json!("binary")) {
            "application/octet-stream"
        } else {
            "application/json"
        };
        all["requestBody"] = json!({"required": true, "content": {kind: {"schema": schema}}});
    }
    if endpoint.options.for_guests {
        all["x-for-guests"] = true.into();
    }
    if endpoint.options.always || (endpoint.reads() && endpoint.method != Method::GET) {
        all["x-always"] = true.into();
    }
    let signed_in = json!([{"session": []}, {"key": []}]);
    match endpoint.action.access {
        Access::Public => {}
        Access::SignedIn => all["security"] = signed_in,
        Access::Needs(permission) => {
            all["security"] = signed_in;
            let needs = format!(
                "Needs the permission `{}`: {}.",
                permission.name, permission.title
            );
            let before = all["description"].as_str().map(|said| format!("{said} "));
            all["description"] = format!("{}{needs}", before.unwrap_or_default()).into();
            all["x-permission"] = permission.name.into();
        }
    }
    all
}

/// What is told with each of these codes that tells something, by the code.
fn values<'a>(
    codes: impl IntoIterator<Item = &'a Code>,
    schemas: &mut Map<String, Value>,
    modules: &[&str],
) -> Option<Value> {
    let told = codes.into_iter().filter_map(|one| {
        let schema = named(open(one.schema()?), schemas, "", modules);
        Some((one.name().to_owned(), schema))
    });
    let all: Map<_, _> = told.collect();
    (!all.is_empty()).then(|| all.into())
}

/// How [`crate::Module::describes`] says what an address answers where it comes to nothing.
pub fn refused() -> Value {
    json!({"description": "It came to nothing.", "content": {"application/problem+json": {"schema": reference("Problem")}}})
}

/// What is sent, for who reads it: it may get more fields one day, so he is not told that there are no others; and what may be `null`
/// is there in any case, for what is left out never is.
fn open(mut schema: Value) -> Value {
    match &mut schema {
        Value::Object(all) => {
            if all.get("additionalProperties") == Some(&Value::Bool(false)) {
                all.remove("additionalProperties");
            }
            for inner in all.values_mut() {
                *inner = open(inner.take());
            }
            let fields = all.get("properties").and_then(Value::as_object);
            let fields = fields.into_iter().flatten();
            let there: Vec<_> = fields
                .filter(|(_, field)| is_nullable(field))
                .map(|(name, _)| Value::from(name.as_str()))
                .collect();
            if let Some(Value::Array(required)) = all.get_mut("required") {
                required.extend(there);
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
fn named(
    mut schema: Value,
    schemas: &mut Map<String, Value>,
    behind: &str,
    modules: &[&str],
) -> Value {
    match &mut schema {
        Value::Object(all) => {
            for inner in all.values_mut() {
                *inner = named(inner.take(), schemas, behind, modules);
            }
            let (about, amount) = (all.remove(ABOUT), all.remove(AMOUNT));
            let named = all.contains_key("title");
            let answered = named.then(|| all.remove(ANSWERED_FOR)).flatten();
            let at = all.remove(IN);
            let there = |name: &str| {
                let mut one = reference(name);
                if let Some(about) = &about {
                    one["description"] = about.clone();
                }
                if let Some(amount) = &amount {
                    one["properties"] = json!({"amount": amount});
                }
                if let Some(answered) = &answered {
                    one[ANSWERED_FOR] = answered.clone();
                }
                one
            };
            let Some(title) = all.get("title").and_then(Value::as_str).map(str::to_owned) else {
                return schema;
            };
            let at = at.as_ref().and_then(Value::as_str).unwrap_or_default();
            let of = at.split("::").find(|part| modules.contains(part));
            let title = of.map_or_else(|| title.clone(), |of| format!("{of}.{title}"));
            let numbers = (2..).map(|n| format!("{title}{n}"));
            for name in [title.clone(), format!("{title}{behind}")]
                .into_iter()
                .chain(numbers)
            {
                match schemas.get(&name) {
                    Some(there) if *there != schema => {}
                    Some(_) => return there(&name),
                    None => {
                        schemas.insert(name.clone(), schema);
                        return there(&name);
                    }
                }
            }
            schema
        }
        Value::Array(all) => {
            for inner in all {
                *inner = named(inner.take(), schemas, behind, modules);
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
    let values = json!({"type": "object", "description": "What is told with the code, by name, for a page to put into its words: `x-values` beside the codes of an address says which."});
    json!({
        "type": "object", "required": ["type", "title", "status"], "description": "RFC 9457",
        "properties": {
            "type": {"type": "string"}, "title": {"type": "string"}, "status": {"type": "integer"},
            "code": {"type": "string", "description": "For programs: what it is. Each address says its own, besides those of AnyCode."},
            "reason": {"type": "string", "description": "Why it is not allowed: no_permission, out_of_scope (he has it, but not here), not_yours, field_not_yours, not_yours_to_give."},
            "permission": {"type": "string", "description": "The one that is missing."},
            "faults": {"type": "array", "items": {"type": "object", "required": ["field", "code"], "properties": {
                "field": {"type": "string", "description": "The way to it, such as lines.0.quantity."},
                "code": {"type": "string", "description": "required, invalid, unknown, or one of the field's own; too_long and too_large tell the `most`, too_short and too_small the `least`."},
                "given": {"type": "string", "description": "What was given there, where the code says so."},
                "values": values
            }}},
            "values": values,
            "others": {"type": "array", "items": WhyNot::schema(), "description": "Why not by the rights of others by whose he could do it, where that is something else."},
            "trace": {"type": "string", "description": "The number under which the failure is in the log."}
        }
    })
}
