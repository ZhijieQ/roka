use std::collections::{BTreeMap, HashSet};

use jiff::Timestamp;
use roka_core::{Error, InOrder, Kind, Params, Reader, Record, Refusal, Result, Schema, Sought};
use roka_web::{Json, Query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::told::{Told, told};

const PAGE: i64 = 200;
const PAGES: usize = 20;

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

#[derive(Clone, Debug, Record)]
pub(crate) struct Place {
    pub xid: String,
    pub id: Uuid,
}

#[derive(Record)]
pub(crate) struct Line {
    pub id: Uuid,
    pub xid: String,
    pub kind: String,
    pub record_id: Uuid,
    pub op: String,
    pub at: Timestamp,
    pub changes: Option<Value>,
    pub turn: Option<i64>,
}

impl Line {
    fn at_in_order(&self) -> (u64, Uuid) {
        (self.xid.parse().unwrap_or_default(), self.id)
    }
}

pub(crate) async fn horizon(db: &Reader) -> Result<String> {
    db.scalar("SELECT roka_hooks.horizon()::text", &[]).await
}

pub(crate) async fn since(
    db: &Reader,
    from: &Place,
    up_to: &str,
    kinds: &[String],
    most: i64,
) -> Result<(Vec<Line>, Place, bool)> {
    let number = |xid: &str| xid.parse::<u64>().unwrap_or_default();
    let sought = Sought {
        way: InOrder::AsWritten,
        after: Some((number(&from.xid), from.id)),
        until: Some((number(up_to), Uuid::nil())),
        ..Sought::newest("audit", usize::try_from(most).unwrap_or(usize::MAX))
    };
    let sql = "SELECT id, xid::text, kind, record_id, op, at, changes, turn FROM roka.audit
         WHERE op IS NOT NULL AND (xid, id) > ($4::text::xid8, $5) AND xid < $1::text::xid8 AND kind = ANY ($2)
         ORDER BY xid, id LIMIT $3";
    let (lines, stopped) = db
        .in_order(sought, Line::at_in_order, (sql, &[&up_to, &kinds, &most]))
        .await?;
    if let Some((xid, id)) = stopped {
        let xid = xid.to_string();
        return Ok((lines, Place { xid, id }, true));
    }
    let more = i64::try_from(lines.len()).unwrap_or(i64::MAX) >= most;
    let next = match lines.last() {
        Some(last) if more => Place {
            xid: last.xid.clone(),
            id: last.id,
        },
        _ => {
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

#[derive(Record)]
struct Tail {
    up_to: String,
    ahead: bool,
}

fn place(after: &str) -> Result<Place> {
    let at = after
        .split_once(':')
        .and_then(|(x, i)| Some((x.parse::<u64>().ok()?, i.parse::<Uuid>().ok()?)));
    let (xid, id) = at.ok_or_else(|| Refusal::new(422, "after_invalid"))?;
    Ok(Place {
        xid: xid.to_string(),
        id,
    })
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
        db.watch(told(kind));
    }
    if db.is_live() {
        db.context().shared::<Told>()?.waits(&kinds);
    }
    let sight = db.caller().sight(db.context());
    let written = |at: Place| format!("{}:{}", at.xid, at.id);
    let read = asked.after.as_deref().map(place).transpose()?;
    let read = read.as_ref().map(|read| &read.xid);
    let Tail { up_to, ahead } = db
        .one(
            "SELECT h::text AS up_to,
               coalesce($1::text::xid8 > pg_snapshot_xmax(pg_current_snapshot()), false) AS ahead
             FROM roka_hooks.horizon() AS h",
            &[&read],
        )
        .await?;
    let from_moment = |xid: &str| Place {
        xid: xid.to_owned(),
        id: Uuid::nil(),
    };
    let now = written(from_moment(&up_to));
    let after = db.from_the_first(match asked.after {
        Some(_) if ahead => written(from_moment("0")),
        Some(after) => after,
        None => now.clone(),
    });
    let nothing = |after| Changes {
        data: Vec::new(),
        after,
        sight: sight.clone(),
    };
    let from = db.passed().unwrap_or_else(|| after.clone());
    if from == now {
        return Ok(Json(nothing(after)));
    }
    let mut from = place(&from)?;
    db.look_anew()?;
    for _ in 0..if db.is_live() { PAGES } else { 1 } {
        let (lines, next, more) = since(&db, &from, &up_to, &kinds, PAGE).await?;
        let data = seen(&db, lines).await?;
        if !db.is_live() || !data.is_empty() {
            let after = written(next);
            return Ok(Json(Changes { data, after, sight }));
        }
        from = next;
        if !more {
            db.passes(written(from));
            return Ok(Json(nothing(after)));
        }
    }
    db.passes(written(from));
    db.is_not_all();
    Ok(Json(nothing(after)))
}

async fn seen(db: &Reader, lines: Vec<Line>) -> Result<Vec<Change>> {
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
    let (mut seen, mut saw, mut lost) = (HashSet::new(), HashSet::new(), HashSet::new());
    for (name, were) in gone {
        saw.extend((kind_of(db, name)?.saw)(db.clone(), were).await?);
    }
    for (name, ids) in alive {
        let kind = kind_of(db, name)?;
        seen.extend((kind.which)(db.clone(), ids).await?);
        let others = lines.iter().filter(|line| {
            line.kind == name && !seen.contains(&line.record_id) && !saw.contains(&line.record_id)
        });
        lost.extend(lost_to(db, &kind, others.collect()).await?);
    }
    let mut data = Vec::new();
    for line in lines {
        let of = if line.op == "delete" { &saw } else { &seen };
        if of.contains(&line.record_id) || lost.contains(&line.id) {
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
    Ok(data)
}

fn kind_of(db: &Reader, name: &str) -> Result<Kind> {
    let kind = db.context().kinds.get(name);
    kind.ok_or_else(|| Error::from(Refusal::not_found()))
}

async fn lost_to(db: &Reader, kind: &Kind, lines: Vec<&Line>) -> Result<Vec<Uuid>> {
    let rule = (kind.visible)(db, "its.", &mut Params::default());
    let asked = |line: &&&Line| {
        let fields = line.changes.as_ref().and_then(Value::as_object);
        fields.is_some_and(|all| all.keys().any(|one| rule.contains(&format!("its.{one}"))))
    };
    let moved: HashSet<Uuid> = lines.iter().filter(asked).map(|l| l.record_id).collect();
    let mut firsts: BTreeMap<Uuid, &Line> = BTreeMap::new();
    for line in lines {
        if moved.contains(&line.record_id) {
            firsts.entry(line.record_id).or_insert(line);
        }
    }
    firsts.retain(|_, line| line.op == "update");
    let Some(from) = firsts.values().min_by_key(|line| line.at_in_order()) else {
        return Ok(Vec::new());
    };
    let ids: Vec<Uuid> = firsts.keys().copied().collect();
    for id in &ids {
        db.undo_rows("audit", *id).await?;
    }
    let since: Vec<Line> = db
        .all(
            "SELECT id, xid::text, kind, record_id, op, at, changes, turn FROM roka.audit
             WHERE op IS NOT NULL AND kind = $1 AND record_id = ANY ($2) AND (xid, id) >= ($3::text::xid8, $4)
             ORDER BY xid DESC, id DESC",
            &[&kind.name, &ids, &from.xid, &from.id],
        )
        .await?;
    let mut were: BTreeMap<Uuid, Map<String, Value>> = BTreeMap::new();
    for line in &since {
        let first = firsts.get(&line.record_id);
        if first.is_some_and(|first| line.at_in_order() >= first.at_in_order())
            && let Value::Object(was) = as_it_was(line.changes.as_ref(), line.record_id)
        {
            were.entry(line.record_id).or_default().extend(was);
        }
    }
    let were = were.into_values().map(Value::Object).collect();
    let his = (kind.saw)(db.clone(), were).await?;
    Ok(his
        .iter()
        .filter_map(|id| firsts.get(id))
        .map(|line| line.id)
        .collect())
}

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
