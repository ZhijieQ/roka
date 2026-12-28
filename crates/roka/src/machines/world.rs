use std::collections::BTreeMap;

use jiff::Timestamp;
use roka_core::{Reader, Record, Result};
use serde_json::Value;
use uuid::Uuid;

use super::{Does, Orders, Report};

pub(crate) const RUNS: &str = "SELECT r.run, r.name, r.version, r.started_at, r.seen_at, r.ended_at, r.ended_at IS NULL AND r.seen_at > now() - interval '30 seconds' AS here, r.report, m.does, m.changed_at, m.changed_by, m.why
FROM roka.machine_run r LEFT JOIN roka.machine m ON m.name = r.name ORDER BY r.name, r.started_at, r.run";

#[derive(Record)]
pub(crate) struct Row {
    pub run: Uuid,
    pub name: String,
    pub version: String,
    pub started_at: Timestamp,
    pub seen_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub here: bool,
    pub report: Value,
    pub does: Option<Value>,
    pub changed_at: Option<Timestamp>,
    pub changed_by: Option<Uuid>,
    pub why: Option<String>,
}

pub(crate) struct Run {
    pub row: Row,
    pub report: Report,
    pub orders: Orders,
    pub does: Does,
}

impl Run {
    pub fn of(mut row: Row) -> Self {
        let report: Report = serde_json::from_value(row.report.take()).unwrap_or_default();
        let orders = row.does.take().map(serde_json::from_value::<Orders>);
        let orders = orders.and_then(std::result::Result::ok).unwrap_or_default();
        let does = orders.over(&report.begins);
        Self {
            row,
            report,
            orders,
            does,
        }
    }

    pub fn stays(&self) -> bool {
        self.row.here && !self.report.stopping
    }
}

pub(crate) async fn runs(db: &Reader) -> Result<Vec<Run>> {
    let rows: Vec<Row> = db.all(RUNS, &[]).await?;
    Ok(rows.into_iter().map(Run::of).collect())
}

pub(crate) fn is_last(all: &[Run], name: &str, does_it: impl Fn(&Does) -> bool) -> bool {
    let mut doing = all
        .iter()
        .filter(|one| one.stays() && does_it(&one.does))
        .peekable();
    doing.peek().is_some() && doing.all(|one| one.row.name == name)
}

pub(crate) fn told(all: Vec<Run>) -> Vec<Run> {
    let mut last = BTreeMap::<String, (bool, Timestamp)>::new();
    for one in &all {
        let is = (one.row.here, one.row.started_at);
        let known = last.entry(one.row.name.clone()).or_insert(is);
        *known = (*known).max(is);
    }
    let tells = |one: &Run| {
        one.row.here
            || last
                .get(&one.row.name)
                .is_some_and(|(here, at)| !here && *at == one.row.started_at)
    };
    all.into_iter().filter(tells).collect()
}
