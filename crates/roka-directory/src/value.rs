use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::{
    path::{Attribute, Filter, Path, get, path},
    schemas::{As, ENTERPRISE, Field, Of, field, fields_of, is_core, same},
    wrong::{Kind, Read, wrong},
};

pub(crate) type Said = Map<String, Value>;

const NOT_KEPT: [&str; 5] = ["id", "meta", "schemas", "groups", "password"];
const DEEPEST: usize = 8;

fn is_urn(name: &str) -> bool {
    name.get(..4).is_some_and(|start| same(start, "urn:"))
}

pub(crate) fn whole(of: Of, sent: Value) -> Read<Said> {
    let Value::Object(sent) = sent else {
        return Err(wrong(Kind::Syntax, "a resource is an object"));
    };
    let mut kept = Said::new();
    for (name, value) in sent {
        if NOT_KEPT.iter().any(|one| same(one, &name)) {
            continue;
        }
        if is_urn(&name) {
            let Value::Object(its) = value else {
                continue;
            };
            if is_core(&name) {
                for (own, value) in object(its, fields_of(of, None), 0)? {
                    kept.insert(own, value);
                }
                continue;
            }
            let its = object(its, fields_of(of, Some(&name)), 0)?;
            if !its.is_empty() {
                let name = if same(&name, ENTERPRISE) {
                    ENTERPRISE.to_owned()
                } else {
                    name
                };
                kept.insert(name, Value::Object(its));
            }
            continue;
        }
        let known = field(of.fields(), &name);
        if let Some(value) = clean(value, known, &name, 0)? {
            let name = match known {
                Some(field) => field.name.to_owned(),
                None if same(&name, "externalId") => "externalId".to_owned(),
                None => name,
            };
            kept.insert(name, value);
        }
    }
    for needed in of.fields().iter().filter(|field| field.needed) {
        let there = kept
            .get(needed.name)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 300);
        if !there {
            return Err(wrong(
                Kind::Value,
                format!("{} is needed, with at most 300 characters", needed.name),
            ));
        }
    }
    Ok(kept)
}

fn object(its: Said, fields: &'static [Field], deep: usize) -> Read<Said> {
    let mut kept = Said::new();
    for (name, value) in its {
        let known = field(fields, &name);
        if let Some(value) = clean(value, known, &name, deep)? {
            kept.insert(known.map_or(name, |field| field.name.to_owned()), value);
        }
    }
    Ok(kept)
}

fn clean(
    value: Value,
    known: Option<&'static Field>,
    name: &str,
    deep: usize,
) -> Read<Option<Value>> {
    if deep > DEEPEST {
        return Err(wrong(Kind::Value, format!("{name} goes too deep")));
    }
    let not = |is: &str| wrong(Kind::Value, format!("{name} is to be {is}"));
    let Some(known) = known else {
        return Ok(match value {
            Value::Null => None,
            Value::String(text) => Some(Value::String(kept_text(text, name)?)),
            Value::Array(all) => {
                let mut kept = Vec::new();
                for one in all {
                    kept.extend(clean(one, None, name, deep + 1)?);
                }
                (!kept.is_empty()).then_some(Value::Array(kept))
            }
            Value::Object(its) => {
                let its = object(its, &[], deep + 1)?;
                (!its.is_empty()).then_some(Value::Object(its))
            }
            other => Some(other),
        });
    };
    if known.many {
        let all = match value {
            Value::Null => return Ok(None),
            Value::Array(all) => all,
            one => vec![one],
        };
        let mut kept = Vec::new();
        for one in all {
            kept.extend(single(one, known, name, deep, &not)?);
        }
        first_once(&mut kept, None);
        return Ok((!kept.is_empty()).then_some(Value::Array(kept)));
    }
    let value = match value {
        Value::Array(all) if all.len() < 2 => all.into_iter().next().unwrap_or(Value::Null),
        other => other,
    };
    single(value, known, name, deep, &not)
}

