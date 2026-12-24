//! The interface as a client in TypeScript, made of its description: a page that asks for what is not there, or leaves out what is wanted,
//! does not compile. It is one file that needs no other: the types, and below them what sends (`client/runtime.ts`).

use std::fmt::Write as _;

use anyhow::ensure;
use serde_json::{Map, Value};

const RUNTIME: &str = include_str!("client/runtime.ts");

const HEAD: &str = "// Made by the command `client` of what the program says of its interface: it is not changed by hand.

/** The id of a record of this kind. */
export type Id<_Kind extends string> = string;
";

/// What the file calls something that others see, and what it uses of the language: no type of the system can be called so. What it
/// keeps to itself begins with a `$`.
const TAKEN: [&str; 14] = [
    "Api", "Array", "Blob", "Fault", "File", "Id", "Map", "Pending", "Promise", "Record",
    "Refused", "Response", "Values", "WhyNot",
];

/// All of it. An address whose parameters have a name the client has a use for itself cannot be written.
pub(crate) fn typescript(all: &Value) -> anyhow::Result<String> {
    let mut to = HEAD.to_owned();
    let schemas = object(all.pointer("/components/schemas"));
    for (name, schema) in schemas {
        // How a refusal looks is said below.
        if ["Problem", "WhyNot"].contains(&name.as_str()) {
            continue;
        }
        ensure!(
            !TAKEN.contains(&name.as_str()),
            "a type is called {name}, which the client in TypeScript calls something else: #[schema(name = \"…\")] gives it another"
        );
        // Told apart by a number, one would become the other as soon as a third is there.
        let title = text(schema, "title").unwrap_or(name);
        let its_own = name == title || name.strip_suffix("Input") == Some(title);
        ensure!(
            its_own,
            "two types are called {title} and are not the same: #[schema(name = \"…\")] gives one of them another, for a page to know it by"
        );
        write!(
            to,
            "\n{}export type {name} = {};\n",
            doc(schema, "\n"),
            of(schema, "")
        )?;
    }
    to.push_str("\n/** Every address: what it is asked with, what it gives, and the codes of its own it refuses with. */\nexport interface Api {\n");
    for (path, methods) in object(all.get("paths")) {
        for (method, route) in object(Some(methods)) {
            let method = method.to_uppercase();
            to.push_str(&address(&method, path, route, schemas)?);
        }
    }
    to.push_str("}\n\n");
    to.push_str(RUNTIME);
    Ok(to)
}

fn object(of: Option<&Value>) -> &Map<String, Value> {
    static NONE: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    of.and_then(Value::as_object).unwrap_or(&NONE)
}
fn list<'a>(of: &'a Value, name: &str) -> &'a [Value] {
    of.get(name).and_then(Value::as_array).map_or(&[], |a| a)
}
fn text<'a>(of: &'a Value, name: &str) -> Option<&'a str> {
    of.get(name).and_then(Value::as_str)
}

/// One line of the table of addresses.
fn address(
    method: &str,
    path: &str,
    route: &Value,
    schemas: &Map<String, Value>,
) -> anyhow::Result<String> {
    let mut asks: Vec<(String, String)> = Vec::new();
    let mut ask = |name: &str, needed: bool, is: String, about: String| {
        let (at, is) = if needed {
            (key(name), is)
        } else {
            (format!("{}?", key(name)), format!("{is} | undefined"))
        };
        let there = asks.iter().any(|(one, _)| one == name);
        ensure!(
            !there,
            "{method} {path} takes two things called {name}, and a client gives each by its name"
        );
        asks.push((name.to_owned(), format!("      {about}{at}: {is};\n")));
        Ok(())
    };
    for one in list(route, "parameters") {
        let name = text(one, "name").unwrap_or_default();
        let is = one.get("schema").unwrap_or(&Value::Null);
        let needed = one.get("required") == Some(&Value::Bool(true));
        match text(one, "in") {
            Some("header") if name == "If-Match" => {
                let about = "/** The version of the record that was seen: changed since, it is refused (`changed_meanwhile`). */ ";
                ask("saw", false, "number".to_owned(), about.to_owned())?;
            }
            Some("path" | "query") => {
                // What is not asked is left out: an address has no word for none.
                let is = of(is, "      ").replace(" | null", "");
                ask(name, needed, is, doc(one, ""))?;
            }
            _ => {}
        }
    }
    let sent = object(route.pointer("/requestBody/content"));
    if let Some((kind, content)) = sent.iter().next() {
        let schema = content.get("schema").unwrap_or(&Value::Null);
        let is = if kind == "application/json" {
            of(schema, "      ")
        } else {
            "Blob".to_owned()
        };
        let needed = method != "POST" || needs_some(schema, schemas) || kind != "application/json";
        ask("body", needed, is, String::new())?;
    }
    let asks: String = asks.into_iter().map(|(_, line)| line).collect();
    let asks = if asks.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{\n{asks}    }}")
    };

    let answers = object(route.get("responses"));
    let mut gives = Vec::new();
    let mut live = false;
    for (status, answer) in answers.iter().filter(|(status, _)| *status != "default") {
        let content = object(answer.get("content"));
        live |= content.contains_key("text/event-stream");
        if let Some(json) = content.get("application/json") {
            gives.push(of(json.get("schema").unwrap_or(&Value::Null), "    "));
        } else if !content.is_empty() {
            gives.push("File".to_owned());
        } else if status != "204" || answer.get("x-tried").is_none() {
            gives.push("undefined".to_owned());
        }
    }
    let codes = route.pointer("/responses/default/content/application~1problem+json/schema/allOf/1/properties/code/anyOf/1");
    let told = object(codes.and_then(|codes| codes.get("x-values")));
    let tells = if told.is_empty() {
        String::new()
    } else {
        let mut each = String::new();
        for (code, values) in told {
            writeln!(each, "      {}: {};", key(code), of(values, "      "))?;
        }
        format!("\n    tells: {{\n{each}    }};")
    };
    let codes = codes.map_or_else(|| "never".to_owned(), |codes| of(codes, ""));
    let live = if live { "\n    live: true;" } else { "" };
    let name = text(route, "operationId").unwrap_or_default();
    let mut about = format!("{name}.");
    if let Some(said) = text(route, "description") {
        write!(about, " {said}")?;
    }
    if route.get("deprecated") == Some(&Value::Bool(true)) {
        about = format!("@deprecated {about}");
    }
    let gives = gives.join(" | ");
    Ok(format!(
        "  /** {} */\n  '{method} {path}': {{\n    asks: {asks};\n    gives: {gives};\n    refuses: {codes};{tells}{live}\n  }};\n",
        about.replace("*/", "* /")
    ))
}

