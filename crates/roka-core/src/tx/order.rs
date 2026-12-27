//! Which kinds of records are locked while others are held. Of two that lock the same ones the other way round each may wait for the
//! other: the database lets one of them go wrong, it begins again, and somebody waits a second for no reason he could find.
//! Said while the system is made, by both that do it. Only said: something else that both lock first may keep them apart.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Mutex,
};

use super::locked;
use crate::Tx;

/// A kind of records, and whether they are kept from others who keep them too.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Lock {
    pub kind: &'static str,
    pub alone: bool,
}

impl Lock {
    fn waits_for(self, held: Self) -> bool {
        self.kind == held.kind && (self.alone || held.alone)
    }
}

/// While the first is held the second is locked, and who does so.
#[derive(Default)]
pub(crate) struct Order(Mutex<BTreeMap<(Lock, Lock), String>>);

impl Order {
    /// Those who, one after the other, close the ring that this one opens.
    fn ring(&self, held: Lock, takes: Lock, action: &str) -> Option<Vec<String>> {
        let mut known = locked(&self.0);
        if known.contains_key(&(held, takes)) {
            return None;
        }
        known.insert((held, takes), action.to_owned());
        let mut ways = VecDeque::from([(takes, Vec::new())]);
        let mut met = BTreeSet::from([takes]);
        while let Some((wanted, way)) = ways.pop_front() {
            for ((has, wants), by) in known.iter() {
                if !wanted.waits_for(*has) {
                    continue;
                }
                let mut way: Vec<String> = way.clone();
                way.push(format!(
                    "{by} locks {} while it holds {}",
                    wants.kind, has.kind
                ));
                if wants.waits_for(held) {
                    return Some(way);
                }
                if met.insert(*wants) {
                    ways.push_back((*wants, way));
                }
            }
        }
        None
    }
}

impl Tx {
    /// Rows of this kind are locked now.
    pub(super) fn takes(&self, kind: &'static str, alone: bool) {
        if !self.context().strict {
            return;
        }
        let takes = Lock { kind, alone };
        let mut looks = locked(&self.reader.0.looks);
        for held in looks.locks.iter().filter(|held| held.kind != kind) {
            let action = self.action();
            if let Some(way) = self.context().order().ring(*held, takes, action) {
                tracing::warn!(
                    "{action} locks {kind} while it holds {}, and {}: each may wait for the other. Lock them in one order everywhere, or the same record first",
                    held.kind,
                    way.join(", ")
                );
            }
        }
        looks.locks.insert(takes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_is_said_once_with_all_that_make_it() {
        let lock = |kind, alone| Lock { kind, alone };
        let (a, b, c) = (lock("a", true), lock("b", true), lock("c", true));
        let order = Order::default();
        assert_eq!(order.ring(a, b, "one"), None);
        assert_eq!(order.ring(b, c, "two"), None);
        assert_eq!(
            order.ring(c, a, "three").unwrap(),
            [
                "one locks b while it holds a",
                "two locks c while it holds b"
            ]
        );
        assert_eq!(order.ring(c, a, "three"), None);
    }

    #[test]
    fn two_that_only_keep_it_from_changing_do_not_wait_for_each_other() {
        let lock = |kind, alone| Lock { kind, alone };
        let order = Order::default();
        assert_eq!(order.ring(lock("a", false), lock("b", true), "one"), None);
        assert_eq!(order.ring(lock("b", true), lock("a", false), "two"), None);
        assert!(
            order
                .ring(lock("b", true), lock("a", true), "three")
                .is_some()
        );
    }
}