fn single(
    value: Value,
    known: &'static Field,
    name: &str,
    deep: usize,
    not: &dyn Fn(&str) -> crate::wrong::Wrong,
) -> Read<Option<Value>> {
    Ok(match (known.is, value) {
        (_, Value::Null) => None,
        (As::Flag, Value::Bool(is)) => Some(Value::Bool(is)),
        (As::Flag, Value::String(text)) if same(text.trim(), "true") => Some(Value::Bool(true)),
        (As::Flag, Value::String(text)) if same(text.trim(), "false") => Some(Value::Bool(false)),
        (As::Flag, _) => return Err(not("true or false")),
        (As::Parts(parts), Value::Object(its)) => {
            let its = object(its, parts, deep + 1)?;
            (!its.is_empty()).then_some(Value::Object(its))
        }
        (As::Parts(parts), Value::String(text)) if field(parts, "value").is_some() => {
            let text = kept_text(text, name)?;
            (!text.is_empty())
                .then(|| Value::Object(Map::from_iter([("value".to_owned(), Value::String(text))])))
        }
        (As::Parts(_), _) => return Err(not("an object")),
        (As::Text | As::Bytes | As::Link, Value::String(text)) => {
            Some(Value::String(kept_text(text, name)?)).filter(|text| text != "")
        }
        (As::Text | As::Bytes | As::Link, Value::Number(number)) => {
            Some(Value::String(number.to_string()))
        }
        (As::Text | As::Bytes | As::Link, _) => return Err(not("text")),
    })
}

fn kept_text(text: String, name: &str) -> Read<String> {
    if text.contains('\0') {
        return Err(wrong(
            Kind::Value,
            format!("{name} has a character in it that no text has"),
        ));
    }
    Ok(text)
}

fn is_first(one: &Value) -> bool {
    let first = one.as_object().and_then(|its| get(its, "primary"));
    first.is_some_and(|it| {
        *it == Value::Bool(true) || it.as_str().is_some_and(|it| same(it, "true"))
    })
}

