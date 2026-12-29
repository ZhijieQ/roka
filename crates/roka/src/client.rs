//! The interface as a client in TypeScript, made of its description: a page that asks for what is not there, or leaves out what is wanted,
//! does not compile. It is one file that needs no other: the types, and below them what sends (`client/runtime.ts`). Or a file for each
//! module, with what is its own, beside the one that has what is Roka's and what sends: another module changes nothing in them.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use anyhow::ensure;
use roka_web::{COMMON, OF_MODULES};
use serde_json::{Map, Value, json};

const RUNTIME: &str = include_str!("client/runtime.ts");

const MADE: &str = "// Made by the command `client` of what the program says of its interface: it is not changed by hand.
";
const HEAD: &str = "
/** The id of a record of this kind. */
export type Id<_Kind extends string> = string;
";

/// What the file calls something that others see, and what it uses of the language: no type of the system can be called so. What it
/// keeps to itself begins with a `$`.
const TAKEN: [&str; 14] = [
    "Api", "Array", "Blob", "Fault", "File", "Id", "Map", "Pending", "Promise", "Record",
    "Refused", "Response", "Values", "WhyNot",
];

/// Which file it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum File<'a> {
    /// Everything.
    Whole,
    /// What is Roka's, and what sends.
    Roka,
    /// What is this module's. The files of the others are where `others` says, with the name of the module for its `*`; Roka's is at `roka`.
    Of {
        module: &'a str,
        others: &'a str,
        roka: &'a str,
    },
}

/// The file as it is being written: what it calls a type depends on whose that is.
struct Writer<'a> {
    file: File<'a>,
    all: &'a Value,
    schemas: &'a Map<String, Value>,
    /// The modules of the system.
    own: &'a [&'a str],
    /// The types that are in the file that has what is Roka's.
    rokas: BTreeSet<&'a str>,
    /// The other modules it speaks of.
    others: RefCell<BTreeSet<String>>,
}

/// The file; none where the module has nothing to say in it. An address whose parameters have a name the client has a use for itself
/// cannot be written.
pub(crate) fn typescript(
    all: &Value,
    settings: &Value,
    own: &[&str],
    file: File<'_>,
) -> anyhow::Result<Option<String>> {
    let schemas = object(all.pointer("/components/schemas"));
    let mut writer = Writer {
        file,
        all,
        schemas,
        own,
        rokas: BTreeSet::new(),
        others: RefCell::default(),
    };
    writer.rokas = writer.of_roka();
    writer.written(settings)
}

impl<'a> Writer<'a> {
    fn written(&self, settings: &Value) -> anyhow::Result<Option<String>> {
        let types = self.types()?;
        let addresses = self.addresses()?;
        let settings = settings.as_array().into_iter().flatten();
        let settings: Vec<_> = settings
            .filter(|one| self.has(text(one, "module")))
            .collect();
        let glances = self.glances();
        let mut set = String::new();
        for one in &settings {
            writeln!(set, "  {one},")?;
        }
        let set = |seen: &str| {
            format!(
                "/** What may be set while the system runs. */\nexport const settings: readonly Omit<{seen}, 'set'>[] = [\n{set}];\n"
            )
        };
        let known = self.known();
        let every = "/** Every address: what it is asked with, what it gives, and the codes of its own it refuses with. */\n";
        let File::Of {
            module,
            others,
            roka,
        } = self.file
        else {
            let glances = match self.file {
                File::Roka if self.of_modules().is_empty() => String::new(),
                File::Roka if object(glances.get("properties")).is_empty() => {
                    "export interface Glances {}\n\n".to_owned()
                }
                File::Roka => {
                    format!("export interface Glances {}\n\n", self.fields(&glances, ""))
                }
                File::Whole | File::Of { .. } => String::new(),
            };
            return Ok(Some(format!(
                "{MADE}{HEAD}{types}\n{every}export interface Api {{\n{addresses}}}\n\n{glances}{}\n{known}\n{RUNTIME}",
                set("SettingSeen")
            )));
        };
        let shown = !object(glances.get("properties")).is_empty();
        let shown = shown.then(|| self.fields(&glances, ""));
        if types.is_empty() && addresses.is_empty() && settings.is_empty() && shown.is_none() {
            return Ok(None);
        }
        let mut to = format!("{MADE}import type * as roka from '{roka}';\n");
        for other in self.others.borrow().iter() {
            writeln!(
                to,
                "import type * as {other} from '{}';",
                others.replace('*', other)
            )?;
        }
        to.push_str(&types);
        let mut more = String::new();
        if !addresses.is_empty() {
            write!(to, "\n{every}interface ${module} {{\n{addresses}}}\n")?;
            writeln!(more, "  interface Api extends ${module} {{}}")?;
        }
        if let Some(shown) = shown {
            write!(to, "\ninterface $glances {shown}\n")?;
            more.push_str("  interface Glances extends $glances {}\n");
        }
        if !more.is_empty() {
            write!(to, "\ndeclare module '{roka}' {{\n{more}}}\n")?;
        }
        write!(to, "\n{}\n{known}", set("roka.SettingSeen"))?;
        Ok(Some(to))
    }

