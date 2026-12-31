use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::anyhow;
use roka_database::Pool;
use tokio::sync::oneshot;

use crate::{Result, error::ToldToAll};

const TAKE: &str = "INSERT INTO roka.running (name, segment, last) SELECT * FROM unnest($1::text[], $2::text[], $3::bigint[]) ORDER BY 1, 2 ON CONFLICT (name, segment) DO UPDATE SET last = roka.running.last + excluded.last RETURNING name, segment, last";

type Got = std::result::Result<i64, ToldToAll>;
type Wanted = BTreeMap<(&'static str, String), Vec<oneshot::Sender<Got>>>;

/// Gives them, on a connection of its own: those that wait hold the others.
#[derive(Clone)]
pub struct Running(Arc<Gives>);

struct Gives {
    pool: Pool,
    waits: Mutex<Waits>,
}
#[derive(Default)]
struct Waits {
    wanted: Wanted,
    under_way: bool,
}

impl Running {
    /// `pool` is for this alone ([`roka_database::open_alone`]).
    pub fn new(pool: Pool) -> Self {
        Self(Arc::new(Gives {
            pool,
            waits: Mutex::default(),
        }))
    }

    pub(crate) async fn next(&self, name: &'static str, segment: String) -> Result<i64> {
        let (gives, comes) = oneshot::channel();
        let begins = {
            let mut waits = self.0.waits();
            waits.wanted.entry((name, segment)).or_default().push(gives);
            !std::mem::replace(&mut waits.under_way, true)
        };
        if begins {
            tokio::spawn(all(UnderWay(self.0.clone())));
        }
        let got = comes.await;
        let got = got.map_err(|_| anyhow!("the program lets go of what gives numbers"))?;
        got.map_err(|error| error.again())
    }

    /// Lets go of its connection.
    pub fn close(&self) {
        self.0.pool.close();
    }
}

impl Gives {
    fn waits(&self) -> MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct UnderWay(Arc<Gives>);
impl Drop for UnderWay {
    fn drop(&mut self) {
        *self.0.waits() = Waits::default();
    }
}

async fn all(under_way: UnderWay) {
    let gives = &under_way.0;
    loop {
        let wanted = {
            let mut waits = gives.waits();
            if waits.wanted.is_empty() {
                waits.under_way = false;
                break;
            }
            std::mem::take(&mut waits.wanted)
        };
        give(&gives.pool, wanted).await;
    }
    std::mem::forget(under_way);
}

async fn give(pool: &Pool, mut wanted: Wanted) {
    wanted.retain(|_, who| {
        who.retain(|one| !one.is_closed());
        !who.is_empty()
    });
    if wanted.is_empty() {
        return;
    }
    match take(pool, &wanted).await {
        Ok(last) => {
            for (of, who) in wanted {
                let Some(last) = last.get(&(of.0.to_owned(), of.1)) else {
                    continue;
                };
                let first = last - who.len() as i64 + 1;
                for (number, one) in (first..).zip(who) {
                    let _ = one.send(Ok(number));
                }
            }
        }
        Err(error) => {
            let error = ToldToAll::from(crate::Error::from(error.context("take a number")));
            for one in wanted.into_values().flatten() {
                let _ = one.send(Err(error.clone()));
            }
        }
    }
}

async fn take(pool: &Pool, wanted: &Wanted) -> anyhow::Result<BTreeMap<(String, String), i64>> {
    let names: Vec<_> = wanted.keys().map(|(name, _)| *name).collect();
    let segments: Vec<_> = wanted.keys().map(|(_, segment)| segment.as_str()).collect();
    let many: Vec<_> = wanted.values().map(|who| who.len() as i64).collect();
    let db = pool.get().await?;
    let rows = roka_database::rows(&db, TAKE, &[&names, &segments, &many]).await?;
    rows.iter()
        .map(|row| Ok(((row.try_get(0)?, row.try_get(1)?), row.try_get(2)?)))
        .collect()
}