fn first_once(all: &mut [Value], among: Option<&BTreeSet<usize>>) {
    let is = |at: &usize| among.is_none_or(|among| among.contains(at));
    let Some(last) = (0..all.len())
        .rev()
        .filter(is)
        .find(|at| all.get(*at).is_some_and(is_first))
    else {
        return;
    };
    for (at, one) in all.iter_mut().enumerate() {
        if at != last
            && is_first(one)
            && let Value::Object(its) = one
        {
            its.retain(|name, _| !same(name, "primary"));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Does {
    Add,
    Replace,
    Remove,
}

#[derive(Clone, Debug)]
pub(crate) struct Operation {
    pub does: Does,
    pub path: Option<Path>,
    pub value: Value,
}

pub(crate) const MOST_OPERATIONS: usize = 1000;

pub(crate) fn operations(of: Of, sent: Value) -> Read<Vec<Operation>> {
    let Value::Object(sent) = sent else {
        return Err(wrong(Kind::Syntax, "a change is an object"));
    };
    let Some(Value::Array(all)) = get(&sent, "Operations") else {
        return Err(wrong(Kind::Syntax, "Operations is a list of what to do"));
    };
    if all.len() > MOST_OPERATIONS {
        return Err(wrong(
            Kind::TooMany,
            format!("at most {MOST_OPERATIONS} operations at once"),
        ));
    }
    let mut found = Vec::new();
    for one in all {
        let Value::Object(one) = one else {
            return Err(wrong(Kind::Syntax, "an operation is an object"));
        };
        let does = match get(one, "op").and_then(Value::as_str) {
            Some(op) if same(op, "add") => Does::Add,
            Some(op) if same(op, "replace") => Does::Replace,
            Some(op) if same(op, "remove") => Does::Remove,
            _ => return Err(wrong(Kind::Syntax, "op is add, replace or remove")),
        };
        let at = match get(one, "path") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if text.trim().is_empty() => None,
            Some(Value::String(text)) => Some(text.trim()),
            Some(_) => return Err(wrong(Kind::Path, "path is text")),
        };
        let value = get(one, "value").cloned().unwrap_or(Value::Null);
        match (at, does, value) {
            (Some(at), does, value) => pointed(of, does, at, value, &mut found)?,
            (None, Does::Remove, _) => {
                return Err(wrong(Kind::NoTarget, "what to remove is said by path"));
            }
            (None, does, Value::Object(its)) => {
                for (name, value) in its {
                    pointed(of, does, &name, value, &mut found)?;
                }
            }
            (None, ..) => {
                return Err(wrong(Kind::Value, "without a path the value is an object"));
            }
        }
    }
    Ok(found)
}

fn pointed(of: Of, does: Does, at: &str, value: Value, found: &mut Vec<Operation>) -> Read<()> {
    let is_schema = is_urn(at)
        && (is_core(at) || same(at, ENTERPRISE) || (value.is_object() && !at.contains('[')));
    if is_schema {
        return match value {
            Value::Object(its) => {
                for (name, value) in its {
                    pointed(of, does, &format!("{at}:{name}"), value, found)?;
                }
                Ok(())
            }
            _ => {
                for field in fields_of(of, Some(at)) {
                    found.push(Operation {
                        does: Does::Remove,
                        path: Some(path(&format!("{at}:{}", field.name))?),
                        value: Value::Null,
                    });
                }
                Ok(())
            }
        };
    }
    let path = path(at)?;
    let is_top = path.at.schema.as_deref().is_none_or(is_core);
    if is_top && NOT_KEPT.iter().any(|one| same(one, &path.at.name)) {
        return Ok(());
    }
    found.push(Operation {
        does,
        path: Some(path),
        value,
    });
    Ok(())
}

fn key_in(its: &Said, fields: &'static [Field], name: &str) -> String {
    let there = its.keys().find(|key| same(key, name));
    there.cloned().unwrap_or_else(|| {
        field(fields, name).map_or_else(|| name.to_owned(), |field| field.name.to_owned())
    })
}

fn put(its: &mut Said, fields: &'static [Field], name: &str, value: Value) {
    let key = key_in(its, fields, name);
    its.insert(key, value);
}

fn parts_of(field: Option<&'static Field>) -> &'static [Field] {
    match field.map(|field| field.is) {
        Some(As::Parts(parts)) => parts,
        _ => &[],
    }
}

pub(crate) fn apply(of: Of, said: &mut Said, it: Operation) -> Read<()> {
    let Some(Path { at, within }) = it.path else {
        return Ok(());
    };
    let fields = fields_of(of, at.schema.as_deref());
    let base = match &at.schema {
        Some(schema) if !is_core(schema) => {
            let known = if same(schema, ENTERPRISE) {
                ENTERPRISE
            } else {
                schema
            };
            let key = key_in(said, &[], known);
            let its = said
                .entry(key)
                .or_insert_with(|| Value::Object(Said::new()));
            if !its.is_object() {
                *its = Value::Object(Said::new());
            }
            its.as_object_mut()
        }
        _ => Some(said),
    };
    let Some(base) = base else {
        return Ok(());
    };
    let does = if it.value.is_null() && it.does != Does::Remove {
        Does::Remove
    } else {
        it.does
    };
    let known = field(fields, &at.name);
    let key = key_in(base, fields, &at.name);
    let is_many = known.is_some_and(|field| field.many)
        || within.is_some()
        || base.get(&key).is_some_and(Value::is_array);
    if is_many {
        let mut all = match base.remove(&key) {
            Some(Value::Array(all)) => all,
            None | Some(Value::Null) => Vec::new(),
            Some(one) => vec![one],
        };
        several(
            &mut all,
            does,
            &at,
            within.as_ref(),
            it.value,
            parts_of(known),
        )?;
        if !all.is_empty() {
            base.insert(key, Value::Array(all));
        }
        return Ok(());
    }
    match (does, &at.sub) {
        (Does::Remove, None) => {
            base.remove(&key);
        }
        (Does::Remove, Some(sub)) => {
            if let Some(Value::Object(its)) = base.get_mut(&key) {
                its.retain(|name, _| !same(name, sub));
            }
        }
        (_, Some(sub)) => {
            let its = base
                .entry(key)
                .or_insert_with(|| Value::Object(Said::new()));
            if let Value::String(text) = its {
                *its = Value::Object(Map::from_iter([(
                    "value".to_owned(),
                    Value::String(std::mem::take(text)),
                )]));
            }
            match its {
                Value::Object(its) => put(its, parts_of(known), sub, it.value),
                _ => return Err(wrong(Kind::NoTarget, format!("{} has no parts", at.name))),
            }
        }
        (_, None) => match (base.get_mut(&key), it.value) {
            (Some(Value::Object(its)), Value::Object(sent)) => {
                for (name, value) in sent {
                    put(its, parts_of(known), &name, value);
                }
            }
            (_, value) => {
                base.insert(key, value);
            }
        },
    }
    Ok(())
}

fn several(
    all: &mut Vec<Value>,
    does: Does,
    at: &Attribute,
    within: Option<&Filter>,
    value: Value,
    parts: &'static [Field],
) -> Read<()> {
    let sent = |value: Value| match value {
        Value::Array(all) => all,
        one => vec![one],
    };
    let fits = |one: &Value| {
        within.is_none_or(|within| one.as_object().is_some_and(|one| within.holds(one)))
    };
    let mut touched: BTreeSet<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, one)| fits(one))
        .map(|(at, _)| at)
        .collect();
    match (does, &at.sub, within) {
        (Does::Add, None, None) => {
            touched.clear();
            for one in sent(value) {
                if !all.contains(&one) {
                    touched.insert(all.len());
                    all.push(one);
                }
            }
        }
        (Does::Replace, None, None) => *all = sent(value),
        (Does::Remove, None, None) => match value {
            Value::Null => all.clear(),
            value => {
                let gone = sent(value);
                let named = |of: &Value| match of {
                    Value::Object(its) => get(its, "value").cloned(),
                    one => Some(one.clone()),
                };
                all.retain(|one| {
                    !gone.iter().any(|gone| {
                        gone == one || (named(gone).is_some() && named(gone) == named(one))
                    })
                });
            }
        },
        (Does::Remove, None, Some(_)) => all.retain(|one| !fits(one)),
        (Does::Remove, Some(sub), _) => {
            for (nth, one) in all.iter_mut().enumerate() {
                if let (true, Value::Object(its)) = (touched.contains(&nth), one) {
                    its.retain(|name, _| !same(name, sub));
                }
            }
        }
        (Does::Add | Does::Replace, sub, within) => {
            if touched.is_empty() {
                let made = match (does, within) {
                    (Does::Add, Some(within)) => within.as_made(),
                    (_, None) => Some(Said::new()),
                    _ => None,
                };
                let made = made
                    .ok_or_else(|| wrong(Kind::NoTarget, format!("no {} is like that", at.name)))?;
                touched.insert(all.len());
                all.push(Value::Object(made));
            }
            for one in touched.iter() {
                let Some(its) = all.get_mut(*one) else {
                    continue;
                };
                match (sub, its, &value) {
                    (Some(sub), Value::Object(its), value) => {
                        put(its, parts, sub, value.clone());
                    }
                    (None, Value::Object(its), Value::Object(sent)) if does == Does::Add => {
                        for (name, value) in sent {
                            put(its, parts, name, value.clone());
                        }
                    }
                    (None, its, value) => *its = value.clone(),
                    (Some(_), ..) => {
                        return Err(wrong(Kind::NoTarget, format!("{} has no parts", at.name)));
                    }
                }
            }
        }
    }
    first_once(all, Some(&touched));
    Ok(())
}

pub(crate) fn first_of<'a>(said: &'a Said, name: &str, kind: &str) -> Option<&'a str> {
    let all = said.get(name)?.as_array()?;
    let value = |one: &'a Value| one.get("value").and_then(Value::as_str);
    let typed = |one: &&Value| {
        let its = one.get("type").and_then(Value::as_str);
        its.is_some_and(|its| same(its, kind))
    };
    let first = all.iter().find(|one| is_first(one)).and_then(value);
    first
        .or_else(|| all.iter().find(typed).and_then(value))
        .or_else(|| all.iter().find_map(value))
}

