//! What does not go well between this system and others, for whoever watches over it.

use jiff::Timestamp;
use roka_core::{
    Reader, Record, Result, Schema, Tx,
    outside::{Outside, Stands, Way},
};
use serde::Serialize;
use uuid::Uuid;

use crate::{MANAGE, STUCK, send::SERVICE};

/// A hook that nothing gets through to.
#[derive(Clone, Debug)]
pub struct Troubled {
    pub id: Uuid,
    /// Of its address only this: the rest may be what nobody else is to know.
    pub host: String,
    pub since: Timestamp,
    /// It was given up, and is sent nothing.
    pub stopped: bool,
    pub simulated: bool,
}

#[derive(Record)]
struct Row {
    id: Uuid,
    url: String,
    since: Timestamp,
    stopped: bool,
}

/// Those that failed since before then, and those that were stopped for it.
pub async fn troubled(db: &Reader, before: Timestamp) -> Result<Vec<Troubled>> {
    let sql = "SELECT id, url, failing_since AS since, on_since IS NULL AS stopped FROM roka_hooks.hook WHERE failing_since IS NOT NULL AND (on_since IS NULL OR failing_since <= $1) ORDER BY id";
    let all: Vec<Row> = db.all(sql, &[&before]).await?;
    let outside = db.shared::<Outside>()?.all_in(db).await?;
    let stands = outside.iter().find(|one| one.name == SERVICE);
    let each = all.into_iter().map(|one| Troubled {
        host: host_of(&one.url),
        simulated: stands.is_some_and(|stands| side_of(stands, &one.url, i64::MAX) != Way::Real),
        id: one.id,
        since: one.since,
        stopped: one.stopped,
    });
    Ok(each.collect())
}

pub(crate) fn side_of(stands: &Stands, url: &str, turn: i64) -> Way {
    let to = url::Url::parse(url).ok();
    let host = to.as_ref().and_then(url::Url::host_str);
    stands.way_to(host.unwrap_or_default(), turn)
}

pub async fn begin_anew(tx: &Tx) -> Result<()> {
    let sql = "UPDATE roka_hooks.hook SET failing_since = NULL, failures = 0, rests_until = NULL WHERE on_since IS NOT NULL AND failing_since IS NOT NULL";
    tx.execute(sql, &[]).await?;
    Ok(())
}

fn host_of(url: &str) -> String {
    let behind = url.split_once("://").map_or(url, |(_, behind)| behind);
    let host = behind.split(['/', '?', '#']).next().unwrap_or_default();
    host.rsplit('@').next().unwrap_or_default().to_owned()
}

/// What others sent and cannot be done, by where it came from.
#[derive(Clone, Debug, Serialize, Schema, Record)]
#[schema(name = "InboundStuck")]
pub struct Stuck {
    pub source: String,
    pub n: i64,
    pub since: Timestamp,
}

pub async fn stuck(db: &Reader) -> Result<Vec<Stuck>> {
    let sql = "SELECT source, count(*) AS n, min(at) AS since FROM roka_hooks.received WHERE state = 'stuck' GROUP BY source ORDER BY source";
    db.all(sql, &[]).await
}

pub(crate) async fn stuck_now(db: Reader) -> Result<Vec<Stuck>> {
    db.require_everywhere(MANAGE)?;
    db.watch(STUCK);
    stuck(&db).await
}
