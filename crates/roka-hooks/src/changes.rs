//! `GET /api/changes`: what became of records of some kinds, of those the caller sees, in an order in which nothing is passed by.
//! Only which one, what was done, and its version: the rest he fetches as himself. A deleted one is told to who would have seen it
//! as the audit kept it. Nothing new: an empty page at once; whoever wants to wait asks for it live (`Accept: text/event-stream`)
//! and is sent it again when one of the kinds changes.

use std::collections::{BTreeMap, HashSet};

use jiff::Timestamp;
use roka_core::{Error, Reader, Record, Refusal, Result, Schema, Topic};
use roka_web::{Json, Query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Read at most in one go, before what he does not see is left out.
const PAGE: i64 = 200;

#[derive(Deserialize, Schema)]
pub(crate) struct Asked {
    /// The `after` of the page before; none: from now on, and where it is sent live from its first answer on.
    #[check(length = 1..=100)]
    after: Option<String>,
    /// The kinds, apart by commas: `order,product`.
    #[check(length = 1..=500)]
    kinds: String,
}

#[derive(Serialize, Schema)]
#[schema(name = "ChangesSeen")]
pub(crate) struct Changes {
    data: Vec<Change>,
    /// What to ask with next.
    after: String,
    /// Another than before: what the caller may see has become another, and whatever he keeps of what he fetched is to be fetched
    /// anew. The same as in `GET /api/me`.
    sight: String,
}

#[derive(Serialize, Schema)]
#[schema(name = "ChangeSeen")]
pub(crate) struct Change {
    kind: String,
    id: Uuid,
    /// insert, update or delete.
    op: String,
    version: Option<i64>,
    at: Timestamp,
}

/// Where somebody has read to: all of the transactions before `xid`, and of `xid` itself the changes up to `id`.
#[derive(Clone, Debug, Record)]
pub(crate) struct Place {
    pub xid: String,
    pub id: Uuid,
}

/// One line of the audit that says what became of a record.
#[derive(Record)]
pub(crate) struct Line {
    pub id: Uuid,
    pub xid: String,
    pub kind: String,
    pub record_id: Uuid,
    pub op: String,
    pub at: Timestamp,
    pub changes: Option<Value>,
}

/// How far what changed can be told by now. What is read up to there has to be read by a later look than this one: a transaction
/// that was under way for this one and has ended since is not behind the point given, and its changes are not in what this one sees.
pub(crate) async fn horizon(db: &Reader) -> Result<String> {
    db.scalar("SELECT roka_hooks.horizon()::text", &[]).await
}

/// What became of records of these kinds from `from` on up to a [`horizon`] taken before, `most` at once; with where to go on from,
/// and whether there may be more by then.
pub(crate) async fn since(
    db: &Reader,
    from: &Place,
    up_to: &str,
    kinds: &[String],
    most: i64,
) -> Result<(Vec<Line>, Place, bool)> {
    let lines: Vec<Line> = db
        .all(
            "SELECT id, xid::text, kind, record_id, op, at, changes FROM roka.audit
             WHERE op IS NOT NULL AND (xid, id) > ($1::text::xid8, $2) AND xid < $3::text::xid8 AND kind = ANY ($4)
             ORDER BY xid, id LIMIT $5",
            &[&from.xid, &from.id, &up_to, &kinds, &most],
        )
        .await?;
    let more = i64::try_from(lines.len()).unwrap_or(i64::MAX) >= most;
    let next = match lines.last() {
        Some(last) if more => Place {
            xid: last.xid.clone(),
            id: last.id,
        },
        // All before the point was read, of the kinds that are wanted: what comes later is after it.
        _ => {
            let number = |xid: &str| xid.parse::<u64>().unwrap_or_default();
            if number(up_to) > number(&from.xid) {
                Place {
                    xid: up_to.to_owned(),
                    id: Uuid::nil(),
                }
            } else {
                from.clone()
            }
        }
    };
    Ok((lines, next, more))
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
    let sight = db.caller().sight(db.context());
    let written = |at: Place| format!("{}:{}", at.xid, at.id);
    let up_to = horizon(&db).await?;
    // From now on: all that comes after the oldest transaction still under way.
    let now = written(Place {
        xid: up_to.clone(),
        id: Uuid::nil(),
    });
    let after = match asked.after {
        Some(after) => after,
        None => db.from_the_first(now.clone()),
    };
    if after == now {
        return Ok(Json(Changes {
            data: Vec::new(),
            after,
            sight,
        }));
    }
    let mut from = after
        .split_once(':')
        .and_then(|(x, i)| Some((x.parse::<u64>().ok()?, i.parse::<Uuid>().ok()?)))
        .map(|(xid, id)| Place {
            xid: xid.to_string(),
            id,
        })
        .ok_or_else(|| Refusal::new(422, "after_invalid"))?;
    db.look_anew()?;
    // A cursor from before the database was put back into another cluster, which counts its transactions anew: what it had read
    // is of moment 0 there now.
    let ahead: bool = db
        .scalar(
            "SELECT $1::text::xid8 > pg_snapshot_xmax(pg_current_snapshot())",
            &[&from.xid],
        )
        .await?;
    if ahead {
        "0".clone_into(&mut from.xid);
    }
    let (lines, next, _) = since(&db, &from, &up_to, &kinds, PAGE).await?;
    // Those he sees as they are, kind by kind in one statement; the deleted by what the audit kept of them.
    let mut alive: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    let mut gone: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for line in &lines {
        if line.op == "delete" {
            let was = as_it_was(line.changes.as_ref(), line.record_id);
            gone.entry(&line.kind).or_default().push(was);
        } else {
            alive.entry(&line.kind).or_default().push(line.record_id);
        }
    }
    let kind_of = |name: &str| {
        let kind = db.context().kinds.get(name);
        kind.ok_or_else(|| Error::from(Refusal::not_found()))
    };
    let (mut seen, mut saw) = (HashSet::new(), HashSet::new());
    for (name, ids) in alive {
        seen.extend((kind_of(name)?.which)(db.clone(), ids).await?);
    }
    for (name, were) in gone {
        saw.extend((kind_of(name)?.saw)(db.clone(), were).await?);
    }
    let mut data = Vec::new();
    for line in lines {
        let of = if line.op == "delete" { &saw } else { &seen };
        if of.contains(&line.record_id) {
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
    Ok(Json(Changes {
        data,
        after: written(next),
        sight,
    }))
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