/// It is an object with a field that has to be there.
fn needs_some(schema: &Value, schemas: &Map<String, Value>) -> bool {
    let named = text(schema, "$ref").and_then(|r| schemas.get(r.rsplit('/').next()?));
    let schema = named.unwrap_or(schema);
    schema.get("properties").is_none() || !list(schema, "required").is_empty()
}

fn doc(of: &Value, behind: &str) -> String {
    text(of, "description").map_or_else(String::new, |said| {
        let said = said.replace("*/", "* /");
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        format!(
            "/** {said} */{}",
            if behind.is_empty() { " " } else { behind }
        )
    })
}

/// A name as an object has it: in quotes where it is no plain word.
fn key(name: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if name.chars().all(plain) && !name.starts_with(|c: char| c.is_ascii_digit()) {
        name.to_owned()
    } else {
        format!("{:?}", name)
    }
}

/// The type a schema says; `within`: how far in the line it stands on is.
fn of(schema: &Value, within: &str) -> String {
    let each = |all: &[Value], by: &str| {
        let mut all: Vec<_> = all.iter().map(|one| of(one, within)).collect();
        all.dedup();
        all.join(by)
    };
    if let Some(one) = text(schema, "$ref") {
        return one.rsplit('/').next().unwrap_or_default().to_owned();
    }
    if let Some(one) = schema.get("const") {
        return one.to_string();
    }
    for (name, by) in [("anyOf", " | "), ("oneOf", " | "), ("allOf", " & ")] {
        let all = list(schema, name);
        if !all.is_empty() {
            return each(all, by);
        }
    }
    let words = list(schema, "enum");
    if !words.is_empty() {
        let words: Vec<_> = words.iter().map(Value::to_string).collect();
        return words.join(" | ");
    }
    match schema.get("type") {
        Some(Value::Array(types)) => {
            let one = |kind: &Value| {
                let mut schema = schema.clone();
                schema["type"] = kind.clone();
                of(&schema, within)
            };
            types.iter().map(one).collect::<Vec<_>>().join(" | ")
        }
        Some(Value::String(kind)) => match kind.as_str() {
            "string" => match text(schema, "x-of") {
                Some(kind) => format!("Id<{kind:?}>"),
                None => "string".to_owned(),
            },
            "integer" | "number" => "number".to_owned(),
            "boolean" => "boolean".to_owned(),
            "null" => "null".to_owned(),
            "array" => {
                let fixed = list(schema, "prefixItems");
                if !fixed.is_empty() {
                    return format!("[{}]", each(fixed, ", "));
                }
                let one = of(schema.get("items").unwrap_or(&Value::Null), within);
                if one.contains(" | ") || one.contains(" & ") {
                    format!("({one})[]")
                } else {
                    format!("{one}[]")
                }
            }
            "object" => fields(schema, within),
            _ => "unknown".to_owned(),
        },
        _ => "unknown".to_owned(),
    }
}

fn fields(schema: &Value, within: &str) -> String {
    let all = object(schema.get("properties"));
    if all.is_empty() {
        let each = schema.get("additionalProperties").filter(|a| a.is_object());
        let each = each.map_or_else(|| "unknown".to_owned(), |one| of(one, within));
        return format!("Record<string, {each}>");
    }
    let needed = list(schema, "required");
    let further = format!("{within}  ");
    let mut to = "{\n".to_owned();
    for (name, one) in all {
        let there = needed.iter().any(|n| n.as_str() == Some(name));
        let maybe = if there {
            ["", ""]
        } else {
            ["?", " | undefined"]
        };
        let (about, is) = (doc(one, ""), of(one, &further));
        let _ = writeln!(
            to,
            "{further}{about}{}{}: {is}{};",
            key(name),
            maybe[0],
            maybe[1]
        );
    }
    to.push_str(within);
    to.push('}');
    to
}
