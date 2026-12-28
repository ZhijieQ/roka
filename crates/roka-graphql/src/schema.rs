//! What can be asked for: worked out of the addresses there are, when the program starts. Nothing is said for it that they do not say.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use roka_core::{Access, Context};
use roka_web::{Endpoint, Rows, Server};
use serde_json::Value;

/// One of [`Schema::types`].
pub type Type = usize;

pub struct Schema {
    pub types: Vec<Typed>,
    pub query: Type,
    /// What `@include` and `@skip` take: `Boolean!`.
    pub condition: Of,
    by_name: HashMap<String, Type>,
}

pub struct Typed {
    pub name: String,
    pub about: String,
    pub is: Is,
}

pub enum Is {
    Scalar,
    /// One of these words.
    Words(Vec<String>),
    Object(Vec<Field>),
}

/// A type where it stands: whether there are several, and whether something is there in any case.
#[derive(Clone, Debug, PartialEq)]
pub enum Of {
    Named(Type),
    List(Box<Self>),
    Always(Box<Self>),
}

pub struct Field {
    pub name: String,
    pub about: String,
    pub arguments: Vec<Argument>,
    pub of: Of,
    pub from: From,
}

pub struct Argument {
    pub name: String,
    pub about: String,
    pub of: Of,
    /// It stands in the address, not behind the question mark.
    pub in_path: bool,
}

/// Where a field comes from.
#[derive(Clone)]
pub enum From {
    /// It stands in the answer.
    Answer,
    /// The answer of an address.
    Address(Arc<Endpoint>),
    /// The record whose id this field beside it says, or the one named in it: of the list of its kind.
    One { by: String, list: Arc<Endpoint> },
    /// Those of a list that name the record it stands in by this field.
    Many { by: String, list: Arc<Endpoint> },
    /// What belongs to the record it stands in.
    Rows {
        rows: Arc<Rows>,
        list: Arc<Endpoint>,
    },
}

/// What a list is asked with that has no place in a question, for the question says it another way.
const BY_THE_WAY: [&str; 3] = ["columns", "group", "each"];
/// And where it is asked for many records at once.
const BY_PAGES: [&str; 7] = [
    "page",
    "page_size",
    "count",
    "limit",
    "cursor",
    "around",
    "id",
];

/// Values that are given as they stand. A type of a system that is called as one of them gets another name.
const SCALARS: [(&str, &str); 12] = [
    ("ID", ""),
    ("String", ""),
    ("Int", ""),
    ("Float", ""),
    ("Boolean", ""),
    ("Long", "A whole number of up to 64 bits."),
    (
        "Decimal",
        "A decimal as text, exactly as it is written: \"12.50\".",
    ),
    ("DateTime", "A moment: 2026-03-01T08:30:00Z."),
    ("Date", "A day: 2026-03-01."),
    (
        "LocalDateTime",
        "A day and a time of it, wherever that is: 2026-03-01T08:30:00.",
    ),
    ("LocalTime", "A time of the day: 08:30:00."),
    (
        "JSON",
        "Any JSON: it is given as it stands, and nothing of it can be chosen.",
    ),
];

impl Of {
    pub fn named(&self) -> Type {
        match self {
            Self::Named(of) => *of,
            Self::List(of) | Self::Always(of) => of.named(),
        }
    }
    fn always(self) -> Self {
        match self {
            Self::Always(_) => self,
            Self::Named(_) | Self::List(_) => Self::Always(Box::new(self)),
        }
    }
    fn maybe(self) -> Self {
        match self {
            Self::Always(of) => *of,
            Self::Named(_) | Self::List(_) => self,
        }
    }
    fn all(self) -> Self {
        Self::List(Box::new(self.always()))
    }
}

impl Schema {
    pub fn of(server: &Server, cx: &Context) -> Self {
        let mut making = Making {
            schema: Self {
                types: Vec::new(),
                query: 0,
                condition: Of::Named(0),
                by_name: HashMap::new(),
            },
            made: HashMap::new(),
            objects: Vec::new(),
            records: Vec::new(),
        };
        making.all(server, cx);
        making.schema
    }

