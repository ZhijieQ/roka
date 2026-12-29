//! How much there is to do, for the metrics, and what nobody takes up.

use std::{borrow::Cow, collections::BTreeMap};

use jiff::{SignedDuration, Timestamp};
use opentelemetry::{KeyValue, global, metrics::Gauge};
use roka_core::{Context, Result};
use roka_database::{Batch, Got, Mode};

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
        let (names, firsts): (Vec<String>, Vec<Option<Timestamp>>) =
            self.look(cx).await?.into_iter().unzip();
        let mut ask = Batch::default();
        ask.read(
            "tasks",
            HOW_MUCH,
            vec![Box::new(cx.now()), Box::new(names), Box::new(firsts)],
        );
        let tx = roka_database::Tx::begin(&cx.write, Mode::ByIndex).await?;
        let rows = tx.commit(ask).await?.pop().map(Got::rows);
        let rows = rows.unwrap_or_default();
        let mut late = Vec::new();
        let long = NOBODY.as_secs_f64();
        for row in &rows {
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

impl Queue {
    /// How many there are of each kind that this program does not have.
    pub async fn of_no_program(&self, cx: &Context) -> Result<Vec<(String, i64)>> {
        let names: Vec<&str> = self.kinds.keys().copied().collect();
        let sql = "SELECT name, count(*) FROM roka_tasks.task WHERE name <> ALL ($1) GROUP BY name ORDER BY name";
        let rows = cx.write.get().await?.query(sql, &[&names]).await?;
        let each = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        each.collect()
    }
}

/// Of each kind how many are due at $1, counted up to a hundred thousand, how long the first has been, and how many wait for a person.
/// $2 are all kinds there ever were, known to this program or not, $3 since when the first of each is due. What a person has wait is not
/// late, and what may only so often is where none of it was taken up for so long.
const HOW_MUCH: &str = "WITH due AS (
  SELECT k.name, CASE WHEN f.at <= $1 THEN f.at END AS first,
    (SELECT count(*) FROM (SELECT FROM roka_tasks.task t WHERE t.name = k.name AND NOT t.stopped AND t.until IS NULL AND t.at >= k.first AND t.at <= $1 LIMIT 100000) t) AS due
  FROM unnest($2::text[], $3::timestamptz[]) AS k(name, first)
  LEFT JOIN LATERAL (SELECT t.at FROM roka_tasks.task t WHERE t.name = k.name AND NOT t.stopped AND t.until IS NULL AND t.at >= k.first ORDER BY t.at, t.id LIMIT 1) f ON true
), stopped AS (SELECT name, count(*) AS stopped FROM roka_tasks.task WHERE stopped GROUP BY name)
SELECT name, coalesce(due, 0), CASE WHEN first IS NOT NULL AND l.paused_at IS NULL AND (l.last IS NULL OR NOT EXISTS (SELECT FROM roka_tasks.task d WHERE d.name = due.name AND NOT d.stopped AND d.until > $1)) THEN greatest(extract(epoch FROM $1 - greatest(first, l.last)), 0) ELSE 0 END::float8, coalesce(stopped, 0)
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
            meter
                .i64_gauge(name)
                .with_unit("{task}")
                .with_description(what)
                .build()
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
