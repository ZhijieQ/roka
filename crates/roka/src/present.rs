//! Who else has the same record open. A page says which records it has open, and hears of those who have one of them open too, as long as
//! both see it. What a page says holds for a while and is said again only while there is somebody to hear it; whoever is gone without a
//! word is gone by then. Nothing of it is kept.

use std::collections::{BTreeMap, BTreeSet};

use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Context, Fault, Id, Reader, Record, Refusal, Result, Schema, Topic, Tx, Way,
};
use roka_web::{Json, Module, Query, SIGNED_IN, get, put};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What a page says holds for so long.
const HOLDS: SignedDuration = SignedDuration::from_secs(45);
/// So many records at most are open in one page.
const OPEN: usize = 20;
/// So many of those at one record are told, the first who came; of the others that there are more. Then nobody hears where each is
/// either: however many look at one record, what each does there is told to few.
const TOLD: i64 = 8;

pub(crate) fn module() -> Module {
    Module::new("present").routes([
        get("/api/present", SIGNED_IN, others).live(),
        put("/api/present", SIGNED_IN, here)
            .always("who else looks alters nothing")
            .while_looking()
            .unaudited("what somebody has open is told while it is, and kept nowhere")
            .repeatable("he has the same open still"),
    ])
}

/// What becomes another when somebody comes to this record, or goes.
fn told_of(record: Uuid) -> Topic {
    Topic::of("roka.present", record)
}

/// A record, by its kind and its id.
type One = (String, Uuid);

/// Those of these records that he sees.
async fn seen(db: &Reader, at: &[One]) -> Result<BTreeSet<One>> {
    let mut by_kind: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for (kind, id) in at {
        by_kind.entry(kind).or_default().push(*id);
    }
    let mut all = BTreeSet::new();
    for (name, ids) in by_kind {
        let Some(kind) = db.context().kinds.get(name) else {
            continue;
        };
        let his = (kind.which)(db.clone(), ids).await?;
        all.extend(his.into_iter().map(|id| (name.to_owned(), id)));
    }
    Ok(all)
}

#[derive(Deserialize, Schema)]
#[schema(name = "PresentAsked")]
struct Asked {
    /// The records, apart by commas, each by its kind and its id: `order:<id>,product:<id>`. Twenty at most.
    #[check(length = 1..=3000)]
    at: String,
}

/// The records that are named there; what names none is left out.
fn records(at: &str) -> Vec<One> {
    let one = |said: &str| {
        let (kind, id) = said.split_once(':')?;
        Some((kind.to_owned(), id.parse().ok()?))
    };
    at.split(',').filter_map(one).collect()
}

/// Who has a record open beside him who asks.
#[derive(Serialize, Schema)]
struct Present {
    /// The records that somebody else has open, of those he asked for and sees.
    data: Vec<At>,
}

#[derive(Serialize, Schema)]
#[schema(name = "PresentAt")]
struct At {
    kind: String,
    id: Uuid,
    /// Who came first stands first; eight at most, he himself among them and not said.
    people: Vec<Person>,
    /// There are others beside these.
    more: bool,
}

#[derive(Serialize, Schema)]
#[schema(name = "PresentPerson")]
struct Person {
    account_id: Id<Account>,
    /// The field he is at.
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    since: Timestamp,
}

#[derive(Record)]
struct Row {
    kind: String,
    record_id: Uuid,
    account_id: Id<Account>,
    field: Option<String>,
    since: Timestamp,
    until: Timestamp,
    many: i64,
}