    /// The addresses that have a place in this file.
    fn routes(&self) -> impl Iterator<Item = (&'a str, &'a str, &'a Value)> {
        let all = object(self.all.get("paths")).iter();
        let all = all.flat_map(|(path, methods)| {
            let methods = object(Some(methods)).iter();
            methods.map(move |(method, route)| (path.as_str(), method.as_str(), route))
        });
        all.filter(|(_, _, route)| self.has(whose(route)))
    }

    /// What this module brings has its place in this file.
    fn has(&self, module: Option<&str>) -> bool {
        match self.file {
            File::Whole => true,
            File::Roka => module.is_none_or(|one| !self.own.contains(&one)),
            File::Of { module: its, .. } => module == Some(its),
        }
    }

    fn addresses(&self) -> anyhow::Result<String> {
        let mut to = String::new();
        for (path, method, route) in self.routes() {
            to.push_str(&self.address(&method.to_uppercase(), path, route)?);
        }
        Ok(to)
    }

    /// The types Roka's own addresses speak of, and those that stand beside the fields of any record: the same whatever modules there are.
    fn of_roka(&self) -> BTreeSet<&'a str> {
        let all = object(self.all.get("paths")).values();
        let all = all.flat_map(|methods| object(Some(methods)).values());
        let mut from: Vec<_> = all
            .filter(|route| whose(route).is_none_or(|one| !self.own.contains(&one)))
            .collect();
        let known = COMMON
            .iter()
            .chain(&["AnyCode", "Problem", "SettingSeen", "WhyNot"]);
        let known = known.filter_map(|name| self.schemas.get_key_value(*name));
        let mut found = BTreeSet::new();
        for (name, schema) in known {
            found.insert(name.as_str());
            from.push(schema);
        }
        self.reached(from, found)
    }

    /// All types of no module that these speak of, and those that they speak of.
    fn reached(&self, mut from: Vec<&'a Value>, mut found: BTreeSet<&'a str>) -> BTreeSet<&'a str> {
        while let Some(one) = from.pop() {
            match one {
                Value::Object(all) => {
                    let name = text(one, "$ref").and_then(|to| to.rsplit('/').next());
                    let there = name.and_then(|name| self.schemas.get_key_value(name));
                    if let Some((name, schema)) = there
                        && !name.contains('.')
                        && found.insert(name)
                    {
                        from.push(schema);
                    }
                    from.extend(all.values());
                }
                Value::Array(all) => from.extend(all),
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
            }
        }
        found
    }

    /// The types that have their place in this file.
    fn here(&self) -> BTreeSet<&'a str> {
        let its_own = |name: &str| match self.file {
            File::Whole => true,
            File::Roka => self.rokas.contains(name),
            File::Of { module, .. } => name.split_once('.').is_some_and(|(of, _)| of == module),
        };
        let mut here: BTreeSet<&str> = self.schemas.keys().map(String::as_str).collect();
        here.retain(|name| its_own(name));
        if let File::Of { .. } = self.file {
            let mut from: Vec<_> = self.routes().map(|(_, _, route)| route).collect();
            from.extend(here.iter().filter_map(|name| self.schemas.get(*name)));
            let more = self.reached(from, BTreeSet::new());
            here.extend(more.difference(&self.rokas));
        }
        here
    }

    /// Those, each with the module whose name it goes by here.
    fn types(&self) -> anyhow::Result<String> {
        let here = self.here();
        let mut to = String::new();
        let mut called = BTreeSet::new();
        for (name, schema) in self.schemas {
            // How a refusal looks is said below.
            if !here.contains(name.as_str()) || ["Problem", "WhyNot"].contains(&name.as_str()) {
                continue;
            }
            let (of, title) = name.split_once('.').unwrap_or(("", name));
            ensure!(
                !TAKEN.contains(&title),
                "a type is called {title}, which the client in TypeScript calls something else: #[schema(name = \"…\")] gives it another"
            );
            let (of, within) = if self.file == File::Whole {
                (of, if of.is_empty() { "" } else { "  " })
            } else {
                ensure!(
                    called.insert(title),
                    "two types are called {title}, one of them of no module: #[schema(name = \"…\")] gives one another name"
                );
                ("", "")
            };
            let about = doc(schema, &format!("\n{within}"));
            let is = self.of(schema, within);
            if of.is_empty() {
                write!(to, "\n{about}export type {title} = {is};\n")?;
            } else {
                write!(
                    to,
                    "\nexport namespace {of} {{\n  {about}export type {title} = {is};\n}}\n"
                )?;
            }
        }
        Ok(to)
    }

    /// What a page asks while it runs, where the types are gone: which addresses have a form, and which field of a record is the id of another.
    fn known(&self) -> String {
        let mut forms = String::new();
        for (path, method, route) in self.routes() {
            let form = object(self.all.get("paths")).get(&format!("{path}/form"));
            let form = form.and_then(|form| text(form.get("get")?, "operationId"));
            let of = text(route, "operationId").map(|name| format!("{name}_form"));
            if form.is_some() && form == of.as_deref() {
                let _ = writeln!(forms, "  '{} {path}',", method.to_uppercase());
            }
        }
        let mut named = String::new();
        for (path, method, route) in self.routes() {
            let mut takes = route
                .get("parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            let tells = takes.find(|one| text(one, "name") == Some("tells"));
            let ways = tells.and_then(|one| one.pointer("/schema/enum")?.as_array());
            if method == "get" && ways.is_some_and(|ways| ways.contains(&"names".into())) {
                let _ = writeln!(named, "  '{path}',");
            }
        }
        let mut refs = BTreeMap::new();
        for schema in self
            .here()
            .iter()
            .filter_map(|name| self.schemas.get(*name))
        {
            let fields = object(schema.get("properties"));
            let Some(kind) = fields.get("id").and_then(id_of) else {
                continue;
            };
            let others = fields.iter().filter(|(name, _)| *name != "id");
            refs.extend(
                others.filter_map(|(name, one)| Some((format!("{kind}.{name}"), id_of(one)?))),
            );
        }
        let mut to = String::new();
        for (field, kind) in refs {
            let _ = writeln!(to, "  '{field}': '{kind}',");
        }
        format!(
            "/** The addresses that say at `/form` behind them what has to be filled in. */\nexport const forms: readonly string[] = [\n{forms}];\n\n/** By the kind of a record and the field in it: of what kind it is the id. */\nexport const refs: Readonly<Record<string, string>> = {{\n{to}}};\n\n/** The lists that tell with them what those are called that they name (`tells: 'names'`). */\nexport const named: readonly string[] = [\n{named}];\n"
        )
    }

    /// What is seen at a glance, all of it: each goes by the name of its module and one of its own.
    fn of_modules(&self) -> &'a Map<String, Value> {
        let at = "/paths/~1api~1glances/get/responses/200/content/application~1json/schema/properties/glances/properties";
        object(self.all.pointer(at))
    }
    /// Those of it that have their place in this file.
    fn glances(&self) -> Value {
        let all = self.of_modules().iter();
        let here = all.filter(|(name, _)| self.has(name.split('.').next()));
        let here: Map<_, _> = here.map(|(name, is)| (name.clone(), is.clone())).collect();
        json!({"properties": here})
    }

    /// What this file calls the type.
    fn called(&self, name: &str) -> String {
        match (self.file, name.split_once('.')) {
            (File::Of { module, .. }, Some((of, title))) if of == module => title.to_owned(),
            (File::Of { .. }, Some((of, _))) => {
                self.others.borrow_mut().insert(of.to_owned());
                name.to_owned()
            }
            (File::Of { .. }, None) if self.rokas.contains(name) => format!("roka.{name}"),
            // Roka's file knows of no module.
            (File::Roka, Some(_)) => "unknown".to_owned(),
            _ => name.to_owned(),
        }
    }

    /// One line of the table of addresses.
    fn address(&self, method: &str, path: &str, route: &Value) -> anyhow::Result<String> {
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
                    let is = self.of(is, "      ").replace(" | null", "");
                    ask(name, needed, is, doc(one, ""))?;
                }
                _ => {}
            }
        }
        let sent = object(route.pointer("/requestBody/content"));
        if let Some((kind, content)) = sent.iter().next() {
            let schema = content.get("schema").unwrap_or(&Value::Null);
            let is = if kind == "application/json" {
                self.of(schema, "      ")
            } else {
                "Blob".to_owned()
            };
            let needed =
                method != "POST" || needs_some(schema, self.schemas) || kind != "application/json";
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
                gives.push(self.of(json.get("schema").unwrap_or(&Value::Null), "    "));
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
                writeln!(each, "      {}: {};", key(code), self.of(values, "      "))?;
            }
            format!("\n    tells: {{\n{each}    }};")
        };
        let codes = codes.map_or_else(|| "never".to_owned(), |codes| self.of(codes, ""));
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

    /// The type a schema says; `within`: how far in the line it stands on is.
    fn of(&self, schema: &Value, within: &str) -> String {
        let each = |all: &[Value], by: &str| {
            let mut all: Vec<_> = all.iter().map(|one| self.of(one, within)).collect();
            all.dedup();
            all.join(by)
        };
        if let Some(one) = text(schema, "$ref") {
            return self.called(one.rsplit('/').next().unwrap_or_default());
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
                    self.of(&schema, within)
                };
                types.iter().map(one).collect::<Vec<_>>().join(" | ")
            }
            Some(Value::String(kind)) => match kind.as_str() {
                "string" => match text(schema, "x-of") {
                    Some(kind) if matches!(self.file, File::Of { .. }) => {
                        format!("roka.Id<{kind:?}>")
                    }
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
                    let one = self.of(schema.get("items").unwrap_or(&Value::Null), within);
                    if one.contains(" | ") || one.contains(" & ") {
                        format!("({one})[]")
                    } else {
                        format!("{one}[]")
                    }
                }
                "object" => self.fields(schema, within),
                _ => "unknown".to_owned(),
            },
            _ => "unknown".to_owned(),
        }
    }

    fn fields(&self, schema: &Value, within: &str) -> String {
        if self.file == File::Roka && schema.get(OF_MODULES).is_some() {
            return "Glances".to_owned();
        }
        let all = object(schema.get("properties"));
        if all.is_empty() {
            let each = schema.get("additionalProperties").filter(|a| a.is_object());
            let each = each.map_or_else(|| "unknown".to_owned(), |one| self.of(one, within));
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
            let (about, is) = (doc(one, ""), self.of(one, &further));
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

/// The kind a field is the id of, where it says so.
fn id_of(field: &Value) -> Option<&str> {
    let any = list(field, "anyOf").iter().chain(list(field, "oneOf"));
    text(field, "x-of").or_else(|| any.filter_map(|one| text(one, "x-of")).next())
}

/// The module an address is of.
fn whose(route: &Value) -> Option<&str> {
    list(route, "tags").first().and_then(Value::as_str)
}
