use roka_core::{__private::LABEL_OF, Code, Error, Kind, Kinds, Tells};
use serde_json::Value;

use crate::endpoint::Endpoint;

pub(crate) const GENERAL: &[&str] = &[
    "already_exists",
    "body_too_large",
    "body_too_slow",
    "busy",
    "cannot_be_tried",
    "changed_meanwhile",
    "confirmation_required",
    "cross_site",
    "cursor_invalid",
    "database_away",
    "due_first",
    "export_too_large",
    "idempotency_conflict",
    "idempotency_key_invalid",
    "idempotency_key_missing",
    "if_match_invalid",
    "if_match_unchecked",
    "input_invalid",
    "malformed",
    "not_allowed",
    "not_exported",
    "not_found",
    "not_json",
    "not_signed_in",
    "old_away",
    "old_damaged",
    "query_invalid",
    "record_is_old",
    "reference_unknown",
    "second_factor_missing",
    "shown_once",
    "source_away",
    "source_too_wide",
    "source_unfit",
    "source_write_unknown",
    "too_many_attempts",
    "too_many_requests",
    "took_too_long",
];

pub(crate) fn telling() -> [Code; 3] {
    ["source_away", "source_unfit", "source_write_unknown"]
        .map(|code| Code::new(code).tells::<String>("name"))
}

fn general(code: &str) -> Option<Code> {
    let told = telling().into_iter().find(|one| one.name() == code);
    let of_any = GENERAL.contains(&code) || code.ends_with("_not_simulated");
    let plain = || of_any.then(|| Code::new(""));
    told.or_else(plain)
}

impl Endpoint {
    pub(crate) fn hears_of(&mut self, kinds: &Kinds) -> Result<(), String> {
        let does = self.does(kinds);
        if let Some(form) = &self.form {
            form.fits_address(does.as_ref(), kinds)?;
        }
        if let Some((kind, operation)) = does {
            let all = (kind.operations)();
            let codes = all.into_iter().filter(|(name, _)| *name == operation);
            self.options
                .refuses
                .extend(codes.flat_map(|(_, codes)| codes));
            self.options.does.push((kind.name, operation));
        }
        let ids = self.described.names.iter();
        self.versioned = !self.reads()
            && ids
                .filter_map(|name| self.kind_at(kinds, name))
                .any(|kind| kind.version.is_some());
        if !self.reads() {
            self.goes_on = each_once(kinds.refused_beside().cloned())?;
        }
        self.options.refuses = each_once(std::mem::take(&mut self.options.refuses))?;
        let described = &mut self.described;
        described
            .parameters
            .iter_mut()
            .chain(&mut described.body)
            .chain(&mut self.answer)
            .try_for_each(|schema| of_kinds(schema, kinds))
    }

    fn does(&self, kinds: &Kinds) -> Option<(Kind, String)> {
        let mut parts = self.path.rsplit('/');
        let last = parts.next()?;
        let braces = |part: &str| Some(part.strip_prefix('{')?.strip_suffix('}')?.to_owned());
        let (name, operation) = match (braces(last), self.method.as_str()) {
            (Some(name), "PUT" | "PATCH") => (name, "change"),
            (Some(name), "DELETE") => (name, "remove"),
            (Some(_), _) => return None,
            (None, _) => (braces(parts.next()?)?, last),
        };
        Some((self.kind_at(kinds, &name)?, operation.to_owned()))
    }

    fn kind_at(&self, kinds: &Kinds, name: &str) -> Option<Kind> {
        let mut all = self.described.parameters.iter();
        let one = all.find(|p| {
            p.get("in") == Some(&"path".into()) && p.get("name") == Some(&Value::from(name))
        })?;
        kinds.of_type(one.pointer("/schema/x-of")?.as_str()?)
    }

    pub(crate) fn is_wrong(&self, code: &str, values: &Tells) -> Option<String> {
        let mut own = self.options.refuses.iter().chain(&self.goes_on);
        let general = general(code);
        let Some(said) = own.find(|one| one.name() == code).or(general.as_ref()) else {
            return Some(format!(
                "{code}, which its route does not say: .refuses(&[{code:?}])"
            ));
        };
        let told: Vec<_> = values.keys().collect();
        (!said.is_told_by(values)).then(|| {
            format!(
                "{code} telling {told:?}, and its route says that it tells {:?}: .refuses(&[Code::new({code:?}).tells::<…>(…)])",
                said.names()
            )
        })
    }

    pub(crate) fn told(&self, error: Error, strict: bool) -> Error {
        let Some(no) = error.refusal() else {
            return error;
        };
        let why = std::iter::once((&no.code, &no.values))
            .chain(no.others.iter().map(|other| (&other.code, &other.values)));
        let mut wrong = why.filter_map(|(code, values)| self.is_wrong(code, values));
        let Some(why) = wrong.next() else {
            return error;
        };
        let why = format!("{} was refused with {why}", self.action.name);
        if strict {
            return anyhow::anyhow!(why).into();
        }
        tracing::warn!("{why}");
        error
    }
}

fn each_once(codes: impl IntoIterator<Item = Code>) -> Result<Vec<Code>, String> {
    let mut all: Vec<Code> = Vec::new();
    for code in codes {
        match all.iter().find(|one| one.name() == code.name()) {
            Some(one) if one.status() != code.status() => {
                return Err(format!(
                    "it is said twice that it is refused with {}, once that he may not and once that it cannot be done now: Code::forbidden in both or in neither",
                    code.name()
                ));
            }
            Some(one) if one.schema() != code.schema() => {
                return Err(format!(
                    "it is said twice that it is refused with {}, and not with the same values: the operation of a record says its own codes",
                    code.name()
                ));
            }
            Some(_) => {}
            None => all.push(code),
        }
    }
    all.sort_unstable_by_key(Code::name);
    Ok(all)
}

pub(crate) fn of_kinds(schema: &mut Value, kinds: &Kinds) -> Result<(), String> {
    match schema {
        Value::Object(all) => {
            if let Some(Value::String(named)) = all.remove(LABEL_OF)
                && !kinds.of_type(&named).is_some_and(|kind| kind.labelled)
            {
                return Err(format!(
                    "its answer has a Ref to {named}, which has no label: Resource::label, and Module::resource"
                ));
            }
            if let Some(kind) = all.get("x-of").and_then(Value::as_str) {
                match kinds.of_type(kind) {
                    Some(kind) => all.insert("x-of".to_owned(), kind.name.into()),
                    None => all.remove("x-of"),
                };
            }
            all.values_mut()
                .try_for_each(|inner| of_kinds(inner, kinds))
        }
        Value::Array(all) => all.iter_mut().try_for_each(|inner| of_kinds(inner, kinds)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Ok(()),
    }
}