async fn others(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Present>> {
    let him = db.account()?;
    let at = records(&asked.at);
    if at.len() > OPEN {
        return Err(Refusal::invalid(vec![Fault::new("at", "too_many")]).into());
    }
    let seen = seen(&db, &at).await?;
    // One that he does not see may be shown to him later.
    let known = |kind: &str| db.context().kinds.get(kind).is_some();
    for (kind, id) in at.iter().filter(|(kind, _)| known(kind)) {
        db.watch(Topic::of(kind, *id));
    }
    for (_, id) in &seen {
        db.watch(told_of(*id));
    }
    if seen.is_empty() {
        return Ok(Json(Present { data: Vec::new() }));
    }
    let (kinds, ids): (Vec<_>, Vec<_>) = seen.into_iter().unzip();
    // One who has it open twice is where he was last.
    let sql = "SELECT asked.kind, asked.record_id, one.account_id, one.field, one.since, one.until, one.many
         FROM unnest($1::text[], $2::uuid[]) AS asked (kind, record_id) CROSS JOIN LATERAL (
           SELECT account_id, (array_agg(field ORDER BY moved DESC))[1] AS field, min(since) AS since, max(until) AS until, count(*) OVER () AS many
           FROM roka.present p WHERE p.kind = asked.kind AND p.record_id = asked.record_id AND p.until > $3
           GROUP BY account_id ORDER BY min(since), account_id LIMIT $4) one
         ORDER BY asked.kind, asked.record_id, one.since, one.account_id";
    let there: Vec<Row> = db.all(sql, &[&kinds, &ids, &db.now(), &TOLD]).await?;
    if let Some(next) = there.iter().map(|one| one.until).min() {
        db.holds_until(next);
    }
    let mut data: Vec<At> = Vec::new();
    for one in there {
        if data.last().is_none_or(|at| at.id != one.record_id) {
            data.push(At {
                kind: one.kind,
                id: one.record_id,
                people: Vec::new(),
                more: one.many > TOLD,
            });
        }
        if let Some(at) = data.last_mut().filter(|_| one.account_id != him) {
            at.people.push(Person {
                account_id: one.account_id,
                field: one.field.filter(|_| !at.more),
                since: one.since,
            });
        }
    }
    data.retain(|at| at.more || !at.people.is_empty());
    Ok(Json(Present { data }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "PresentHere")]
struct Here {
    /// A number the page has made for itself: each page he has open counts for itself.
    page: Uuid,
    /// All that this page has open now; empty where it is nothing any more.
    #[check(items = 0..=20)]
    at: Vec<Open>,
}

#[derive(Deserialize, Schema)]
#[schema(name = "PresentOpen")]
struct Open {
    #[check(length = 1..=100)]
    kind: String,
    #[check(length = 1..=100)]
    id: String,
    /// The field he is at, as the kind calls it: another name says nothing.
    #[check(length = 1..=100)]
    field: Option<String>,
}

/// What a page has said of a record.
#[derive(Record)]
struct Said {
    kind: String,
    record_id: Uuid,
    field: Option<String>,
    since: Timestamp,
    moved: Timestamp,
    until: Timestamp,
}

/// He came to a record or went from it, or only moved within it.
struct Turned {
    kind: String,
    id: Uuid,
    since: Timestamp,
    moved: bool,
}

/// Says anew what one of his pages has open. Who looks as another is nowhere, and so is a program.
async fn here(tx: Tx, Json(here): Json<Here>) -> Result<()> {
    let page = here.page;
    let (caller, now) = (tx.caller(), tx.now());
    let him = tx.account()?;
    if caller.way != Way::Person || caller.acting.is_some() && !caller.is_seated() {
        return Ok(());
    }
    let sql = "SELECT kind, record_id, field, since, moved, until FROM roka.present WHERE account_id = $1 AND page = $2 FOR UPDATE";
    let before: Vec<Said> = tx.all(sql, &[&him, &page]).await?;
    let mut before: BTreeMap<One, Said> = before
        .into_iter()
        .map(|one| ((one.kind.clone(), one.record_id), one))
        .collect();
    let mut open: BTreeMap<One, Option<String>> = BTreeMap::new();
    for one in here.at {
        let Ok(id) = one.id.parse() else { continue };
        let known = tx.context().kinds.get(&one.kind);
        let fields = known.map(|kind| (kind.fields)()).unwrap_or_default();
        let field = one.field.filter(|said| fields.contains(&said.as_str()));
        open.insert((one.kind, id), field);
    }
    let asked: Vec<One> = open.keys().cloned().collect();
    let sees = seen(&tx, &asked).await?;
    open.retain(|one, _| sees.contains(one));
    let (mut turned, mut say) = (Vec::new(), Vec::new());
    for (one, field) in open {
        let was = before.remove(&one).filter(|was| was.until > now);
        let (kind, id) = one;
        let since = was.as_ref().map_or(now, |was| was.since);
        let stays = was.as_ref().filter(|was| was.field == field);
        let moved = stays.map_or(now, |was| was.moved);
        if stays.is_none() {
            turned.push(Turned {
                kind: kind.clone(),
                id,
                since,
                moved: was.is_some(),
            });
        }
        say.push(Said {
            kind,
            record_id: id,
            field,
            since,
            moved,
            until: now + HOLDS,
        });
    }
    if !before.is_empty() {
        let (kinds, ids): (Vec<&str>, Vec<Uuid>) =
            before.keys().map(|(kind, id)| (kind.as_str(), *id)).unzip();
        let sql = "DELETE FROM roka.present p USING unnest($3::text[], $4::uuid[]) AS gone (kind, record_id)
             WHERE p.kind = gone.kind AND p.record_id = gone.record_id AND p.account_id = $1 AND p.page = $2";
        tx.execute(sql, &[&him, &page, &kinds, &ids]).await?;
    }
    if !say.is_empty() {
        write(&tx, him, page, &say).await?;
    }
    let went = before.into_iter().filter(|(_, was)| was.until > now);
    turned.extend(went.map(|((kind, id), was)| Turned {
        kind,
        id,
        since: was.since,
        moved: false,
    }));
    tell(&tx, him, &turned).await
}

async fn write(tx: &Tx, him: Id<Account>, page: Uuid, all: &[Said]) -> Result<()> {
    let kinds: Vec<&str> = all.iter().map(|one| one.kind.as_str()).collect();
    let ids: Vec<Uuid> = all.iter().map(|one| one.record_id).collect();
    let fields: Vec<Option<&str>> = all.iter().map(|one| one.field.as_deref()).collect();
    let since: Vec<Timestamp> = all.iter().map(|one| one.since).collect();
    let moved: Vec<Timestamp> = all.iter().map(|one| one.moved).collect();
    let until = tx.now() + HOLDS;
    let sql = "INSERT INTO roka.present (account_id, page, until, kind, record_id, field, since, moved)
         SELECT $1, $2, $3, * FROM unnest($4::text[], $5::uuid[], $6::text[], $7::timestamptz[], $8::timestamptz[])
         ON CONFLICT (kind, record_id, account_id, page) DO UPDATE SET field = excluded.field, since = excluded.since, moved = excluded.moved, until = excluded.until";
    tx.execute(
        sql,
        &[&him, &page, &until, &kinds, &ids, &fields, &since, &moved],
    )
    .await?;
    Ok(())
}

#[derive(Record)]
struct Among {
    earlier: i64,
    others: i64,
}

/// Has those at these records hear of it, where it is another answer for them: of one who came after those who are told of, nobody
/// hears, and of a move nobody where they are too many.
async fn tell(tx: &Tx, him: Id<Account>, turned: &[Turned]) -> Result<()> {
    if turned.is_empty() {
        return Ok(());
    }
    let kinds: Vec<&str> = turned.iter().map(|one| one.kind.as_str()).collect();
    let ids: Vec<Uuid> = turned.iter().map(|one| one.id).collect();
    let since: Vec<Timestamp> = turned.iter().map(|one| one.since).collect();
    let sql = "SELECT count(DISTINCT p.account_id) FILTER (WHERE p.since < t.since) AS earlier, count(DISTINCT p.account_id) AS others
         FROM unnest($1::text[], $2::uuid[], $3::timestamptz[]) WITH ORDINALITY AS t (kind, record_id, since, nth)
         LEFT JOIN roka.present p ON p.kind = t.kind AND p.record_id = t.record_id AND p.until > $4 AND p.account_id <> $5
         GROUP BY t.nth ORDER BY t.nth";
    let among: Vec<Among> = tx
        .all(sql, &[&kinds, &ids, &since, &tx.now(), &him])
        .await?;
    for (one, among) in turned.iter().zip(among) {
        let is_told = match one.moved {
            true => among.others < TOLD,
            false => among.earlier <= TOLD,
        };
        if is_told {
            tx.changed(told_of(one.id));
        }
    }
    Ok(())
}

/// Lets go of what those said who are gone since.
pub(crate) async fn prune(cx: &Context) -> Result<()> {
    roka_core::clear_out(cx, "roka.present", "until < $1", &[&cx.now()]).await
}
