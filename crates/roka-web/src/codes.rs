//! What a route may be refused with: those that any may answer, and its own ([`crate::Route::refuses`]).

use roka_core::{Error, Kind, Kinds};
use serde_json::Value;

use crate::endpoint::Endpoint;

/// What any route may answer: who comes in, whether what he sent can be read, and whether the system can do it now.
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
    "query_invalid",
    "reference_unknown",
    "second_factor_missing",
    "shown_once",
    "too_many_attempts",
    "too_many_requests",
    "took_too_long",
];

impl Endpoint {
    /// Told which kinds of records there are: what it does to one of them may be refused with what that operation needs, and the ids
    /// it takes and gives are said to be of a kind.
    pub(crate) fn hears_of(&mut self, kinds: &Kinds) {
        if let Some((kind, operation)) = self.does(kinds) {
            let all = (kind.operations)();
            let codes = all.into_iter().filter(|(name, _)| *name == operation);
            self.options
                .refuses
                .extend(codes.flat_map(|(_, codes)| codes));
        }
        let ids = self.described.names.iter();
        self.versioned = !self.reads()
            && ids
                .filter_map(|name| self.kind_at(kinds, name))
                .any(|kind| kind.version.is_some());
        if !self.reads() {
            self.goes_on = kinds.refused_beside().collect();
        }
        self.options.refuses.sort_unstable();
        self.options.refuses.dedup();
        let described = &mut self.described;
        described
            .parameters
            .iter_mut()
            .chain(&mut described.body)
            .chain(&mut self.answer)
            .for_each(|schema| of_kinds(schema, kinds));
    }

    /// Which operation of which kind it is, by its address: `/api/orders/{id}/cancel`, or a PUT or DELETE of `/api/orders/{id}`.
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

    /// The kind of record this part of the address is the id of.
    fn kind_at(&self, kinds: &Kinds, name: &str) -> Option<Kind> {
        let mut all = self.described.parameters.iter();
        let one = all.find(|p| {
            p.get("in") == Some(&"path".into()) && p.get("name") == Some(&Value::from(name))
        })?;
        kinds.of_type(one.pointer("/schema/x-of")?.as_str()?)
    }

    /// The error as it is answered. A code nobody was told of is a mistake of the program: 500 outside of production.
    pub(crate) fn told(&self, error: Error, strict: bool) -> Error {
        let Some(no) = error.refusal() else {
            return error;
        };
        let code = no.code.as_ref();
        if [GENERAL, &self.options.refuses, &self.goes_on]
            .iter()
            .any(|codes| codes.contains(&code))
        {
            return error;
        }
        let why = format!(
            "{} was refused with {code}, which its route does not say: .refuses(&[{code:?}])",
            self.action.name
        );
        if strict {
            return anyhow::anyhow!(why).into();
        }
        tracing::warn!("{why}");
        error
    }
}

/// Says of each id in it which kind of record it is of, as the system calls it; nothing where it is of none.
fn of_kinds(schema: &mut Value, kinds: &Kinds) {
    match schema {
        Value::Object(all) => {
            if let Some(kind) = all.get("x-of").and_then(Value::as_str) {
                match kinds.of_type(kind) {
                    Some(kind) => all.insert("x-of".to_owned(), kind.name.into()),
                    None => all.remove("x-of"),
                };
            }
            all.values_mut().for_each(|inner| of_kinds(inner, kinds));
        }
        Value::Array(all) => all.iter_mut().for_each(|inner| of_kinds(inner, kinds)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