    pub fn typed(&self, of: Type) -> &Typed {
        &self.types[of]
    }
    pub fn called(&self, name: &str) -> Option<Type> {
        self.by_name.get(name).copied()
    }
    pub fn fields(&self, of: Type) -> &[Field] {
        match &self.types[of].is {
            Is::Object(fields) => fields,
            Is::Scalar | Is::Words(_) => &[],
        }
    }
    /// As it is written in a question: `[Order!]!`.
    pub fn written(&self, of: &Of) -> String {
        match of {
            Of::Named(of) => self.types[*of].name.clone(),
            Of::List(of) => format!("[{}]", self.written(of)),
            Of::Always(of) => format!("{}!", self.written(of)),
        }
    }
}

struct Making {
    schema: Schema,
    /// The types made so far, by what they are.
    made: HashMap<String, Type>,
    /// What those of them with fields were made of.
    objects: Vec<(Type, Value)>,
    /// The types that stand for a record of a kind: they have its id.
    records: Vec<(Type, String)>,
}

/// How far an address is open: what many may ask is taken before what few may.
fn open(at: &Endpoint) -> u8 {
    match at.access() {
        Access::Public => 0,
        Access::SignedIn => 1,
        Access::Needs(_) => 2,
    }
}

impl Making {
    fn all(&mut self, server: &Server, cx: &Context) {
        for (name, about) in SCALARS {
            self.typed(name, about, Is::Scalar);
        }
        self.schema.condition = Of::Named(self.scalar("Boolean")).always();
        let query = self.typed(
            "Query",
            "What can be asked for: each is an address that reads.",
            Is::Object(Vec::new()),
        );
        self.schema.query = query;
        // A question within a question would be reckoned by nobody.
        let others = |at: &&Arc<Endpoint>| {
            at.may_be_a_part() && ![crate::AT, crate::TOLD_AT].contains(&at.path())
        };
        let all: Vec<_> = server.endpoints().iter().filter(others).collect();
        // Of several lists of a kind that is asked which most may ask: the kind's own rule says of which records anyway.
        let mut lists: BTreeMap<&str, &Arc<Endpoint>> = BTreeMap::new();
        for at in &all {
            let bare = !at.path().contains('{');
            if let Some(kind) = at.lists().filter(|_| bare) {
                let there = lists.entry(kind).or_insert(at);
                if open(at) < open(there) {
                    *there = at;
                }
            }
        }
        let mut names: HashMap<*const Endpoint, String> = HashMap::new();
        let mut fields: Vec<Field> = Vec::new();
        for at in &all {
            let name = self.free(&fields, &called(at, &lists), at.name());
            names.insert(Arc::as_ptr(at), name.clone());
            // One that comes to nothing leaves the others as they are.
            let of = self.answer(at, &pascal(&name)).maybe();
            let arguments = self.arguments(at, &name, &BY_THE_WAY);
            fields.push(Field {
                about: about(at),
                name,
                arguments,
                of,
                from: From::Address((*at).clone()),
            });
        }
        let row_of: HashMap<&str, Type> = lists
            .iter()
            .filter_map(|(kind, at)| {
                let field = fields
                    .iter()
                    .find(|one| matches!(&one.from, From::Address(it) if Arc::ptr_eq(it, at)))?;
                let mut data = self.schema.fields(field.of.named()).iter();
                Some((*kind, data.find(|one| one.name == "data")?.of.named()))
            })
            .collect();
        self.forward(&lists, &row_of);
        self.back(&all, cx, &names, &row_of);
        self.rows(server, &lists);
        self.schema.types[query].is = Is::Object(fields);
    }

