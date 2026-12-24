//! What of the interface was taken away, renamed or asked for anew since a description that was released: whoever was made for that one
//! would come to harm. What was added is said nothing of.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// Which way something goes: into the system it may only ask for less than before, out of it it may only promise more.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    In,
    Out,
}

/// Each thing that breaks a caller of `before`, with the address it is at.
pub(crate) fn broken(before: &Value, now: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for (path, methods) in object(before.get("paths")) {
        for (method, was) in object(Some(methods)) {
            let at = format!("{} {path}", method.to_uppercase());
            let Some(is) = now["paths"].get(path).and_then(|p| p.get(method)) else {
                // It was said that it goes, and what is there instead.
                if was.get("deprecated") != Some(&Value::Bool(true)) {
                    found.push(format!("{at} is gone"));
                }
                continue;
            };
            let mut both = Both {
                before,
                now,
                seen: BTreeSet::new(),
                found: Vec::new(),
            };
            both.address(was, is);
            found.extend(both.found.into_iter().map(|what| format!("{at}: {what}")));
        }
    }
    found
}

struct Both<'a> {
    before: &'a Value,
    now: &'a Value,
    /// Types with a name that were compared here already: one may hold itself.
    seen: BTreeSet<(String, String, Way)>,
    found: Vec<String>,
}

impl<'a> Both<'a> {
    fn address(&mut self, was: &'a Value, is: &'a Value) {
        let (old, new) = (list(was, "parameters"), list(is, "parameters"));
        let same = |a: &Value, b: &Value| a["name"] == b["name"] && a["in"] == b["in"];
        for one in old {
            let name = text(one, "name");
            match new.iter().find(|n| same(n, one)) {
                Some(n) => {
                    if n["required"] == true && one["required"] != true {
                        self.found.push(format!("{name} has to be given now"));
                    }
                    self.schema(name, &one["schema"], &n["schema"], Way::In);
                }
                // A key that nothing is kept by any more does no harm.
                None if name == "Idempotency-Key" => {}
                None => self.found.push(format!("{name} is not taken any more")),
            }
        }
        for one in new.iter().filter(|n| n["required"] == true) {
            if !old.iter().any(|o| same(o, one)) {
                self.found
                    .push(format!("{} has to be given now", text(one, "name")));
            }
        }
        self.body(was, is);
        self.answers(was, is);
        match (text(was, "x-permission"), text(is, "x-permission")) {
            (a, b) if a != b && !b.is_empty() => {
                self.found.push(format!("it needs the permission {b} now"));
            }
            _ if was.get("security").is_none() && is.get("security").is_some() => {
                self.found.push("one has to be signed in for it now".into());
            }
            _ => {}
        }
    }

    fn body(&mut self, was: &'a Value, is: &'a Value) {
        let content = |of: &'a Value| object(of.pointer("/requestBody/content"));
        let (old, new) = (content(was), content(is));
        if old.is_empty()
            && let Some(schema) = new.values().next().map(|c| &c["schema"])
        {
            let needed = resolved(self.now, schema).1;
            for name in list(needed, "required").iter().filter_map(Value::as_str) {
                self.found.push(format!("{name} has to be given now"));
            }
        }
        for (kind, one) in old {
            match new.get(kind) {
                Some(n) => self.schema("", &one["schema"], &n["schema"], Way::In),
                None => self.found.push(format!("it takes no {kind} any more")),
            }
        }
    }

    fn answers(&mut self, was: &'a Value, is: &'a Value) {
        let (old, new) = (object(was.get("responses")), object(is.get("responses")));
        let done = |status: &str| status != "default";
        for (status, one) in old.iter().filter(|(status, _)| done(status)) {
            let Some(n) = new.get(status) else {
                if one.get("x-tried").is_none() {
                    self.found
                        .push(format!("it does not answer {status} any more"));
                }
                continue;
            };
            let there = object(n.get("content"));
            for (kind, content) in object(one.get("content")) {
                match there.get(kind) {
                    Some(n) => self.schema("", &content["schema"], &n["schema"], Way::Out),
                    None => self.found.push(format!("it gives no {kind} any more")),
                }
            }
        }
        for (code, told) in object(values(was)) {
            if let Some(n) = values(is).and_then(|all| all.get(code)) {
                self.schema(code, told, n, Way::Out);
            }
        }
        for (status, one) in new.iter().filter(|(status, _)| done(status)) {
            if !old.contains_key(status) && one.get("x-tried").is_none() {
                self.found.push(format!("it may answer {status} now"));
            }
        }
    }

