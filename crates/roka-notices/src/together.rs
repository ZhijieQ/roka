use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use futures_util::future::try_join_all;
use roka_core::{Account, Action, Context, Error, Id, Reader, Result};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::{
    Reminders,
    holding::Ids,
    standing::{held, whose},
    watching::{PAIRS, WATCH, locked},
};

#[derive(Clone)]
pub(crate) enum Found {
    His(Vec<Uuid>),
    Among(Ids),
}
pub(crate) type FoundIn = HashMap<&'static str, Found>;

#[derive(Default)]
pub(crate) struct Together(Mutex<Line>);
#[derive(Default)]
struct Line {
    waits: Vec<Waits>,
    asks: bool,
}
struct Waits {
    who: Id<Account>,
    of: BTreeSet<&'static str>,
    is_told: bool,
    told: oneshot::Sender<FoundIn>,
}

impl Together {
    pub(crate) async fn asks(
        self: &Arc<Self>,
        cx: &Context,
        who: Id<Account>,
        of: BTreeSet<&'static str>,
        is_told: bool,
    ) -> FoundIn {
        if of.is_empty() {
            return FoundIn::new();
        }
        let (told, hears) = oneshot::channel();
        let asks = {
            let mut line = locked(&self.0);
            line.waits.push(Waits {
                who,
                of,
                is_told,
                told,
            });
            std::mem::replace(&mut line.asks, true)
        };
        if !asks {
            let serves = Serves {
                line: self.clone(),
                is_done: false,
            };
            tokio::spawn(serves.all(cx.clone()));
        }
        hears.await.unwrap_or_default()
    }
}

struct Serves {
    line: Arc<Together>,
    is_done: bool,
}
impl Drop for Serves {
    fn drop(&mut self) {
        if !self.is_done {
            *locked(&self.line.0) = Line::default();
        }
    }
}
impl Serves {
    async fn all(mut self, cx: Context) {
        loop {
            let waits = {
                let mut line = locked(&self.line.0);
                if line.waits.is_empty() {
                    line.asks = false;
                    self.is_done = true;
                    return;
                }
                std::mem::take(&mut line.waits)
            };
            match found(&cx, &waits).await {
                Ok(mut found) => waits.into_iter().for_each(|one| {
                    let _ = one.told.send(found.remove(&one.who).unwrap_or_default());
                }),
                Err(error) => {
                    tracing::warn!(%error, "whose the reminders are could not be asked for all at once: each asks alone");
                }
            }
        }
    }
}

async fn found(cx: &Context, waits: &[Waits]) -> Result<HashMap<Id<Account>, FoundIn>> {
    let who: BTreeSet<_> = waits.iter().map(|one| one.who).collect();
    let who: Vec<_> = who.into_iter().collect();
    let of: BTreeSet<_> = waits.iter().flat_map(|one| &one.of).copied().collect();
    let reminders = cx.shared::<Reminders>()?;
    let holding = &reminders.1.0.holding;
    let is_told = waits.iter().all(|one| one.is_told);
    let asked = reminders.0.iter().filter(|one| of.contains(one.name));
    let known: Vec<_> = asked.map(|one| (one, holding.known(one.name))).collect();
    let db = Reader::begin_for_many(cx, Action::new(WATCH), Some(&who)).await?;
    let db = &db;
    let each = known.into_iter().map(|(one, (touched, known))| async move {
        if let Some(known) = known.filter(|_| is_told) {
            return Ok::<_, Error>((one, known));
        }
        let held = held(db, one, None).await?;
        holding.keeps(one.name, touched, &held);
        Ok((one, held))
    });
    let each = try_join_all(each).await?;
    let (few, many): (Vec<_>, Vec<_>) = each
        .into_iter()
        .partition(|(_, held)| held.len() * who.len() <= PAIRS);
    let few = few.iter().map(|(one, held)| async move {
        Ok::<_, Error>(match held.is_empty() {
            true => (one.name, Some(Vec::new())),
            false => (one.name, whose(db, one, held, true).await?),
        })
    });
    let few = try_join_all(few).await?.into_iter();
    let few: Vec<_> = few.filter_map(|(name, its)| Some((name, its?))).collect();
    let many: Vec<_> = many
        .into_iter()
        .map(|(one, held)| (one.name, Found::Among(held)))
        .collect();
    let none = few.iter().map(|(name, _)| (*name, Found::His(Vec::new())));
    let all: FoundIn = none.chain(many).collect();
    let mut found: HashMap<_, _> = who.into_iter().map(|one| (one, all.clone())).collect();
    for (name, its) in few {
        for one in its {
            if let Some(Found::His(ids)) = found
                .get_mut(&one.account_id)
                .and_then(|all| all.get_mut(name))
            {
                ids.push(one.id);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_asking_for_many_breaks_off_each_asks_alone_and_the_next_begins_anew() {
        let line = Arc::new(Together::default());
        let (told, mut hears) = oneshot::channel();
        *locked(&line.0) = Line {
            waits: vec![Waits {
                who: Id::new(Uuid::nil()),
                of: BTreeSet::new(),
                is_told: true,
                told,
            }],
            asks: true,
        };
        drop(Serves {
            line: line.clone(),
            is_done: false,
        });
        assert_eq!(
            hears.try_recv().err(),
            Some(oneshot::error::TryRecvError::Closed)
        );
        assert!(!locked(&line.0).asks);
    }
}