    /// From what names a record to that record.
    fn forward(&mut self, lists: &BTreeMap<&str, &Arc<Endpoint>>, row_of: &HashMap<&str, Type>) {
        for (of, by, kind, named) in self.pointing() {
            let (Some(list), Some(row)) = (lists.get(kind.as_str()), row_of.get(kind.as_str()))
            else {
                continue;
            };
            let name = match by.strip_suffix("_id") {
                _ if named => "record".to_owned(),
                Some(name) if !name.is_empty() => name.to_owned(),
                _ => format!("{by}_record"),
            };
            let about = format!("The {kind} itself, where the caller sees it.");
            let from = From::One {
                by,
                list: (*list).clone(),
            };
            self.adds(of, name, about, Vec::new(), Of::Named(*row), from);
        }
    }

    /// Each field that holds the id of a record: whose field it is, its name, the kind, and whether it stands in what names the record.
    fn pointing(&self) -> Vec<(Type, String, String, bool)> {
        let mut all = Vec::new();
        for (of, schema) in &self.objects {
            let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
                continue;
            };
            let names = is_named(schema);
            for (name, one) in properties {
                let of_kind = some(one).0.get("x-of").and_then(Value::as_str);
                let Some(kind) = of_kind.filter(|_| names || name != "id") else {
                    continue;
                };
                all.push((*of, name.clone(), kind.to_owned(), names));
            }
        }
        all
    }

    /// From a record to those of a list that name it: of each list that can be put into groups by the field that does.
    fn back(
        &mut self,
        all: &[&Arc<Endpoint>],
        cx: &Context,
        names: &HashMap<*const Endpoint, String>,
        row_of: &HashMap<&str, Type>,
    ) {
        for at in all.iter().filter(|at| !at.path().contains('{')) {
            let Some(kind) = at.lists().and_then(|kind| cx.kinds.get(kind)) else {
                continue;
            };
            let Some(row) = row_of.get(kind.name) else {
                continue;
            };
            let groups = at.parameters().iter().find(|p| p["name"] == "group");
            let groups = groups.and_then(|p| p["schema"]["enum"].as_array());
            for by in groups.into_iter().flatten().filter_map(Value::as_str) {
                let mut points = (kind.points)().iter();
                let to = points
                    .find(|one| one.field == by)
                    .and_then(|one| cx.kinds.of_type(one.to));
                let (Some(to), Some(name)) = (to, names.get(&Arc::as_ptr(at))) else {
                    continue;
                };
                let records: Vec<Type> = self.of_kind(to.name).collect();
                if records.is_empty() {
                    continue;
                }
                let left_out = [&BY_THE_WAY[..], &BY_PAGES[..], &[by]].concat();
                let some = self.some_of(*row);
                for of in records {
                    let mut arguments = self.arguments(at, name, &left_out);
                    arguments.push(Argument {
                        name: "limit".to_owned(),
                        about: "How many of each, 5 where nothing is said and 200 at most."
                            .to_owned(),
                        of: Of::Named(self.scalar("Int")),
                        in_path: false,
                    });
                    let taken = self
                        .schema
                        .fields(of)
                        .iter()
                        .any(|field| field.name == *name);
                    let name = if taken {
                        format!("{name}_by_{by}")
                    } else {
                        name.clone()
                    };
                    let about = format!(
                        "Those that name it as their {by}, the first of them as they are ordered."
                    );
                    let from = From::Many {
                        by: by.to_owned(),
                        list: (*at).clone(),
                    };
                    self.adds(of, name, about, arguments, some.clone(), from);
                }
            }
        }
    }

    /// The rows that belong to each record.
    fn rows(&mut self, server: &Server, lists: &BTreeMap<&str, &Arc<Endpoint>>) {
        for rows in server.rows() {
            let Some(list) = lists.get(rows.of) else {
                continue;
            };
            let of = self.object(&rows.schema, &pascal(rows.name)).always();
            for record in self.of_kind(rows.of).collect::<Vec<_>>() {
                let from = From::Rows {
                    rows: Arc::new(rows.clone()),
                    list: (*list).clone(),
                };
                let about = "What belongs to it.".to_owned();
                self.adds(
                    record,
                    rows.name.to_owned(),
                    about,
                    Vec::new(),
                    of.clone().all(),
                    from,
                );
            }
        }
    }

    fn of_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = Type> + 'a {
        let all = self.records.iter().filter(move |(_, of)| of == kind);
        all.map(|(of, _)| *of)
    }

    /// One field more of a type, where it has none called so.
    fn adds(
        &mut self,
        to: Type,
        name: String,
        about: String,
        arguments: Vec<Argument>,
        of: Of,
        from: From,
    ) {
        if let Is::Object(fields) = &mut self.schema.types[to].is
            && fields.iter().all(|field| field.name != name)
        {
            fields.push(Field {
                name,
                about,
                arguments,
                of,
                from,
            });
        }
    }

    /// The first few of many, and how many there are.
    fn some_of(&mut self, row: Type) -> Of {
        let name = format!("{}Some", self.schema.types[row].name);
        if let Some(there) = self.schema.called(&name) {
            return Of::Named(there);
        }
        let boolean = self.scalar("Boolean");
        let field = |name: &str, about: &str, of: Of| Field {
            name: name.to_owned(),
            about: about.to_owned(),
            arguments: Vec::new(),
            of,
            from: From::Answer,
        };
        let fields = vec![
            field("data", "", Of::Named(row).all().always()),
            field(
                "total",
                "Counted no further than 1000.",
                Of::Named(self.scalar("Int")).always(),
            ),
            field("total_is_capped", "", Of::Named(boolean).always()),
        ];
        Of::Named(self.typed(
            &name,
            "The first few of those that belong together, and how many there are.",
            Is::Object(fields),
        ))
    }

    /// A name no field of these has yet.
    fn free(&self, fields: &[Field], name: &str, operation: &str) -> String {
        let there = |name: &str| fields.iter().any(|one| one.name == name);
        let other = plain(operation);
        [name.to_owned(), other.clone()]
            .into_iter()
            .chain((2..).map(|nth| format!("{other}_{nth}")))
            .find(|name| !there(name))
            .unwrap_or(other)
    }

    fn typed(&mut self, name: &str, about: &str, is: Is) -> Type {
        let names = std::iter::once(name.to_owned()).chain((2..).map(|nth| format!("{name}{nth}")));
        let mut free = names.filter(|name| !self.schema.by_name.contains_key(name));
        let name = free.next().unwrap_or_default();
        let of = self.schema.types.len();
        self.schema.by_name.insert(name.clone(), of);
        self.schema.types.push(Typed {
            name,
            about: about.to_owned(),
            is,
        });
        of
    }
    /// One of [`SCALARS`].
    fn scalar(&self, name: &str) -> Type {
        self.schema.called(name).unwrap_or_default()
    }

    fn answer(&mut self, at: &Endpoint, name: &str) -> Of {
        let Some(mut schema) = at.answers() else {
            return Of::Named(self.scalar("JSON"));
        };
        // One that can be put into groups says two answers: that by pages is the one asked for here.
        if at.lists().is_some()
            && let Some(page) = schema.pointer("/anyOf/0")
        {
            schema = page;
        }
        self.object(schema, name)
    }

    /// The type of what this schema describes; `name` is what it is called where it says no name of its own.
    fn object(&mut self, schema: &Value, name: &str) -> Of {
        let (schema, maybe) = some(schema);
        let of = self.present(schema, name);
        if maybe { of } else { of.always() }
    }

    fn present(&mut self, schema: &Value, name: &str) -> Of {
        if let Some(words) = schema.get("enum").and_then(Value::as_array) {
            let words: Option<Vec<_>> = words
                .iter()
                .map(|word| {
                    word.as_str()
                        .filter(|word| is_name(word))
                        .map(str::to_owned)
                })
                .collect();
            return Of::Named(match words {
                Some(words) if !words.is_empty() => {
                    self.once(schema, name, |_, _| Is::Words(words))
                }
                _ => self.scalar("String"),
            });
        }
        let format = schema.get("format").and_then(Value::as_str);
        let of = match schema.get("type").and_then(Value::as_str) {
            Some("string") => match format {
                Some("uuid") => self.scalar("ID"),
                Some("date-time") => self.scalar("DateTime"),
                Some("date") => self.scalar("Date"),
                Some("local-date-time") => self.scalar("LocalDateTime"),
                Some("local-time") => self.scalar("LocalTime"),
                Some("decimal" | "rate") => self.scalar("Decimal"),
                _ => self.scalar("String"),
            },
            Some("integer") => match format {
                Some("int16" | "int32") => self.scalar("Int"),
                _ => self.scalar("Long"),
            },
            Some("number") => self.scalar("Float"),
            Some("boolean") => self.scalar("Boolean"),
            Some("array") => {
                let inner = match schema.get("items") {
                    Some(items) => self.object(items, name),
                    None => Of::Named(self.scalar("JSON")),
                };
                return Of::List(Box::new(inner));
            }
            Some("object")
                if schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_some_and(|all| !all.is_empty() && all.keys().all(|name| is_name(name))) =>
            {
                self.once(schema, name, |making, name| {
                    Is::Object(making.fields(schema, name))
                })
            }
            _ => self.scalar("JSON"),
        };
        Of::Named(of)
    }

    fn fields(&mut self, schema: &Value, of: &str) -> Vec<Field> {
        let needed = schema.get("required").and_then(Value::as_array);
        let needed: Vec<&str> = needed
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let properties = schema.get("properties").and_then(Value::as_object);
        let mut all = Vec::new();
        for (name, one) in properties.into_iter().flatten() {
            let typed = self.object(one, &format!("{of}{}", pascal(name)));
            let typed = match needed.contains(&name.as_str()) {
                true => typed,
                false => typed.maybe(),
            };
            let said = ["x-about", "description"]
                .iter()
                .find_map(|key| one.get(key)?.as_str());
            all.push(Field {
                name: name.clone(),
                about: said.unwrap_or_default().to_owned(),
                arguments: Vec::new(),
                of: typed,
                from: From::Answer,
            });
        }
        all
    }

    /// The type of this schema, made the first time it is met. Two that differ and are called the same are told apart by the module.
    fn once(&mut self, schema: &Value, name: &str, is: impl FnOnce(&mut Self, &str) -> Is) -> Type {
        let mut same = schema.clone();
        if let Some(all) = same.as_object_mut() {
            all.remove("x-about");
            all.remove("x-amount");
        }
        let title = schema.get("title").and_then(Value::as_str);
        // What has no name is another wherever it stands.
        let key = match title {
            Some(_) => same.to_string(),
            None => {
                same["title"] = name.into();
                same.to_string()
            }
        };
        if let Some(there) = self.made.get(&key) {
            return *there;
        }
        let mut name = plain(title.unwrap_or(name));
        let module = schema
            .get("x-in")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if self.schema.by_name.contains_key(&name)
            && let Some(module) = module
                .rsplit("::")
                .next()
                .filter(|module| !module.is_empty())
        {
            name = format!("{}{name}", pascal(module));
        }
        let is = is(self, &name);
        let about = schema
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let of = self.typed(&name, about, is);
        self.made.insert(key, of);
        if schema.get("properties").is_some() {
            self.objects.push((of, schema.clone()));
        }
        let id = schema
            .pointer("/properties/id/x-of")
            .and_then(Value::as_str);
        if let Some(kind) = id.filter(|_| !is_named(schema)) {
            self.records.push((of, kind.to_owned()));
        }
        of
    }

    fn arguments(&mut self, at: &Endpoint, name: &str, left_out: &[&str]) -> Vec<Argument> {
        let mut all = Vec::new();
        for one in at.parameters() {
            let place = one["in"].as_str().unwrap_or_default();
            let called = one["name"].as_str().unwrap_or_default();
            if !["path", "query"].contains(&place) || !is_name(called) || left_out.contains(&called)
            {
                continue;
            }
            // Whatever it is, it is said in words there: what has parts of its own is said as they are written.
            let schema = some(&one["schema"]).0;
            let whole = schema["type"] == "integer" && schema.get("format").is_none();
            let of = match self.present(schema, &format!("{}{}", pascal(name), pascal(called))) {
                Of::Named(_) if whole => Of::Named(self.scalar("Int")),
                Of::Named(of) if !matches!(self.schema.types[of].is, Is::Object(_)) => {
                    Of::Named(of)
                }
                Of::Named(_) | Of::List(_) | Of::Always(_) => Of::Named(self.scalar("String")),
            };
            let said = one["description"]
                .as_str()
                .or_else(|| one["schema"]["description"].as_str());
            all.push(Argument {
                name: called.to_owned(),
                about: said.unwrap_or_default().to_owned(),
                of: if one["required"] == true {
                    of.always()
                } else {
                    of
                },
                in_path: place == "path",
            });
        }
        all
    }
}

