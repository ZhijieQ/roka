//! What a transaction did to each record, for the audit: one line a record, however many times it was written.

use std::collections::HashMap;

use serde_json::{Map, Value as Json};
use uuid::Uuid;

use crate::ByRight;

/// What the rows that belong to a record are under in what changed of it: `parts.<table>`, `{"removed": […], "added": […]}`.
/// Everything else there is a field, `[before, after]`.
pub(crate) const PARTS: &str = "parts.";

#[derive(Clone)]
pub(crate) struct Touched {
    pub kind: &'static str,
    pub id: Uuid,
    pub changes: Option<Map<String, Json>>,
    /// Whose personal data is among the changes, and in which of them.
    pub personal: Option<(Uuid, Vec<String>)>,
    pub op: Option<&'static str>,
    /// Why it was locked past what the caller sees.
    pub unchecked: Option<&'static str>,
    /// By whose right it was locked, where the operation asked for one: that of somebody he stands in for, or his own.
    pub by_right: Option<ByRight>,
}

/// In the order they were first touched.
#[derive(Clone, Default)]
pub(crate) struct AllTouched {
    all: Vec<Touched>,
    at: HashMap<(&'static str, Uuid), usize>,
}

impl AllTouched {
    pub(super) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// What was done to it before in this transaction and this now are one: from how it was at first to how it is now. Not where
    /// the personal data is of one before and of another now: a line of the audit is about one.
    pub(super) fn push(&mut self, one: Touched) {
        let at = (one.kind, one.id);
        let of = |it: &Touched| it.personal.as_ref().map(|(of, _)| *of);
        let before = self.at.get(&at).and_then(|i| self.all.get_mut(*i));
        match before {
            Some(was) if of(was).is_none() || of(&one).is_none() || of(was) == of(&one) => {
                was.then(one);
            }
            _ => {
                self.at.insert(at, self.all.len());
                self.all.push(one);
            }
        }
    }

    pub(super) fn each(&self) -> impl Iterator<Item = (&'static str, Uuid)> + '_ {
        let done = self.all.iter().filter(|one| one.op.is_some());
        done.map(|one| (one.kind, one.id))
    }

    pub(crate) fn into_vec(self) -> Vec<Touched> {
        self.all
    }
}

impl Touched {
    fn then(&mut self, now: Self) {
        self.unchecked = now.unchecked.or(self.unchecked);
        self.by_right = now.by_right.or(self.by_right.take());
        // Only spoken of now: it says nothing more.
        if now.op.is_none() {
            return;
        }
        let was = self.changes.take().unwrap_or_default();
        if now.op == Some("update") && self.op == Some("update") {
            let mut all = was;
            for (field, change) in now.changes.unwrap_or_default() {
                let one = match all.remove(&field) {
                    None => Some(change),
                    Some(before) if field.starts_with(PARTS) => rows(before, change),
                    Some(before) => from_first(&before, change).filter(|c| c[0] != c[1]),
                };
                if let Some(one) = one {
                    all.insert(field, one);
                }
            }
            let mut personal = self.personal.take();
            match (&mut personal, now.personal) {
                (Some((_, fields)), Some((_, more))) => fields.extend(more),
                (none, more) => *none = none.take().or(more),
            }
            self.personal = personal.map(|(of, mut fields)| {
                fields.retain(|field| all.contains_key(field));
                fields.sort();
                fields.dedup();
                (of, fields)
            });
            self.changes = Some(all);
            return;
        }
        // Gone: what it was is what it was before any of this.
        self.changes = now.changes.map(|gone| {
            let first = |(field, change)| {
                let change = match was.get(&field) {
                    Some(before) => from_first(before, change).unwrap_or(Json::Null),
                    None => change,
                };
                (field, change)
            };
            gone.into_iter().map(first).collect()
        });
        self.op = now.op;
        self.personal = now.personal;
    }
}

/// A field that changed twice: from what it was first to what it is now.
fn from_first(before: &Json, change: Json) -> Option<Json> {
    let first = before.get(0)?.clone();
    let last = change.get(1)?.clone();
    Some(Json::Array(vec![first, last]))
}

/// Rows that changed twice: one put in and taken away again was never there for anybody.
fn rows(before: Json, change: Json) -> Option<Json> {
    let of = |mut it: Json, name: &str| match it.get_mut(name).map(Json::take) {
        Some(Json::Array(rows)) => rows,
        _ => Vec::new(),
    };
    let (mut removed, mut added) = (of(before.clone(), "removed"), of(before, "added"));
    for row in of(change.clone(), "removed") {
        match added.iter().position(|one| *one == row) {
            Some(at) => drop(added.remove(at)),
            None => removed.push(row),
        }
    }
    for row in of(change, "added") {
        match removed.iter().position(|one| *one == row) {
            Some(at) => drop(removed.remove(at)),
            None => added.push(row),
        }
    }
    (!removed.is_empty() || !added.is_empty())
        .then(|| serde_json::json!({"removed": removed, "added": added}))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, reason = "a test stops where it is wrong")]
    use serde_json::json;