    fn schema(&mut self, at: &str, was: &'a Value, is: &'a Value, way: Way) {
        let ((a, was), (b, is)) = (resolved(self.before, was), resolved(self.now, is));
        if let (Some(a), Some(b)) = (a, b)
            && !self.seen.insert((a.to_owned(), b.to_owned(), way))
        {
            return;
        }
        let (old, new) = (forms(was), forms(is));
        // Of those that come in every one is still taken; of those that go out none is new.
        let (each, among) = match way {
            Way::In => (&old, &new),
            Way::Out => (&new, &old),
        };
        for one in each {
            let kind = kind(self.resolve(one, way == Way::In));
            let fits: Vec<_> = among
                .iter()
                .filter(|other| {
                    let other = self::kind(self.resolve(other, way == Way::Out));
                    other == kind || other == "any" || (kind == "any" && way == Way::Out)
                })
                .collect();
            let pair = |other| match way {
                Way::In => (*one, other),
                Way::Out => (other, *one),
            };
            match fits.as_slice() {
                [] => self.found.push(match way {
                    Way::In => format!("{}takes no {kind} any more", said(at)),
                    Way::Out => format!("{}may be {kind} now", said(at)),
                }),
                [other] => {
                    let (was, is) = pair(**other);
                    self.one(at, was, is, way);
                }
                // Of several forms alike one has to be as it was.
                several => {
                    let whole = std::mem::take(&mut self.found);
                    let seen = self.seen.clone();
                    let mut least: Option<Vec<String>> = None;
                    for other in several {
                        let (was, is) = pair(**other);
                        self.seen.clone_from(&seen);
                        self.one(at, was, is, way);
                        let found = std::mem::take(&mut self.found);
                        if least.as_ref().is_none_or(|l| found.len() < l.len()) {
                            least = Some(found);
                        }
                    }
                    self.found = whole;
                    self.found.extend(least.unwrap_or_default());
                }
            }
        }
    }