/// What it is where it is something, and whether it may be nothing.
fn some(schema: &Value) -> (&Value, bool) {
    match schema
        .get("anyOf")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    {
        Some([one, null] | [null, one]) if null["type"] == "null" => (one, true),
        _ => (schema, false),
    }
}

/// It stands for another record, by its id and what that is called.
fn is_named(schema: &Value) -> bool {
    let all = schema.get("properties").and_then(Value::as_object);
    all.is_some_and(|all| {
        all.len() == 2
            && all.contains_key("label")
            && schema.pointer("/properties/id/x-of").is_some()
    })
}

/// `/api/orders/{id}/phone` is `order_phone` where orders are listed at `/api/orders`, and `orders_id_phone` where nothing is.
fn called(at: &Endpoint, lists: &BTreeMap<&str, &Arc<Endpoint>>) -> String {
    let path = at.path();
    let mut under = lists.iter().filter_map(|(kind, list)| {
        let behind = path.strip_prefix(list.path())?.strip_prefix("/{")?;
        Some((*kind, behind.split_once('}')?.1))
    });
    let bare = path.strip_prefix("/api").unwrap_or(path);
    let (first, rest) = under.next().unwrap_or(("", bare));
    let parts = rest.split('/').map(|part| part.trim_matches(['{', '}']));
    let parts = std::iter::once(first).chain(parts);
    plain(
        &parts
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("_"),
    )
}

fn about(at: &Endpoint) -> String {
    let who = match at.access() {
        Access::Public => String::new(),
        Access::SignedIn => " For who is signed in.".to_owned(),
        Access::Needs(permission) => format!(
            " Needs the permission {}: {}.",
            permission.name, permission.title
        ),
    };
    format!("GET {}.{who}", at.path())
}

fn is_name(name: &str) -> bool {
    let mut letters = name.bytes();
    letters
        .next()
        .is_some_and(|c| c == b'_' || c.is_ascii_alphabetic())
        && letters.all(|c| c == b'_' || c.is_ascii_alphanumeric())
        && !name.starts_with("__")
}

/// As a name can be: whatever else is in it is `_`.
fn plain(name: &str) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = name.chars().map(plain).collect();
    let name = name.trim_matches('_');
    match name.chars().next() {
        Some(c) if c.is_ascii_digit() => format!("_{name}"),
        Some(_) => name.to_owned(),
        None => "nameless".to_owned(),
    }
}

fn pascal(name: &str) -> String {
    let words = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let mut all = String::new();
    for word in words {
        let mut letters = word.chars();
        all.extend(letters.next().map(|c| c.to_ascii_uppercase()));
        all.push_str(letters.as_str());
    }
    all
}
