use std::time::Duration;

use jiff::SignedDuration;
use roka_core::{Caller, Context, Refusal, Result, Way};
use roka_database::{Batch, Got};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Often {
    pub most: i32,
    pub within: SignedDuration,
}

pub(crate) const MOST: i32 = 1000;

fn who(caller: &Caller) -> Option<String> {
    if caller.way == Way::System {
        return None;
    }
    Some(match (caller.key, caller.account) {
        (Some(key), _) => format!("key {key}"),
        (None, Some(account)) => format!("account {account}"),
        (None, None) => format!("network {}", caller.origin.network()),
    })
}

impl Often {
    /// Counts this one, or refuses it with how long he waits. One that is refused does not count.
    pub async fn count(self, cx: &Context, caller: &Caller, route: &str) -> Result<()> {
        let Some(who) = who(caller) else {
            return Ok(());
        };
        let now = cx.now();
        let mut batch = Batch::default();
        batch.change(
            "how often",
            None,
            "INSERT INTO roka_web.asked AS a (route, who, times, until) VALUES ($1, $2, ARRAY[$3::timestamptz], $4) ON CONFLICT (route, who) DO UPDATE SET times = (a.times || $3)[greatest(1, cardinality(a.times) + 2 - $5):], until = $4 WHERE cardinality(a.times) < $5 OR a.times[cardinality(a.times) + 1 - $5] <= $6",
            vec![
                Box::new(route.to_owned()),
                Box::new(who.clone()),
                Box::new(now),
                Box::new(now + self.within),
                Box::new(self.most),
                Box::new(now - self.within),
            ],
        );
        batch.read(
            "how often",
            "SELECT times[cardinality(times) + 1 - $3] FROM roka_web.asked WHERE route = $1 AND who = $2",
            vec![Box::new(route.to_owned()), Box::new(who), Box::new(self.most)],
        );
        let db = cx.write.get().await?;
        let mut got = batch.alone(&db).await?.into_iter();
        if !matches!(got.next(), Some(Got::Changed(0))) {
            return Ok(());
        }
        let row = got
            .next()
            .map(Got::rows)
            .and_then(|rows| rows.into_iter().next());
        let oldest: Option<jiff::Timestamp> = match &row {
            Some(row) => row.try_get(0)?,
            None => None,
        };
        let wait = oldest.map_or(self.within, |at| (at + self.within).duration_since(now));
        let wait = Duration::try_from(wait).unwrap_or(Duration::from_secs(1));
        Err(Refusal::new(429, "too_many_attempts").again_in(wait).into())
    }
}