pub(crate) struct Asked {
    only: Option<Vec<Attribute>>,
    not: Vec<Attribute>,
}

impl Asked {
    pub fn of(only: Option<&str>, not: Option<&str>) -> Read<Self> {
        let read = |text: &str| {
            text.split(',')
                .map(str::trim)
                .filter(|one| !one.is_empty())
                .map(|one| path(one).map(|path| path.at))
                .collect::<Read<Vec<_>>>()
        };
        Ok(Self {
            only: only.map(read).transpose()?.filter(|all| !all.is_empty()),
            not: not.map(read).transpose()?.unwrap_or_default(),
        })
    }
    pub fn wants(&self, name: &str) -> bool {
        let names = |all: &[Attribute]| all.iter().any(|one| same(&one.name, name));
        match &self.only {
            Some(only) => names(only),
            None => !self
                .not
                .iter()
                .any(|one| same(&one.name, name) && one.sub.is_none()),
        }
    }
    pub fn is_only(&self) -> bool {
        self.only.is_some()
    }
    pub fn of_it(&self, all: Said) -> Said {
        const ALWAYS: [&str; 2] = ["id", "schemas"];
        let Some(only) = &self.only else {
            let mut all = all;
            for one in self
                .not
                .iter()
                .filter(|one| !ALWAYS.iter().any(|it| same(it, &one.name)))
            {
                without(&mut all, one);
            }
            return all;
        };
        let mut kept = Said::new();
        for name in ALWAYS {
            if let Some(value) = all.get(name) {
                kept.insert(name.to_owned(), value.clone());
            }
        }
        for one in only {
            with(&mut kept, &all, one);
        }
        kept
    }
}

