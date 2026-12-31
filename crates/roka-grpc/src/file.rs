use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use crate::shape::{Field, Holds, Many, Message, Shape};

const HEAD: &str = "// Written by the command `proto` from the routes of the system, and the place where the numbers of the fields are kept:\n// it goes with the code, and is not altered by hand.\n";
const NOT_OURS: std::ops::RangeInclusive<u32> = 19_000..=19_999;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    messages: BTreeMap<String, KeptMessage>,
    methods: BTreeMap<String, String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct KeptMessage {
    fields: BTreeMap<String, KeptField>,
    reserved: BTreeSet<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct KeptField {
    number: u32,
    is: String,
}

impl KeptField {
    fn holds(&self) -> &str {
        self.is.strip_prefix("optional ").unwrap_or(&self.is)
    }
}

pub(crate) fn read(text: &str) -> Result<Kept, String> {
    let mut kept = Kept::default();
    let (mut service, mut open): (Option<&str>, Vec<&str>) = (None, Vec::new());
    let mut whole = String::from("\0");
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let wrong = || {
            format!(
                "line {}: {line:?} is nothing the command `proto` writes",
                n + 1
            )
        };
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or("//");
        match first {
            "syntax" => {}
            "package" => {
                let package = words.next().ok_or_else(wrong)?;
                whole = format!(".{}.", package.trim_end_matches(';'));
            }
            _ if first.starts_with("//") => {}
            "service" => service = Some(words.next().ok_or_else(wrong)?),
            "message" => {
                open.push(words.next().ok_or_else(wrong)?);
                let empty = line.ends_with('}');
                let name = open.join(".");
                if empty {
                    open.pop();
                }
                kept.messages.entry(name).or_default();
            }
            "}" => {
                if service.take().is_none() {
                    open.pop().ok_or_else(wrong)?;
                }
            }
            "rpc" => {
                let (name, takes) = line
                    .trim_start_matches("rpc")
                    .trim_end_matches(';')
                    .split_once('(')
                    .ok_or_else(wrong)?;
                let name = format!("{}.{}", service.ok_or_else(wrong)?, name.trim());
                kept.methods
                    .insert(name, format!("({}", takes.replace(&whole, "")));
            }
            "reserved" => {
                let message = kept.messages.get_mut(&open.join(".")).ok_or_else(wrong)?;
                let all = line.trim_start_matches("reserved").trim_end_matches(';');
                for one in all.split(',') {
                    let (from, to) = one.split_once(" to ").unwrap_or((one, one));
                    let number = |text: &str| text.trim().parse::<u32>().map_err(|_| wrong());
                    message.reserved.extend(number(from)?..=number(to)?);
                }
            }
            _ => {
                let message = kept.messages.get_mut(&open.join(".")).ok_or_else(wrong)?;
                let (said, number) = line
                    .trim_end_matches(';')
                    .split_once(" = ")
                    .ok_or_else(wrong)?;
                let (is, name) = said.rsplit_once(' ').ok_or_else(wrong)?;
                let number = number.parse().map_err(|_| wrong())?;
                let is = is.replace(&whole, "");
                let field = KeptField { number, is };
                message.fields.insert(name.to_owned(), field);
            }
        }
    }
    let names: Vec<String> = kept.messages.keys().cloned().collect();
    kept.messages.retain(|name, message| {
        let within = names.iter().any(|one| {
            one.strip_prefix(name.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        });
        !within || *message != KeptMessage::default()
    });
    Ok(kept)
}

pub(crate) fn number(shape: &mut Shape, kept: &Kept) {
    let kinds: Vec<String> = shape.messages.iter().map(|one| one.name.clone()).collect();
    for message in &mut shape.messages {
        let none = KeptMessage::default();
        let was = kept.messages.get(&message.name).unwrap_or(&none);
        let mut reserved = was.reserved.clone();
        reserved.extend(was.fields.values().map(|one| one.number));
        let mut last = reserved.last().copied().unwrap_or_default();
        for field in &mut message.fields {
            let there = was
                .fields
                .get(&field.name)
                .filter(|was| was.holds() == holds(field, &kinds))
                .filter(|was| reserved.remove(&was.number));
            field.number = there.map_or_else(
                || {
                    last += 1;
                    if NOT_OURS.contains(&last) {
                        last = NOT_OURS.end() + 1;
                    }
                    last
                },
                |was| was.number,
            );
        }
        message.reserved = reserved;
    }
    for (name, was) in &kept.messages {
        if !kinds.contains(name) {
            let mut reserved = was.reserved.clone();
            reserved.extend(was.fields.values().map(|one| one.number));
            if !reserved.is_empty() {
                shape.messages.push(Message {
                    name: name.clone(),
                    about: Some("Gone.".to_owned()),
                    reserved,
                    ..Message::default()
                });
            }
        }
    }
}

fn holds(field: &Field, kinds: &[String]) -> String {
    let one = match field.holds {
        Holds::Text | Holds::Json => "string",
        Holds::Bool => "bool",
        Holds::Int32 => "int32",
        Holds::Int64 => "int64",
        Holds::Double => "double",
        Holds::Message(it) => kinds.get(it).map_or("string", String::as_str),
    };
    match field.many {
        Many::One => one.to_owned(),
        Many::List => format!("repeated {one}"),
        Many::Named => format!("map<string, {one}>"),
    }
}

pub(crate) fn is_optional(field: &Field) -> bool {
    field.many == Many::One && !field.always && !matches!(field.holds, Holds::Message(_))
}

fn named_in(within: &str, package: &str, kinds: &[String]) -> Vec<String> {
    let is_there = |name: &str| {
        let own = kinds.iter().filter_map(|one| one.rsplit_once('.'));
        own.filter(|(in_, _)| *in_ == within)
            .any(|(_, own)| Some(own) == name.split('.').next())
    };
    let each = kinds.iter().map(|name| {
        if !within.is_empty() && is_there(name) {
            format!(".{package}.{name}")
        } else {
            name.clone()
        }
    });
    each.collect()
}

fn is(field: &Field, kinds: &[String]) -> String {
    let optional = if is_optional(field) { "optional " } else { "" };
    format!("{optional}{}", holds(field, kinds))
}

pub(crate) fn as_kept(shape: &Shape) -> Kept {
    let kinds: Vec<String> = shape.messages.iter().map(|one| one.name.clone()).collect();
    let messages = shape.messages.iter().map(|message| {
        let fields = message.fields.iter().map(|field| {
            let kept = KeptField {
                number: field.number,
                is: is(field, &kinds),
            };
            (field.name.clone(), kept)
        });
        let kept = KeptMessage {
            fields: fields.collect(),
            reserved: message.reserved.clone(),
        };
        (message.name.clone(), kept)
    });
    let methods = shape.services.iter().flat_map(|service| {
        service.methods.iter().map(|method| {
            let name = format!("{}.{}", service.name, method.name);
            (name, between(method, &kinds))
        })
    });
    Kept {
        messages: messages.collect(),
        methods: methods.collect(),
    }
}

fn between(method: &crate::shape::Method, kinds: &[String]) -> String {
    let name = |it: usize| kinds.get(it).map_or("", String::as_str);
    let stream = if method.live { "stream " } else { "" };
    format!(
        "({}) returns ({stream}{})",
        name(method.asks),
        name(method.gives)
    )
}

pub(crate) fn differs(kept: &Kept, now: &Kept) -> Vec<String> {
    let mut all = Vec::new();
    fn both<T: PartialEq>(
        was: &BTreeMap<String, T>,
        is: &BTreeMap<String, T>,
        mut tell: impl FnMut(&str, Option<&T>, Option<&T>),
    ) {
        let names: BTreeSet<_> = was.keys().chain(is.keys()).collect();
        for name in names {
            let (was, is) = (was.get(name), is.get(name));
            if was != is {
                tell(name, was, is);
            }
        }
    }
    let changed = |name: &str, was: Option<String>, is: Option<String>| match (was, is) {
        (None, Some(is)) => format!("{name} is new: {is}"),
        (Some(_), None) => format!("{name} is gone"),
        (was, is) => format!(
            "{name} is {} now, and was {}",
            is.unwrap_or_default(),
            was.unwrap_or_default()
        ),
    };
    both(&kept.methods, &now.methods, |name, was, is| {
        all.push(changed(name, was.cloned(), is.cloned()));
    });
    both(&kept.messages, &now.messages, |name, was, is| {
        let (Some(was), Some(is)) = (was, is) else {
            all.push(format!(
                "{name} is {}",
                if is.is_some() { "new" } else { "gone" }
            ));
            return;
        };
        both(&was.fields, &is.fields, |field, was, is| {
            let said = |one: &KeptField| format!("{} = {}", one.is, one.number);
            let name = format!("{name}.{field}");
            all.push(changed(&name, was.map(said), is.map(said)));
        });
    });
    all
}

pub(crate) fn broken(kept: &Kept, now: &Kept) -> Vec<String> {
    let mut all = Vec::new();
    for (name, was) in &kept.methods {
        match now.methods.get(name) {
            Some(is) if is == was => {}
            Some(is) => all.push(format!("{name} is {is} now, and was {was}")),
            None => all.push(format!("{name} is gone")),
        }
    }
    let none = KeptMessage::default();
    for (name, message) in &kept.messages {
        let now = now.messages.get(name).unwrap_or(&none);
        for (field, was) in &message.fields {
            match now.fields.get(field) {
                Some(is) if is.holds() == was.holds() && is.number == was.number => {}
                Some(is) => all.push(format!(
                    "{name}.{field} is {} = {} now, and was {} = {}",
                    is.holds(),
                    is.number,
                    was.holds(),
                    was.number
                )),
                None => all.push(format!("{name}.{field} is gone")),
            }
        }
    }
    all
}

pub(crate) fn written(shape: &Shape) -> String {
    let kinds: Vec<String> = shape.messages.iter().map(|one| one.name.clone()).collect();
    let mut out = format!("{HEAD}syntax = \"proto3\";\n\npackage {};\n", shape.package);
    for service in &shape.services {
        let _ = write!(out, "\nservice {} {{\n", service.name);
        for method in &service.methods {
            about(&mut out, 1, method.about.as_deref());
            let _ = writeln!(out, "  rpc {}{};", method.name, between(method, &kinds));
        }
        out.push_str("}\n");
    }
    let mut within: BTreeMap<&str, Vec<&Message>> = BTreeMap::new();
    let mut order = Vec::new();
    for message in &shape.messages {
        let in_ = message.name.rsplit_once('.').map_or("", |(in_, _)| in_);
        let there = within.entry(in_).or_default();
        if there.is_empty() {
            order.push(in_);
        }
        there.push(message);
    }
    for in_ in order {
        let messages = within.get(in_).map(Vec::as_slice).unwrap_or_default();
        let deep = usize::from(!in_.is_empty());
        if deep > 0 {
            let _ = write!(out, "\nmessage {in_} {{");
        }
        let named = named_in(in_, &shape.package, &kinds);
        for message in messages {
            out.push('\n');
            one(&mut out, message, deep, &named);
        }
        if deep > 0 {
            out.push_str("}\n");
        }
    }
    out
}

fn one(out: &mut String, message: &Message, deep: usize, kinds: &[String]) {
    let pad = "  ".repeat(deep);
    let name = message.name.rsplit('.').next().unwrap_or(&message.name);
    about(out, deep, message.about.as_deref());
    if message.fields.is_empty() && message.reserved.is_empty() {
        let _ = writeln!(out, "{pad}message {name} {{}}");
        return;
    }
    let _ = writeln!(out, "{pad}message {name} {{");
    if !message.reserved.is_empty() {
        let _ = writeln!(out, "{pad}  reserved {};", ranges(&message.reserved));
    }
    for field in &message.fields {
        about(out, deep + 1, field.about.as_deref());
        let _ = writeln!(
            out,
            "{pad}  {} {} = {};",
            is(field, kinds),
            field.name,
            field.number
        );
    }
    let _ = writeln!(out, "{pad}}}");
}

fn about(out: &mut String, deep: usize, said: Option<&str>) {
    for line in said.into_iter().flat_map(str::lines) {
        let _ = writeln!(out, "{}// {}", "  ".repeat(deep), line.trim());
    }
}

pub(crate) fn ranges(all: &BTreeSet<u32>) -> String {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for one in all {
        match runs.last_mut() {
            Some((_, to)) if *to + 1 == *one => *to = *one,
            _ => runs.push((*one, *one)),
        }
    }
    let runs = runs.into_iter().map(|(from, to)| {
        if from == to {
            from.to_string()
        } else {
            format!("{from} to {to}")
        }
    });
    runs.collect::<Vec<_>>().join(", ")
}
