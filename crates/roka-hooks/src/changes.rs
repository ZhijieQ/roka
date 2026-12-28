//! `GET /api/changes`: what became of records of some kinds, of those the caller sees, in an order in which nothing is passed by.
//! Only which one, what was done, and its version: the rest he fetches as himself. A deleted one is told to who would have seen it
//! as the audit kept it, and one that a change took from him to who saw it before: he has it still, and is to let it go. Nothing new: an empty page at once; whoever wants to wait asks for it live (`Accept: text/event-stream`)
//! and is sent it again when something he sees changes. Of what he does not see he is not told that there was a change either: the
//! answer stays as it was, and how far it was read is kept here.

use std::collections::{BTreeMap, HashSet};

use jiff::Timestamp;
use roka_core::{
    Error, InOrder, Kind, Params, Reader, Record, Refusal, Result, Schema, Sought, Topic,
};
use roka_web::{Json, Query};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Read at most in one go, before what he does not see is left out.
const PAGE: i64 = 200;
/// Of an answer that is sent live, where nothing of what was read is for him: so often it reads on at once, and then after a moment.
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
    pub turn: Option<i64>,
}

impl Line {
    /// The order in which they are told.
    fn at_in_order(&self) -> (u64, Uuid) {
        (self.xid.parse().unwrap_or_default(), self.id)
    }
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
        // All before the point was read, of the kinds that are wanted: what comes later is after it.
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

/// What there is to be told by now, for who has read to somewhere.
#[derive(Record)]
struct Tail {
    /// The [`horizon`].
    up_to: String,
    /// Something is still under way before what others may have done since: that is told once it is over, of which nobody hears.
    held: bool,
    /// He has read further than there is anything: that was before the database was put back into another cluster, which counts its
    /// transactions anew. What he had read is of moment 0 there now.
    ahead: bool,
}

/// Where he has read to, as it was given to him.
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
        db.watch(Topic::new(kind.clone()));
    }
    let sight = db.caller().sight(db.context());
    let written = |at: Place| format!("{}:{}", at.xid, at.id);
    let read = asked.after.as_deref().map(place).transpose()?;
    let read = read.as_ref().map(|read| &read.xid);
    let Tail { up_to, held, ahead } = db
        .one(
            "SELECT h::text AS up_to, h < pg_snapshot_xmax(pg_current_snapshot()) AS held,
               coalesce($1::text::xid8 > pg_snapshot_xmax(pg_current_snapshot()), false) AS ahead
             FROM roka_hooks.horizon() AS h",
            &[&read],
        )
        .await?;
    if held {
        db.is_not_all();
    }
    // From now on: all that comes after the oldest transaction still under way.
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

/// Those of these that are of what he sees, and of what he saw until one of them: that this one is not his any more he is told once.
async fn seen(db: &Reader, lines: Vec<Line>) -> Result<Vec<Change>> {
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

/// Of these lines, whose records he does not see, the first of each he saw before it.
async fn lost_to(db: &Reader, kind: &Kind, lines: Vec<&Line>) -> Result<Vec<Uuid>> {
    // Only what the rule asks of a record itself can take it from him by a change of it: mostly it is something else that changed.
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
    // One that was made since was not there before.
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
    // As each was before its first: what was done since is taken back, the last first.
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

/// A record before what was done to it, field by field as the audit kept it: all of one that is gone.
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