fn whole_schema(at: &Attribute) -> Option<String> {
    at.schema
        .as_ref()
        .map(|schema| format!("{schema}:{}", at.name))
}

fn own_schema(at: &Attribute) -> Option<&str> {
    at.schema.as_deref().filter(|schema| !is_core(schema))
}

fn without(all: &mut Said, at: &Attribute) {
    if let Some(whole) = whole_schema(at) {
        all.retain(|name, _| !same(name, &whole));
    }
    let base = match own_schema(at) {
        Some(schema) => all
            .iter_mut()
            .find(|(name, _)| same(name, schema))
            .and_then(|(_, its)| its.as_object_mut()),
        None => Some(all),
    };
    let Some(base) = base else { return };
    let Some(sub) = &at.sub else {
        base.retain(|name, _| !same(name, &at.name));
        return;
    };
    let its = base.iter_mut().find(|(name, _)| same(name, &at.name));
    match its.map(|(_, its)| its) {
        Some(Value::Object(its)) => its.retain(|name, _| !same(name, sub)),
        Some(Value::Array(all)) => {
            for one in all.iter_mut().filter_map(Value::as_object_mut) {
                one.retain(|name, _| !same(name, sub));
            }
        }
        _ => {}
    }
}

fn with(kept: &mut Said, all: &Said, at: &Attribute) {
    if let Some(whole) = whole_schema(at)
        && let Some((name, its)) = all.iter().find(|(name, _)| same(name, &whole))
    {
        kept.insert(name.clone(), its.clone());
        return;
    }
    let (from, into) = match own_schema(at) {
        Some(schema) => {
            let Some((name, Value::Object(its))) = all.iter().find(|(name, _)| same(name, schema))
            else {
                return;
            };
            let into = kept
                .entry(name.clone())
                .or_insert_with(|| Value::Object(Said::new()));
            (its, into.as_object_mut())
        }
        None => (all, Some(kept)),
    };
    let Some(into) = into else { return };
    let Some((name, value)) = from.iter().find(|(name, _)| same(name, &at.name)) else {
        return;
    };
    let Some(sub) = &at.sub else {
        into.insert(name.clone(), value.clone());
        return;
    };
    let part = |its: &Said| -> Said {
        let own = its.iter().filter(|(name, _)| same(name, sub));
        own.map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    };
    match value {
        Value::Object(its) => {
            let there = into
                .entry(name.clone())
                .or_insert_with(|| Value::Object(Said::new()));
            if let Value::Object(there) = there {
                there.extend(part(its));
            }
        }
        Value::Array(all) => {
            let parts: Vec<_> = all.iter().filter_map(Value::as_object).map(part).collect();
            match into.get_mut(name) {
                Some(Value::Array(there)) => {
                    for (there, own) in there.iter_mut().filter_map(Value::as_object_mut).zip(parts)
                    {
                        there.extend(own);
                    }
                }
                _ => {
                    into.insert(
                        name.clone(),
                        Value::Array(parts.into_iter().map(Value::Object).collect()),
                    );
                }
            }
        }
        _ => {}
    }
}