    use super::*;

    const ORDER: Uuid = Uuid::from_u128(1);
    const ANN: Uuid = Uuid::from_u128(2);
    const BOB: Uuid = Uuid::from_u128(3);

    fn touch(op: &'static str, changes: Json, personal: Option<(Uuid, &str)>) -> Touched {
        Touched {
            kind: "order",
            id: ORDER,
            changes: changes.as_object().cloned(),
            personal: personal.map(|(of, field)| (of, vec![field.to_owned()])),
            op: Some(op),
            unchecked: None,
            by_right: None,
        }
    }
    fn all(each: Vec<Touched>) -> Vec<(Option<&'static str>, Json)> {
        let mut all = AllTouched::default();
        for one in each {
            all.push(one);
        }
        let told = |one: Touched| (one.op, one.changes.map_or(Json::Null, Json::Object));
        all.into_vec().into_iter().map(told).collect()
    }

    #[test]
    fn a_record_and_its_rows_changed_together_are_one_line() {
        let lines = json!({"parts.shop.line": {"removed": [{"n": 1}], "added": [{"n": 2}]}});
        let told = all(vec![
            touch("update", lines, None),
            touch("update", json!({"state": ["open", "paid"]}), None),
        ]);
        assert_eq!(
            told,
            [(
                Some("update"),
                json!({
                    "parts.shop.line": {"removed": [{"n": 1}], "added": [{"n": 2}]},
                    "state": ["open", "paid"],
                })
            )]
        );
    }

    #[test]
    fn changed_twice_is_from_first_to_last_and_changed_back_is_no_change() {
        let told = all(vec![
            touch(
                "update",
                json!({"state": ["a", "b"], "note": ["", "x"]}),
                None,
            ),
            touch(
                "update",
                json!({"state": ["b", "c"], "note": ["x", ""]}),
                None,
            ),
        ]);
        assert_eq!(told, [(Some("update"), json!({"state": ["a", "c"]}))]);
        let rows = |removed: Json, added: Json| {
            touch(
                "update",
                json!({"parts.l": {"removed": removed, "added": added}}),
                None,
            )
        };
        let told = all(vec![
            rows(json!([1]), json!([2, 2])),
            rows(json!([2]), json!([1, 3])),
        ]);
        assert_eq!(
            told,
            [(
                Some("update"),
                json!({"parts.l": {"removed": [], "added": [2, 3]}})
            )]
        );
    }

    #[test]
    fn gone_it_is_told_as_it_was_before_all_of_it() {
        let told = all(vec![
            touch("update", json!({"state": ["a", "b"]}), None),
            touch(
                "delete",
                json!({"state": ["b", null], "n": [1, null]}),
                None,
            ),
        ]);
        assert_eq!(
            told,
            [(
                Some("delete"),
                json!({"state": ["a", null], "n": [1, null]})
            )]
        );
    }

    #[test]
    fn personal_data_of_two_people_stands_on_two_lines() {
        let name = |of, was: &str, is: &str| {
            touch("update", json!({"name": [was, is]}), Some((of, "name")))
        };
        assert_eq!(all(vec![name(ANN, "a", "b"), name(BOB, "b", "c")]).len(), 2);
        let mut one = AllTouched::default();
        one.push(name(ANN, "a", "b"));
        one.push(touch(
            "update",
            json!({"parts.l": {"removed": [], "added": [1]}}),
            Some((ANN, "parts.l")),
        ));
        let one = one.into_vec();
        assert_eq!(one.len(), 1);
        assert_eq!(
            one[0].personal,
            Some((ANN, vec!["name".to_owned(), "parts.l".to_owned()]))
        );
    }
}
