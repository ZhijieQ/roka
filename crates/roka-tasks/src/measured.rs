//! How much there is to do, for the metrics, and what nobody takes up.

use std::{borrow::Cow, collections::BTreeMap};

use jiff::SignedDuration;
use opentelemetry::{KeyValue, global, metrics::Gauge};
use roka_core::{Context, Result};

use crate::{Lane, Queue};

/// After so long in which work was due and nobody took it up, nobody will.
pub(crate) const NOBODY: SignedDuration = SignedDuration::from_mins(5);
/// What is said of work of a kind the program does not know.
pub(crate) const UNKNOWN: &str = "this program has no such task";

/// Work that was due and that nobody has taken up for longer than it should wait.
#[derive(Clone, Debug, PartialEq)]
pub struct Late {
    /// A lane, or the kind of work where this program does not know it.
    pub what: String,
    pub due: i64,
    /// How long the oldest has waited, in seconds.
    pub oldest: f64,
    pub why: Cow<'static, str>,
}

/// How much there is to do in a lane.
#[derive(Clone, Copy, Debug, Default)]
struct Waiting {
    due: i64,
    oldest: f64,
    stopped: i64,
}

impl Queue {
    /// Looks how much there is to do, for the metrics, and gives what nobody takes up.
    pub async fn measure(&self, cx: &Context) -> Result<Vec<Late>> {
        let mut lanes: BTreeMap<Lane, Waiting> = self
            .kinds
            .values()
            .map(|k| (k.lane, Waiting::default()))
            .collect();
        let rows = {
            let db = cx.write.get().await?;
            roka_database::rows(&db, HOW_MUCH, &[&cx.now()]).await?
        };
        let mut late = Vec::new();
        let long = NOBODY.as_secs_f64();
        for row in rows {
            let name: &str = row.try_get(0)?;
            let (due, oldest, stopped): (i64, f64, i64) =
                (row.try_get(1)?, row.try_get(2)?, row.try_get(3)?);
            let Some(kind) = self.kinds.get(name) else {
                if oldest > long {
                    late.push(Late {
                        what: name.to_owned(),
                        due,
                        oldest,
                        why: UNKNOWN.into(),
                    });
                }
                continue;
            };
            let of = lanes.entry(kind.lane).or_default();
            of.due += due;
            of.oldest = of.oldest.max(oldest);
            of.stopped += stopped;
        }
        for (lane, waiting) in lanes {
            gauges().say(lane, &waiting);
            if waiting.oldest > long {
                late.push(Late {
                    what: lane.as_str().to_owned(),
                    due: waiting.due,
                    oldest: waiting.oldest,
                    why: "no instance has places for these tasks (APP_DOES), or too few".into(),
                });
            }
        }
        Ok(late)
    }
}

/// Of each kind how many are due at $1, counted up to a hundred thousand, how long the first has been, and how many wait for a
/// person. The kinds are found by the index, each by itself: there may be a million of one. What a person has wait is not late, and
/// what may only so often is where none of it was taken up for so long.
const HOW_MUCH: &str = "WITH RECURSIVE kind AS (
  (SELECT name FROM roka_tasks.task WHERE NOT stopped ORDER BY name LIMIT 1)
  UNION ALL SELECT (SELECT t.name FROM roka_tasks.task t WHERE NOT t.stopped AND t.name > kind.name ORDER BY t.name LIMIT 1) FROM kind WHERE kind.name IS NOT NULL
), due AS (
  SELECT k.name, (SELECT count(*) FROM (SELECT FROM roka_tasks.task t WHERE t.name = k.name AND NOT t.stopped AND t.at <= $1 LIMIT 100000) t) AS due,
    (SELECT t.at FROM roka_tasks.task t WHERE t.name = k.name AND NOT t.stopped ORDER BY t.at, t.id LIMIT 1) AS first
  FROM kind k WHERE k.name IS NOT NULL
), stopped AS (SELECT name, count(*) AS stopped FROM roka_tasks.task WHERE stopped GROUP BY name)
SELECT name, coalesce(due, 0), CASE WHEN l.paused_at IS NULL AND (l.last IS NULL OR NOT EXISTS (SELECT FROM roka_tasks.task d WHERE d.name = due.name AND d.doing AND NOT d.stopped AND d.at > $1)) THEN greatest(coalesce(extract(epoch FROM $1 - greatest(first, l.last)), 0), 0) ELSE 0 END::float8, coalesce(stopped, 0)
FROM due FULL JOIN stopped USING (name) LEFT JOIN roka_tasks.kind l USING (name)";

struct Gauges {
    due: Gauge<i64>,
    oldest: Gauge<f64>,
    stopped: Gauge<i64>,
}

fn gauges() -> &'static Gauges {
    static GAUGES: std::sync::LazyLock<Gauges> = std::sync::LazyLock::new(|| {
        let meter = global::meter("app");
        let count = |name: &'static str, what: &'static str| {
            meter.i64_gauge(name).with_description(what).build()
        };
        Gauges {
            due: count("app.tasks.due", "tasks due and not taken yet"),
            oldest: meter
                .f64_gauge("app.tasks.oldest_due_age")
                .with_unit("s")
                .with_description("how long the oldest task due has waited")
                .build(),
            stopped: count("app.tasks.stopped", "tasks that wait for a person"),
        }
    });
    &GAUGES
}

impl Gauges {
    fn say(&self, lane: Lane, waiting: &Waiting) {
        let lane = [KeyValue::new("lane", lane.as_str())];
        self.due.record(waiting.due, &lane);
        self.oldest.record(waiting.oldest, &lane);
        self.stopped.record(waiting.stopped, &lane);
    }
}
