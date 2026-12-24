//! What happened to one record, out of the audit, for whom its kind lets see it ([`Resource::history`]).

use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Map, Value as Json, json};
use uuid::Uuid;

use crate::{
    Account, Id, Params, Pointer, Reader, Refusal, Resource, Result, Schema, label::shown,
    tx::PARTS,
};

/// How many there are at a time.
const PAGE: usize = 50;

/// Something that was done to a record.
#[derive(Debug, Serialize)]
pub struct Happened {
    pub id: Uuid,
    pub at: Timestamp,
    /// `orders.cancel`.
    pub action: String,
    /// What became of it: `insert`, `update`, `delete`; none where it was only about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    /// By whose right; none: the system by itself.
    pub account_id: Option<Id<Account>>,
    /// Who did it, where that is somebody else: one who stood in for him.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acting_id: Option<Id<Account>>,
    /// person, program, assistant, system.
    pub way: String,
    /// Field: what it was and what it became. A field he does not see whole is left out.
    pub changes: Map<String, Json>,
    /// What whoever did it said of it, or the code ([`crate::Tx::note`]): why.
    pub notes: Map<String, Json>,
}

/// The newest first.
#[derive(Debug, Serialize)]
pub struct History {
    pub data: Vec<Happened>,
    /// The `after` of the next page; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<Uuid>,
}

impl Schema for History {
    fn schema() -> Json {
        json!({"type": "object", "title": "History", "required": ["data"], "properties": {
            "data": {"type": "array", "items": {"type": "object", "title": "Happened", "required": ["id", "at", "action", "way", "changes", "notes"], "properties": {
                "id": Uuid::schema(),
                "at": Timestamp::schema(),
                "action": {"type": "string"},
                "op": {"type": "string", "enum": ["insert", "update", "delete"]},
                "account_id": Option::<Uuid>::schema(),
                "acting_id": {"type": "string", "format": "uuid", "description": "Who did it, where that is somebody else: one who stood in for the account; left out otherwise."},
                "way": {"type": "string", "enum": ["person", "program", "assistant", "system"]},
                "changes": {"type": "object", "description": "By field: what it was and what it became. A field the caller does not see whole is left out.", "additionalProperties": {"type": "array"}},
                "notes": {"type": "object", "description": "What was said of it as it was done, by name: why.", "additionalProperties": true}
            }}},
            "next": {"type": "string", "format": "uuid", "description": "The after of the next page; left out at the end."}
        }})
    }
}

/// Whether a note is one of the code: those Roka writes itself are not shown.
fn ours(name: &str) -> bool {
    !name.starts_with(crate::tx::RESERVED)
}

/// What was said of something done, out of its line in the audit; none where nothing was.
pub fn said(detail: Json) -> Option<Json> {
    let Json::Object(mut notes) = detail else {
        return None;
    };
    notes.retain(|name, _| ours(name));
    (!notes.is_empty()).then_some(Json::Object(notes))
}

/// What is otherwise than before, each field `[before, now]`: for the note of what has no history of its own.
pub fn changed<const N: usize>(fields: [(&str, Json, Json); N]) -> Json {
    fields
        .into_iter()
        .filter(|(_, before, now)| before != now)
        .map(|(name, before, now)| (name.to_owned(), Json::Array(vec![before, now])))
        .collect::<Map<_, _>>()
        .into()
}

fn id_in(value: &Json) -> Option<Uuid> {
    value.as_str()?.parse().ok()
}