    fn resolve(&self, schema: &'a Value, before: bool) -> &'a Value {
        resolved(if before { self.before } else { self.now }, schema).1
    }

    /// Of one form each.
    fn one(&mut self, at: &str, was: &'a Value, is: &'a Value, way: Way) {
        let ((a, was), (b, is)) = (resolved(self.before, was), resolved(self.now, is));
        if let (Some(a), Some(b)) = (a, b)
            && !self.seen.insert((a.to_owned(), b.to_owned(), way))
        {
            return;
        }
        if kind(is) == "any" {
            if way == Way::Out && kind(was) != "any" {
                self.found.push(format!("{}may be anything now", said(at)));
            }
            return;
        }
        if way == Way::In {
            self.limits(at, was, is);
        } else if was.get("format") != is.get("format") && was.get("format").is_some() {
            self.found.push(format!("{}is written otherwise", said(at)));
        }
        let (old, new) = (object(was.get("properties")), object(is.get("properties")));
        let needed = |of: &Value, name: &str| list(of, "required").iter().any(|n| n == name);
        for (name, one) in old {
            let inner = if at.is_empty() {
                name.clone()
            } else {
                format!("{at}.{name}")
            };
            let Some(n) = new.get(name) else {
                self.found.push(format!("{inner} is gone"));
                continue;
            };
            match way {
                Way::In if needed(is, name) && !needed(was, name) => {
                    self.found.push(format!("{inner} has to be given now"));
                }
                Way::Out if needed(was, name) && !needed(is, name) => {
                    self.found.push(format!("{inner} may be missing now"));
                }
                Way::In | Way::Out => {}
            }
            self.schema(&inner, one, n, way);
        }
        if way == Way::In {
            for name in new.keys().filter(|n| !old.contains_key(*n)) {
                if needed(is, name) {
                    let dot = if at.is_empty() { "" } else { "." };
                    self.found
                        .push(format!("{at}{dot}{name} has to be given now"));
                }
            }
        }
        for (inside, behind) in [("items", "[]"), ("additionalProperties", ".*")] {
            if let (Some(a), Some(b)) = (was.get(inside), is.get(inside))
                && a.is_object()
                && b.is_object()
            {
                self.schema(&format!("{at}{behind}"), a, b, way);
            }
        }
    }

    /// Less is taken than was.
    fn limits(&mut self, at: &str, was: &Value, is: &Value) {
        let number = |of: &Value, name: &str| of.get(name).and_then(Value::as_f64);
        for (name, up) in [
            ("maximum", true),
            ("exclusiveMaximum", true),
            ("maxLength", true),
            ("maxItems", true),
            ("minimum", false),
            ("exclusiveMinimum", false),
            ("minLength", false),
            ("minItems", false),
        ] {
            let Some(new) = number(is, name) else {
                continue;
            };
            let tighter =
                number(was, name).is_none_or(|old| if up { new < old } else { new > old });
            // At least none says nothing.
            if tighter && !(new == 0.0 && name.starts_with("min") && name != "minimum") {
                self.found
                    .push(format!("{}is held to {name} {} now", said(at), is[name]));
            }
        }
        for name in ["format", "pattern"] {
            if is.get(name).is_some() && was.get(name) != is.get(name) {
                self.found.push(format!(
                    "{}has to be written otherwise: {name} {}",
                    said(at),
                    is[name]
                ));
            }
        }
        if was.get("default").is_some() && was.get("default") != is.get("default") {
            self.found.push(format!(
                "{}is something else where it is not given",
                said(at)
            ));
        }
        if let Some(new) = words(is) {
            match words(was) {
                Some(old) => {
                    for gone in old.iter().filter(|w| !new.contains(w)) {
                        self.found
                            .push(format!("{}takes no {gone} any more", said(at)));
                    }
                }
                None => self
                    .found
                    .push(format!("{}takes only certain words now", said(at))),
            }
        }
    }
}

/// What an address tells with each of its own codes.
fn values(route: &Value) -> Option<&Value> {
    route.pointer("/responses/default/content/application~1problem+json/schema/allOf/1/properties/code/anyOf/1/x-values")
}

fn said(at: &str) -> String {
    if at.is_empty() {
        "what is sent or given ".to_owned()
    } else {
        format!("{at} ")
    }
}

fn object(of: Option<&Value>) -> &Map<String, Value> {
    static NONE: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    of.and_then(Value::as_object).unwrap_or(&NONE)
}
fn list<'a>(of: &'a Value, name: &str) -> &'a [Value] {
    of.get(name).and_then(Value::as_array).map_or(&[], |a| a)
}
fn text<'a>(of: &'a Value, name: &str) -> &'a str {
    of.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// A type by its name, and what it is.
fn resolved<'a>(all: &'a Value, schema: &'a Value) -> (Option<&'a str>, &'a Value) {
    let Some(name) = text(schema, "$ref")
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
    else {
        return (None, schema);
    };
    let there = all.pointer(&format!("/components/schemas/{name}"));
    (Some(name), there.unwrap_or(&Value::Null))
}

/// One of several forms, or the one there is.
fn forms(schema: &Value) -> Vec<&Value> {
    for name in ["anyOf", "oneOf"] {
        let all = list(schema, name);
        if !all.is_empty() {
            return all.iter().flat_map(forms).collect();
        }
    }
    vec![schema]
}

fn kind(schema: &Value) -> &str {
    if schema.get("const").is_some() || schema.get("enum").is_some() {
        return "string";
    }
    match text(schema, "type") {
        "" => "any",
        kind => kind,
    }
}

