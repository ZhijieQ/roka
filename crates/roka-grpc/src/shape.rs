//! What there is to call, made from the description of the interface (OpenAPI): one service a module, one method an address that takes
//! and gives JSON, and the messages these take and give.

use std::collections::{BTreeMap, BTreeSet};

use roka_core::__private::EMPTIES;
use serde_json::{Map, Value};

/// Of a message that is asked with: which of its fields are to be emptied.
pub(crate) const EMPTIED: &str = "emptied";
/// The one field of a message where what is told is no object by itself.
const VALUE: &str = "value";
pub(crate) const BODY: &str = "body";

#[derive(Debug, Default)]
pub(crate) struct Shape {
    pub package: String,
    pub services: Vec<Service>,
    pub messages: Vec<Message>,
}

#[derive(Debug)]
pub(crate) struct Service {
    pub name: String,
    pub methods: Vec<Method>,
}

#[derive(Clone, Debug)]
pub(crate) struct Method {
    pub name: String,
    pub about: Option<String>,
    /// The name of the address in the audit: `orders.refund`.
    pub of: String,
    pub verb: String,
    pub path: String,
    pub asks: usize,
    pub gives: usize,
    /// It is answered again whenever that has become another.
    pub live: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Message {
    /// With what it stands in: `Orders.Order`.
    pub name: String,
    pub about: Option<String>,
    pub fields: Vec<Field>,
    pub reserved: BTreeSet<u32>,
    /// Somebody asks with it: what he does not say has to be told from what he says is nothing.
    pub asked: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub name: String,
    /// What it is called in the JSON or in the address.
    pub said: String,
    pub about: Option<String>,
    pub number: u32,
    pub holds: Holds,
    pub many: Many,
    /// It is there whatever it is, so nobody asks whether it is.
    pub always: bool,
    /// It has to be said, if only that there are none.
    pub wanted: bool,
    /// That it is to be empty is another thing than that nothing is said of it.
    pub empties: bool,
    pub place: Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holds {
    Text,
    /// Text that is a JSON.
    Json,
    Bool,
    Int32,
    Int64,
    Double,
    Message(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Many {
    One,
    List,
    /// Each by a name.
    Named,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// Of the JSON.
    Within,
    /// What is told is this and nothing around it.
    Whole,
    Path,
    Query,
    Body,
    Emptied,
}

/// What a schema says of a value.
struct What {
    holds: Holds,
    many: Many,
    nullable: bool,
}

impl What {
    fn one(holds: Holds) -> Self {
        Self {
            holds,
            many: Many::One,
            nullable: false,
        }
    }
}

struct Making<'a> {
    schemas: &'a Map<String, Value>,
    shape: Shape,
    /// The messages of the types that have a name, by that and whether somebody asks with them.
    known: BTreeMap<&'a str, usize>,
    wrong: Vec<String>,
}

/// `modules`: whose addresses are told.
pub(crate) fn of(name: &str, described: &Value, modules: &[&str]) -> Result<Shape, String> {
    let none = Map::new();
    let schemas = described.pointer("/components/schemas");
    let mut making = Making {
        schemas: schemas.and_then(Value::as_object).unwrap_or(&none),
        shape: Shape {
            package: identifier(name).to_lowercase(),
            ..Shape::default()
        },
        known: BTreeMap::new(),
        wrong: Vec::new(),
    };
    let mut services: BTreeMap<usize, Vec<Method>> = BTreeMap::new();
    let paths = described.get("paths").and_then(Value::as_object);
    for (path, methods) in paths.into_iter().flatten() {
        for (verb, operation) in methods.as_object().into_iter().flatten() {
            let Some(name) = text(operation, "operationId") else {
                continue;
            };
            let module = name.split('.').next().unwrap_or_default();
            let Some(at) = modules.iter().position(|one| *one == module) else {
                continue;
            };
            let all = making.methods(name, verb, path, operation);
            services.entry(at).or_default().extend(all);
        }
    }
    for (at, methods) in services {
        let module = modules.get(at).copied().unwrap_or_default();
        making.shape.services.push(Service {
            name: format!("{}Service", pascal(module)),
            methods,
        });
    }
    making.asked_with();
    making.names_fit();
    if making.wrong.is_empty() {
        Ok(making.shape)
    } else {
        Err(making.wrong.join("\n"))
    }
}

impl<'a> Making<'a> {
    /// None for an address that takes or gives what is no JSON: a file, a form of its own.
    fn methods(&mut self, name: &str, verb: &str, path: &str, operation: &'a Value) -> Vec<Method> {
        let (module, rest) = name.split_once('.').unwrap_or((name, name));
        let (within, called) = (pascal(module), pascal(rest));
        let taken = operation.pointer("/requestBody/content");
        let body = taken.and_then(|all| all.pointer("/application~1json/schema"));
        if taken.is_some() && body.is_none() {
            return Vec::new();
        }
        let answers = operation.get("responses").and_then(Value::as_object);
        let mut answers = answers.into_iter().flatten();
        let done = answers.find(|(status, one)| {
            status.starts_with('2') && (*status != "204" || one.get("x-tried").is_none())
        });
        let content = done.and_then(|(_, one)| one.get("content"));
        let answer = content.and_then(|all| all.pointer("/application~1json/schema"));
        if content.is_some() && answer.is_none() {
            return Vec::new();
        }
        let offers = |kind: &str| content.is_some_and(|all| all.get(kind).is_some());
        // A list that can be put into groups says two answers: that of the records themselves is the one given here.
        let grouped = answer.is_some_and(|one| one.pointer("/anyOf/1/properties/groups").is_some());
        let answer = answer.map(|one| match one.pointer("/anyOf/0") {
            Some(records) if grouped => records,
            _ => one,
        });
        let mut left_out: Vec<&str> = Vec::new();
        if grouped {
            left_out.extend(["group", "each"]);
        }
        if offers("text/csv") {
            left_out.push("columns");
        }
        let live = offers("text/event-stream");
        let asks = self.asks(
            format!("{within}.{called}Request"),
            operation,
            &left_out,
            body,
        );
        let gives = self.gives(format!("{within}.{called}Response"), answer);
        let one = Method {
            name: called.clone(),
            about: said_with(operation),
            of: name.to_owned(),
            verb: verb.to_uppercase(),
            path: path.to_owned(),
            asks,
            gives,
            live: false,
        };
        let again = live.then(|| Method {
            name: format!("{called}Live"),
            about: Some(format!(
                "What {called} answers, and that again whenever it has become another."
            )),
            live: true,
            ..one.clone()
        });
        std::iter::once(one).chain(again).collect()
    }

    fn message(&mut self, name: String, about: Option<&str>) -> usize {
        self.shape.messages.push(Message {
            name,
            about: about.map(str::to_owned),
            ..Message::default()
        });
        self.shape.messages.len() - 1
    }

    fn put(&mut self, to: usize, fields: Vec<Field>) {
        if let Some(message) = self.shape.messages.get_mut(to) {
            message.fields = fields;
        }
    }

    fn asks(
        &mut self,
        name: String,
        operation: &'a Value,
        left_out: &[&str],
        body: Option<&'a Value>,
    ) -> usize {
        let it = self.message(name.clone(), None);
        let parameters = operation.get("parameters").and_then(Value::as_array);
        let mut fields: Vec<Field> = Vec::new();
        for one in parameters.into_iter().flatten() {
            let place = match text(one, "in") {
                Some("path") => Place::Path,
                Some("query") => Place::Query,
                _ => continue,
            };
            let said = text(one, "name").unwrap_or_default();
            if place == Place::Query && left_out.contains(&said) {
                continue;
            }
            let schema = one.get("schema").unwrap_or(&Value::Null);
            let mut field = self.field(&name, said, schema, false, place);
            // In an address stands text and nothing within it.
            if matches!(field.holds, Holds::Message(_)) || field.many == Many::Named {
                (field.holds, field.many) = (Holds::Text, Many::One);
            }
            if let Some(about) = text(one, "description") {
                field.about = Some(about.to_owned());
            }
            if fields.iter().any(|other| other.name == field.name) {
                field.name = format!("query_{}", field.name);
            }
            fields.push(field);
        }
        if let Some(body) = body {
            fields.push(self.field(&name, BODY, body, false, Place::Body));
        }
        self.put(it, fields);
        it
    }

    fn gives(&mut self, name: String, answer: Option<&'a Value>) -> usize {
        let Some(answer) = answer else {
            return self.message(name, None);
        };
        if self.is_object(answer)
            && let Holds::Message(it) = self.what(&name, answer).holds
        {
            return it;
        }
        let it = self.message(name.clone(), None);
        let field = self.field(&name, VALUE, answer, true, Place::Whole);
        self.put(it, vec![field]);
        it
    }

    fn field(
        &mut self,
        within: &str,
        said: &str,
        schema: &'a Value,
        there: bool,
        place: Place,
    ) -> Field {
        let what = self.what(&format!("{within}{}", pascal(said)), schema);
        Field {
            name: identifier(said),
            said: said.to_owned(),
            about: about(schema),
            number: 0,
            holds: what.holds,
            many: what.many,
            always: there && !what.nullable,
            wanted: there,
            empties: schema.get(EMPTIES).is_some() || (!there && what.many == Many::List),
            place,
        }
    }

    /// `name`: what a message is called that has none of its own.
    fn what(&mut self, name: &str, schema: &'a Value) -> What {
        if let Some(to) = text(schema, "$ref") {
            let to = to.rsplit('/').next().unwrap_or(to);
            return self.named(to);
        }
        let any = schema.get("anyOf").and_then(Value::as_array);
        if let Some(any) = any {
            let is_null = |one: &&Value| text(one, "type") == Some("null");
            let nullable = any.iter().any(|one| is_null(&one));
            let some: Vec<_> = any.iter().filter(|one| !is_null(one)).collect();
            let mut what = match some.as_slice() {
                [one] => self.what(name, one),
                some => self.any_of(name, some),
            };
            what.nullable |= nullable;
            return what;
        }
        What::one(match text(schema, "type") {
            Some("string") => Holds::Text,
            Some("boolean") => Holds::Bool,
            Some("integer") if text(schema, "format") == Some("int32") => Holds::Int32,
            Some("integer") => Holds::Int64,
            Some("number") => Holds::Double,
            Some("array") => return self.each(name, schema.get("items"), Many::List),
            Some("object") => {
                if let Some(fields) = schema.get("properties").and_then(Value::as_object) {
                    let it = self.message(name.to_owned(), text(schema, "description"));
                    self.object(it, name, fields, &required(schema));
                    Holds::Message(it)
                } else {
                    let of = schema.get("additionalProperties");
                    let of = of.filter(|of| of.as_object().is_some_and(|of| !of.is_empty()));
                    return self.each(name, of, Many::Named);
                }
            }
            _ => Holds::Json,
        })
    }

    /// Many of what each is one of and never nothing; anything else that is many is told as JSON.
    fn each(&mut self, name: &str, each: Option<&'a Value>, many: Many) -> What {
        let Some(each) = each else {
            return What::one(Holds::Json);
        };
        if !self.is_object(each) && !self.is_word(each) {
            return What::one(Holds::Json);
        }
        What {
            many,
            ..self.what(name, each)
        }
    }

    fn behind(&self, schema: &'a Value) -> &'a Value {
        let to = text(schema, "$ref").and_then(|to| to.rsplit('/').next());
        to.map_or(schema, |to| self.schemas.get(to).unwrap_or(&Value::Null))
    }

    fn is_word(&self, schema: &'a Value) -> bool {
        let words = ["string", "boolean", "integer", "number"];
        text(self.behind(schema), "type").is_some_and(|one| words.contains(&one))
    }

    fn is_object(&self, schema: &'a Value) -> bool {
        let schema = self.behind(schema);
        let any = schema.get("anyOf").and_then(Value::as_array);
        let any: Option<Vec<_>> = any.map(|any| any.iter().collect());
        schema.get("properties").is_some() || any.is_some_and(|any| self.merged(&any).is_some())
    }

    /// The fields any of these objects has, with whether all have it; none where they are no objects, or do not go together.
    fn merged(&self, some: &[&'a Value]) -> Option<Vec<(&'a str, &'a Value, bool)>> {
        let mut all: Vec<(&str, &Value, usize)> = Vec::new();
        for one in some {
            let one = self.behind(one);
            let required = required(one);
            for (said, schema) in one.get("properties")?.as_object()? {
                let there = usize::from(required.contains(said.as_str()));
                match all.iter_mut().find(|(before, ..)| before == said) {
                    Some((_, before, times)) if *before == schema => *times += there,
                    Some(_) => return None,
                    None => all.push((said, schema, there)),
                }
            }
        }
        let all = all.into_iter();
        Some(
            all.map(|(said, schema, times)| (said, schema, times == some.len()))
                .collect(),
        )
    }

    fn named(&mut self, name: &'a str) -> What {
        if let Some(known) = self.known.get(name) {
            return What::one(Holds::Message(*known));
        }
        let Some(schema) = self.schemas.get(name) else {
            return What::one(Holds::Json);
        };
        let called = match name.rsplit_once('.') {
            Some((module, own)) => format!("{}.{}", pascal(module), pascal(own)),
            None => pascal(name),
        };
        let Some(fields) = schema.get("properties").and_then(Value::as_object) else {
            return self.what(&called, schema);
        };
        // Known before its fields are: one of them may be of its own kind.
        let it = self.message(called.clone(), text(schema, "description"));
        self.known.insert(name, it);
        self.object(it, &called, fields, &required(schema));
        What::one(Holds::Message(it))
    }

    fn object(
        &mut self,
        it: usize,
        name: &str,
        fields: &'a Map<String, Value>,
        required: &BTreeSet<&str>,
    ) {
        let fields = fields.iter().map(|(said, schema)| {
            let there = required.contains(said.as_str());
            self.field(name, said, schema, there, Place::Within)
        });
        let fields = fields.collect();
        self.put(it, fields);
    }

    /// One of several kinds of object: one message with what any of them has.
    fn any_of(&mut self, name: &str, some: &[&'a Value]) -> What {
        let Some(all) = self.merged(some) else {
            return What::one(Holds::Json);
        };
        let it = self.message(name.to_owned(), None);
        let fields = all.into_iter();
        let fields = fields
            .map(|(said, schema, there)| self.field(name, said, schema, there, Place::Within));
        let fields = fields.collect();
        self.put(it, fields);
        What::one(Holds::Message(it))
    }

    /// Of all that is asked with, also deep within, it is told what was said; and what may be emptied is named.
    fn asked_with(&mut self) {
        let methods = self.shape.services.iter().flat_map(|one| &one.methods);
        let mut next: Vec<_> = methods.map(|one| one.asks).collect();
        while let Some(it) = next.pop() {
            let Some(message) = self.shape.messages.get_mut(it) else {
                continue;
            };
            if std::mem::replace(&mut message.asked, true) {
                continue;
            }
            let mut may_be_emptied = false;
            for field in &mut message.fields {
                field.always = false;
                if let Holds::Message(within) = field.holds {
                    next.push(within);
                }
                may_be_emptied |= field.place == Place::Within && field.empties;
            }
            if may_be_emptied {
                message.fields.push(Field {
                    name: EMPTIED.to_owned(),
                    said: EMPTIED.to_owned(),
                    about: Some("The names of the fields that are to be empty: one that is neither given nor named here stays as it is.".to_owned()),
                    number: 0,
                    holds: Holds::Text,
                    many: Many::List,
                    always: false,
                    wanted: false,
                    empties: false,
                    place: Place::Emptied,
                });
            }
        }
    }

    fn names_fit(&mut self) {
        let mut there = BTreeSet::new();
        for message in &self.shape.messages {
            if let Some((within, own)) = message.name.rsplit_once('.')
                && within == own
            {
                self.wrong.push(format!(
                    "a type of a module is called as the module, {own}: #[schema(name = \"…\")] gives it another name"
                ));
            }
            if !there.insert(message.name.as_str()) {
                let why = format!(
                    "two messages would be called {}: #[schema(name = \"…\")] or Route::named gives one of them a name of its own",
                    message.name
                );
                self.wrong.push(why);
            }
            let mut fields = BTreeSet::new();
            for field in &message.fields {
                if !fields.insert(field.name.as_str()) {
                    let why = format!(
                        "two fields of {} would be called {}",
                        message.name, field.name
                    );
                    self.wrong.push(why);
                }
            }
        }
    }
}

fn text<'v>(of: &'v Value, name: &str) -> Option<&'v str> {
    of.get(name).and_then(Value::as_str)
}

/// What is said of a field; of a choice, what there is to choose from.
fn about(schema: &Value) -> Option<String> {
    let choice = schema
        .get("enum")
        .or_else(|| schema.pointer("/anyOf/0/enum"));
    let choice = choice.and_then(Value::as_array).map(|all| {
        let all: Vec<_> = all.iter().filter_map(Value::as_str).collect();
        format!("One of: {}.", all.join(", "))
    });
    let said = text(schema, "description").map(str::to_owned);
    let both: Vec<_> = said.into_iter().chain(choice).collect();
    (!both.is_empty()).then(|| both.join(" "))
}

/// What is said of an address, and what goes with a call beside its message.
fn said_with(operation: &Value) -> Option<String> {
    let parameters = operation.get("parameters").and_then(Value::as_array);
    let headers = parameters.into_iter().flatten().filter_map(|one| {
        let name = text(one, "name").filter(|_| text(one, "in") == Some("header"))?;
        let needed = one.get("required") == Some(&Value::Bool(true));
        let needed = if needed { " (needed)" } else { "" };
        Some(format!("{}{needed}", name.to_lowercase()))
    });
    let headers: Vec<_> = headers.collect();
    let headers = (!headers.is_empty()).then(|| format!("Metadata: {}.", headers.join(", ")));
    let said = text(operation, "description").map(str::to_owned);
    let both: Vec<_> = said.into_iter().chain(headers).collect();
    (!both.is_empty()).then(|| both.join("\n"))
}

fn required(schema: &Value) -> BTreeSet<&str> {
    let all = schema.get("required").and_then(Value::as_array);
    all.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// `by_status` and `by-status` are `ByStatus`.
pub(crate) fn pascal(name: &str) -> String {
    let parts = name.split(|c: char| !c.is_ascii_alphanumeric());
    let each = parts.filter_map(|part| {
        let mut all = part.chars();
        let first = all.next()?.to_ascii_uppercase();
        Some(std::iter::once(first).chain(all).collect::<String>())
    });
    let all: String = each.collect();
    match all.chars().next() {
        Some(first) if !first.is_ascii_digit() => all,
        _ => format!("N{all}"),
    }
}

fn identifier(name: &str) -> String {
    let plain = name.chars().map(|c| match c {
        c if c.is_ascii_alphanumeric() => c,
        _ => '_',
    });
    let plain: String = plain.collect();
    if plain.starts_with(|c: char| c.is_ascii_digit()) {
        format!("n{plain}")
    } else {
        plain
    }
}