/// Every value among the changes that names another record by what that is called ([`crate::Ref`]), with the type it names.
fn each_named<T: Resource>(
    kinds: &crate::Kinds,
    all: &mut [Happened],
    does: &mut impl FnMut(&'static str, &mut Json),
) {
    let labelled = |points: &'static [Pointer]| points.iter().filter(|one| one.labelled);
    for changes in all.iter_mut().map(|one| &mut one.changes) {
        for one in labelled(T::points()) {
            let both = changes.get_mut(one.field).and_then(Json::as_array_mut);
            both.into_iter()
                .flatten()
                .for_each(|value| does(one.to, value));
        }
        for part in kinds.parts().filter(|part| part.of == T::NAME) {
            let Some(rows) = changes.get_mut(&format!("{PARTS}{}", part.table)) else {
                continue;
            };
            let rows = rows.as_object_mut().into_iter();
            let rows = rows.flat_map(|sets| sets.values_mut());
            let rows = rows.filter_map(Json::as_array_mut).flatten();
            for row in rows {
                for one in labelled((part.points)()) {
                    if let Some(value) = row.get_mut(one.field) {
                        does(one.to, value);
                    }
                }
            }
        }
    }
}

impl Reader {
    /// What was done to a record, the newest first, from behind `after` on. 404 where he does not see the record or its kind has no
    /// history for anybody; 403 where he sees it and not its history.
    pub(crate) async fn history_of<T: Resource>(
        &self,
        id: Id<T>,
        after: Option<Uuid>,
    ) -> Result<History> {
        self.known::<T>()?;
        let who = T::history().ok_or_else(Refusal::not_found)?;
        self.watch(id);
        let mut params = Params::default();
        let at = params.add(id);
        let visible = self.rule(&T::visible(), &mut params);
        let mut says = |rule: &crate::Rule<T>| self.aside(rule, &mut params);
        let mut lets = vec![format!("({}) IS TRUE", says(&who))];
        let fields = T::fields_seen();
        lets.extend(
            fields
                .iter()
                .map(|field| format!("({}) IS TRUE", says(&field.who))),
        );
        let sql = format!(
            "SELECT {} FROM {} WHERE id = {at} AND {visible}",
            lets.join(", "),
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        if !row.try_get::<_, bool>(0)? {
            return Err(self.lacking(&who).into());
        }
        let mut not_whole = Vec::new();
        for (nth, field) in fields.iter().enumerate() {
            if !row.try_get::<_, bool>(nth + 1)? {
                not_whole.push(field.name());
            }
        }
        // Its making was written down without what it was made with, for that stood on the record. What of it became another since is
        // told there now: it is what the first change of each field came from.
        let began = "SELECT jsonb_object_agg(field, jsonb_build_array(NULL, was)) FROM (SELECT DISTINCT ON (one.key) one.key AS field, one.value -> 0 AS was FROM roka.audit since, jsonb_each(since.changes) one WHERE since.record_id = $1 AND since.kind = roka.audit.kind AND since.op = 'update' AND since.outcome = 'done' AND jsonb_typeof(one.value) = 'array' ORDER BY one.key, since.id) first WHERE was <> 'null'";
        // Each part by its index, and no more of it than a page.
        let part = |these: &str| {
            format!(
                "(SELECT id, at, action, op, account_id, acting_id, way, CASE WHEN op = 'insert' THEN ({began}) ELSE changes END AS changes, detail FROM roka.audit
                 WHERE record_id = $1 AND {these} AND outcome = 'done' AND ($2::uuid IS NULL OR id < $2) ORDER BY id DESC LIMIT {})",
                PAGE + 1
            )
        };
        let mut params = Params::default();
        params.add(id);
        params.add(after);
        let own = format!("kind = {} AND op IS NOT NULL", params.add(T::NAME));
        let mut parts = vec![part(&own)];
        for (kind, operations) in T::history_with() {
            let (kind, operations) = (params.add(*kind), params.add(*operations));
            let theirs = format!("kind = {kind} AND starts_with(action, {operations})");
            parts.push(part(&theirs));
        }
        let mut sql = parts.join(" UNION ALL ");
        if parts.len() > 1 {
            sql += &format!(" ORDER BY id DESC LIMIT {}", PAGE + 1);
        }
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let more = rows.len() > PAGE;
        let mut data = rows
            .iter()
            .take(PAGE)
            .map(|row| {
                let object = |name| {
                    Ok::<_, crate::Error>(match row.try_get::<_, Option<Json>>(name)? {
                        Some(Json::Object(all)) => all,
                        _ => Map::new(),
                    })
                };
                let (mut changes, mut notes) = (object("changes")?, object("detail")?);
                notes.retain(|name, _| ours(name));
                changes.retain(|name, _| !not_whole.contains(&name.as_str()));
                Ok(Happened {
                    id: row.try_get("id")?,
                    at: row.try_get("at")?,
                    action: row.try_get("action")?,
                    op: row.try_get("op")?,
                    account_id: row.try_get("account_id")?,
                    acting_id: row.try_get("acting_id")?,
                    way: row.try_get("way")?,
                    changes,
                    notes,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.name_changes::<T>(&mut data).await?;
        let next = data.last().filter(|_| more).map(|last| last.id);
        Ok(History { data, next })
    }

    /// What a field named and names is told as the record itself tells it: by what that is called, and as nothing where he does not
    /// see it. The same in the rows that belong to it.
    async fn name_changes<T: Resource>(&self, all: &mut [Happened]) -> Result<()> {
        let kinds = &self.context().kinds;
        let mut named = Vec::new();
        each_named::<T>(kinds, all, &mut |of, value| {
            named.extend(id_in(value).map(|id| (of, id)));
        });
        if named.is_empty() {
            return Ok(());
        }
        let labels = self.labels(named).await?;
        each_named::<T>(kinds, all, &mut |of, value| {
            if let Some(id) = id_in(value) {
                *value = shown(&labels, of, id);
            }
        });
        Ok(())
    }
}