fn words(schema: &Value) -> Option<Vec<Value>> {
    let one = schema.get("const").map(|one| vec![one.clone()]);
    one.or_else(|| Some(schema.get("enum")?.as_array()?.clone()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn with(body: Value, answer: Value) -> Value {
        json!({
            "paths": {"/api/orders": {"post": {
                "parameters": [{"name": "dry", "in": "query", "schema": {"type": "boolean"}}],
                "requestBody": {"content": {"application/json": {"schema": body}}},
                "responses": {"201": {"content": {"application/json": {"schema": answer}}}, "default": {}}
            }}},
            "components": {"schemas": {"Order": {"type": "object", "required": ["id"], "properties": {
                "id": {"type": "string"}, "state": {"enum": ["open"]}, "along": {"$ref": "#/components/schemas/Order"}
            }}}}
        })
    }
    fn body(required: &[&str], properties: Value) -> Value {
        json!({"type": "object", "required": required, "properties": properties})
    }
    fn order() -> Value {
        json!({"$ref": "#/components/schemas/Order"})
    }

    #[test]
    fn what_is_only_added_breaks_nobody() {
        let old = with(
            body(
                &["name"],
                json!({"name": {"type": "string", "maxLength": 9}}),
            ),
            order(),
        );
        let mut new = with(
            body(
                &["name"],
                json!({"name": {"anyOf": [{"type": "string", "maxLength": 20}, {"type": "null"}]}, "note": {"type": "string"}}),
            ),
            order(),
        );
        new["components"]["schemas"]["Order"]["properties"]["state"] =
            json!({"enum": ["open", "shut"]});
        new["components"]["schemas"]["Order"]["properties"]["more"] = json!({"type": "integer"});
        new["paths"]["/api/more"] = json!({"get": {}});
        assert_eq!(broken(&old, &new), Vec::<String>::new());
        assert_eq!(broken(&old, &old), Vec::<String>::new());
    }

    #[test]
    fn what_a_caller_would_come_to_harm_by_is_said() {
        let old = with(
            body(
                &["name"],
                json!({"name": {"type": "string"}, "kind": {"enum": ["a", "b"]}, "note": {"type": "string"}, "size": {"type": "integer"}}),
            ),
            order(),
        );
        let mut new = with(
            body(
                &["name", "note", "who"],
                json!({"name": {"type": "string", "maxLength": 9}, "kind": {"enum": ["a"]}, "note": {"type": "string"}, "who": {"type": "string"}}),
            ),
            order(),
        );
        let post = &mut new["paths"]["/api/orders"]["post"];
        post["parameters"] =
            json!([{"name": "way", "in": "query", "required": true, "schema": {"type": "string"}}]);
        post["security"] = json!([]);
        let order = &mut new["components"]["schemas"]["Order"];
        order["properties"]["id"] = json!({"anyOf": [{"type": "string"}, {"type": "null"}]});
        order["properties"]["along"] = json!({"type": "string"});
        order["required"] = json!([]);
        let mut found = broken(&old, &new);
        found.sort();
        let at = "POST /api/orders: ";
        let all = [
            "along may be string now",
            "dry is not taken any more",
            "id may be missing now",
            "id may be null now",
            "kind takes no \"b\" any more",
            "name is held to maxLength 9 now",
            "note has to be given now",
            "one has to be signed in for it now",
            "size is gone",
            "way has to be given now",
            "who has to be given now",
        ];
        assert_eq!(found, all.map(|what| format!("{at}{what}")));
    }

    #[test]
    fn an_address_goes_once_it_was_said_that_it_would() {
        let mut old = with(json!({}), json!({}));
        assert_eq!(
            broken(&old, &json!({"paths": {}})),
            ["POST /api/orders is gone"]
        );
        old["paths"]["/api/orders"]["post"]["deprecated"] = true.into();
        assert_eq!(broken(&old, &json!({"paths": {}})), Vec::<String>::new());
    }
}
