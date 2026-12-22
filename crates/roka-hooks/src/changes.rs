//! `GET /api/changes`: what became of records of some kinds, of those the caller sees, in an order in which nothing is passed by.
//! Only which one, what was done, and its version: the rest he fetches as himself. A deleted one is told to who would have seen it
//! as the audit kept it. Nothing new: an empty page at once; whoever wants to wait asks for it live (`Accept: text/event-stream`)
//! and is sent it again when one of the kinds changes.

use std::collections::BTreeMap;

use jiff::Timestamp;
use roka_core::{Reader, Record, Refusal, Result, Schema, Topic};
use roka_web::{Json, Query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Read at most in one go, before what he does not see is left out.
const PAGE: i64 = 200;

#[derive(Deserialize, Schema)]
pub(crate) struct Asked {
    /// The `after` of the page before; none: from now on.
    #[check(length = 1..=100)]
    after: Option<String>,
    /// The kinds, apart by commas: `order,product`.
    #[check(length = 1..=500)]
    kinds: String,
}

#[derive(Serialize, Schema)]
pub(crate) struct Changes {
    data: Vec<Change>,
    /// What to ask with next.
    after: String,
}

#[derive(Serialize, Schema)]
pub(crate) struct Change {
    kind: String,
    id: Uuid,
    /// insert, update or delete.
    op: String,
    version: Option<i64>,
    at: Timestamp,
}

#[derive(Record)]
struct Line {
    id: Uuid,
    xid: String,
    kind: String,
    record_id: Uuid,
    op: String,
    at: Timestamp,
    changes: Option<Value>,
}

#[derive(Record)]
struct Now {
    xid: String,
}

pub(crate) async fn changes(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Changes>> {
    db.account()?;
    let kinds: Vec<String> = asked
        .kinds
        .split(',')
        .map(|k| k.trim().to_owned())
        .collect();
    for kind in &kinds {
        if db.context().kinds.get(kind).is_none() {
            return Err(Refusal::new(422, "kind_unknown").into());
        }
        db.watch(Topic::new(kind.clone()));
    }
    let Some(after) = &asked.after else {
        // From now on: all that comes after the oldest transaction still under way.
        let now: Now = db
            .one("SELECT roka_hooks.horizon()::text AS xid", &[])
            .await?;
        return Ok(Json(Changes {
            data: Vec::new(),
            after: format!("{}:{}", now.xid, Uuid::nil()),
        }));
    };
    let (xid, id) = after
        .split_once(':')
        .and_then(|(x, i)| Some((x.parse::<u64>().ok()?, i.parse::<Uuid>().ok()?)))
        .ok_or_else(|| Refusal::new(422, "after_invalid"))?;
    // A cursor from before the database was put back into another cluster, which counts its transactions anew: what it had read
    // is of moment 0 there now.
    let ahead: bool = db
        .scalar(
            "SELECT $1::text::xid8 > pg_snapshot_xmax(pg_current_snapshot())",
            &[&xid.to_string()],
        )
        .await?;
    let xid = if ahead {
        "0".to_owned()
    } else {
        xid.to_string()
    };
    let lines: Vec<Line> = db
        .all(
            "SELECT id, xid::text, kind, record_id, op, at, changes FROM roka.audit
             WHERE op IS NOT NULL AND (xid, id) > ($1::text::xid8, $2) AND xid < roka_hooks.horizon() AND kind = ANY ($3)
             ORDER BY xid, id LIMIT $4",
            &[&xid, &id, &kinds, &PAGE],
        )
        .await?;
    let next = match lines.last() {
        Some(last) if lines.len() as i64 == PAGE => format!("{}:{}", last.xid, last.id),
        _ => {
            let now: Now = db
                .one(
                    "SELECT greatest($1::text::xid8, roka_hooks.horizon())::text AS xid",
                    &[&xid],
                )
                .await?;
            let at = if now.xid == xid {
                lines.last().map_or(id, |l| l.id)
            } else {
                Uuid::nil()
            };
            format!("{}:{at}", now.xid)
        }
    };
    // Those he sees as they are, kind by kind in one statement; the deleted by what the audit kept of them.
    let mut alive: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for line in lines.iter().filter(|l| l.op != "delete") {
        alive.entry(&line.kind).or_default().push(line.record_id);
    }
    let mut seen = std::collections::HashSet::new();
    for (name, ids) in alive {
        let kind = db
            .context()
            .kinds
            .get(name)
            .ok_or_else(Refusal::not_found)?;
        seen.extend((kind.which)(db.clone(), ids).await?);
    }
    let mut data = Vec::new();
    for line in lines {
        let sees = if line.op == "delete" {
            let kind = db
                .context()
                .kinds
                .get(&line.kind)
                .ok_or_else(Refusal::not_found)?;
            (kind.saw)(db.clone(), as_it_was(line.changes.as_ref(), line.record_id)).await?
        } else {
            seen.contains(&line.record_id)
        };
        if sees {
            data.push(Change {
                version: crate::out::version_of(
                    db.context().kinds.get(&line.kind).and_then(|k| k.version),
                    &line.op,
                    line.changes.as_ref(),
                ),
                kind: line.kind,
                id: line.record_id,
                op: line.op,
                at: line.at,
            });
        }
    }
    Ok(Json(Changes { data, after: next }))
}

/// A record that is gone, field by field as the audit kept it.
pub(crate) fn as_it_was(changes: Option<&Value>, id: Uuid) -> Value {
    let mut fields: Map<String, Value> = changes
        .and_then(Value::as_object)
        .map(|all| {
            all.iter()
                .map(|(name, pair)| (name.clone(), pair.get(0).cloned().unwrap_or(Value::Null)))
                .collect()
        })
        .unwrap_or_default();
    fields.insert("id".to_owned(), json!(id));
    Value::Object(fields)
}
