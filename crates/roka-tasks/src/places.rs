use std::{collections::BTreeMap, sync::Arc};

use roka_core::{Context, Result};
use tokio::sync::watch;

use crate::{Lane, Queue, kinds::stand_of, queue::Kind};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub lanes: BTreeMap<Lane, usize>,
    pub kinds: BTreeMap<String, usize>,
}

impl Places {
    pub fn of(lanes: impl IntoIterator<Item = (Lane, usize)>) -> Self {
        Self {
            lanes: lanes.into_iter().collect(),
            kinds: BTreeMap::new(),
        }
    }

    pub(crate) fn in_lane(&self, lane: Lane) -> usize {
        self.lanes.get(&lane).copied().unwrap_or_default()
    }

    pub(crate) fn for_kind(&self, name: &str, kind: &Kind) -> usize {
        let all = self.in_lane(kind.lane);
        let most = match self.kinds.get(name) {
            Some(chosen) => *chosen,
            None if kind.lane.is_own() => kind.at_once.max(1),
            None => kind.at_once.min(all - all / 4).max(1),
        };
        most.min(all)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub due: i64,
    pub oldest: f64,
    pub doing: i64,
}

#[derive(Clone, Default)]
pub(crate) struct Counts(Arc<watch::Sender<BTreeMap<&'static str, usize>>>);

pub(crate) struct Doing {
    counts: Counts,
    name: &'static str,
}

impl Drop for Doing {
    fn drop(&mut self) {
        self.counts.less(self.name);
    }
}

impl Counts {
    pub(crate) fn one_of(&self, name: &'static str) -> Doing {
        self.0.send_modify(|all| *all.entry(name).or_default() += 1);
        Doing {
            counts: self.clone(),
            name,
        }
    }

    fn less(&self, name: &'static str) {
        self.0.send_modify(|all| {
            if let Some(n) = all.get_mut(name) {
                *n -= 1;
                if *n == 0 {
                    all.remove(name);
                }
            }
        });
    }
}

impl Queue {
    pub fn lanes(&self) -> Vec<(&'static str, Lane)> {
        let kinds = self.kinds.iter();
        kinds.map(|(name, kind)| (*name, kind.lane)).collect()
    }

    pub fn doing_here(&self) -> BTreeMap<&'static str, usize> {
        self.doing.0.borrow().clone()
    }

    /// The same, told whenever it alters.
    pub fn doing(&self) -> watch::Receiver<BTreeMap<&'static str, usize>> {
        self.doing.0.subscribe()
    }

    pub async fn load(&self, cx: &Context, lane: Lane) -> Result<Load> {
        let names: Vec<&'static str> = self
            .lanes()
            .into_iter()
            .filter(|(_, of)| *of == lane)
            .map(|(name, _)| name)
            .collect();
        let now = cx.now();
        let (sql, with) = stand_of(&names, &now);
        let db = cx.write.get().await?;
        let rows = roka_database::rows(&db, sql, &with).await?;
        let mut load = Load::default();
        for row in rows {
            let doing: i64 = row.try_get("doing")?;
            load.doing += doing;
            let paused: Option<jiff::Timestamp> = row.try_get("paused_at")?;
            if paused.is_none() {
                load.due += row.try_get::<_, i64>("due")?;
                load.oldest = load.oldest.max(row.try_get("oldest")?);
            }
        }
        Ok(load)
    }
}
