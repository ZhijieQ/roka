use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use uuid::Uuid;

use crate::watching::locked;

pub(crate) type Ids = Arc<Vec<Uuid>>;

#[derive(Default)]
pub(crate) struct Holding(Mutex<State>);
#[derive(Default)]
struct State {
    hears: bool,
    of: HashMap<&'static str, Known>,
}
#[derive(Default)]
struct Known {
    touched: u64,
    ids: Option<Ids>,
    lost: bool,
}

impl Holding {
    pub(crate) fn begins(&self) {
        locked(&self.0).hears = true;
    }
    pub(crate) fn ends(&self) {
        let mut state = locked(&self.0);
        state.hears = false;
        for known in state.of.values_mut() {
            *known = Known {
                touched: known.touched + 1,
                ..Known::default()
            };
        }
    }
    pub(crate) fn known(&self, name: &'static str) -> (u64, Option<Ids>) {
        let mut state = locked(&self.0);
        let known = state.of.entry(name).or_default();
        (known.touched, known.ids.clone())
    }
    pub(crate) fn keeps(&self, name: &'static str, touched: u64, ids: &Ids) {
        let mut state = locked(&self.0);
        let hears = state.hears;
        let known = state.of.entry(name).or_default();
        match known.touched == touched {
            _ if !hears => {}
            true => {
                let before = known.ids.replace(ids.clone());
                known.lost |= before.is_some_and(|before| before != *ids);
            }
            false => known.lost = true,
        }
    }
    pub(crate) fn touches(&self, name: &'static str) -> (Option<Ids>, bool) {
        let mut state = locked(&self.0);
        let known = state.of.entry(name).or_default();
        known.touched += 1;
        (known.ids.take(), std::mem::take(&mut known.lost))
    }
    pub(crate) fn loses(&self, name: &'static str) {
        locked(&self.0).of.entry(name).or_default().lost = true;
    }
    pub(crate) fn is(&self, name: &'static str, ids: Ids) {
        locked(&self.0).of.entry(name).or_default().ids = Some(ids);
    }
    pub(crate) fn all(&self) -> HashMap<&'static str, Ids> {
        let state = locked(&self.0);
        let known = state.of.iter();
        known
            .filter_map(|(name, known)| Some((*name, known.ids.clone()?)))
            .collect()
    }
}

pub(crate) fn others(one: &[Uuid], other: &[Uuid]) -> BTreeSet<Uuid> {
    let only = |of: &[Uuid], but: &[Uuid]| {
        let not = |id: &&Uuid| but.binary_search(id).is_err();
        of.iter().filter(not).copied().collect::<Vec<_>>()
    };
    let (mut all, more) = (only(one, other), only(other, one));
    all.extend(more);
    all.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "orders.wait";

    fn ids(all: &[u128]) -> Ids {
        Arc::new(all.iter().map(|id| Uuid::from_u128(*id)).collect())
    }

    #[test]
    fn what_takes_the_place_of_another_leaves_word_that_a_page_may_have_that_one() {
        let holding = Holding::default();
        holding.begins();
        let finds = |all: &[u128]| {
            let (touched, _) = holding.known(ONE);
            holding.keeps(ONE, touched, &ids(all));
        };
        finds(&[1, 2]);
        finds(&[1, 2]);
        assert_eq!(holding.touches(ONE), (Some(ids(&[1, 2])), false));
        holding.is(ONE, ids(&[1, 2]));
        finds(&[1, 3]);
        assert_eq!(holding.touches(ONE), (Some(ids(&[1, 3])), true));
        holding.loses(ONE);
        assert_eq!(holding.touches(ONE), (None, true));
        assert_eq!(holding.touches(ONE), (None, false));
    }
}
