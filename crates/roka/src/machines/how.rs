use jiff::civil::Time;
use roka_core::Choice;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum How {
    Always,
    Work,
    Hours,
    Hand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runs {
    pub how: How,
    pub idle: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Time>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Time>,
}

impl Runs {
    pub(crate) fn is_on(&self, by_hand: Option<bool>, at: Time, has_work: bool) -> bool {
        by_hand.unwrap_or(match self.how {
            How::Always => true,
            How::Work => has_work,
            How::Hand => false,
            How::Hours => match (self.from, self.to) {
                (Some(from), Some(to)) if from < to => from <= at && at < to,
                (Some(from), Some(to)) => at >= from || at < to,
                _ => false,
            },
        })
    }

    #[cfg(feature = "programs")]
    pub(crate) fn waits_for_idle(&self, by_hand: Option<bool>) -> bool {
        by_hand.is_none() && self.how == How::Work
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Known {
    pub name: &'static str,
    pub usual: Runs,
    pub least: usize,
    pub most: usize,
    pub memory: u64,
    pub at_once: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::time;

    #[test]
    fn hours_may_go_over_midnight_and_a_person_comes_first() {
        let runs = |from, to| Runs {
            how: How::Hours,
            idle: 10,
            from: Some(from),
            to: Some(to),
        };
        let day = runs(time(8, 0, 0, 0), time(18, 0, 0, 0));
        assert!(day.is_on(None, time(8, 0, 0, 0), false));
        assert!(!day.is_on(None, time(18, 0, 0, 0), true));
        assert!(day.is_on(Some(true), time(20, 0, 0, 0), false));
        assert!(!day.is_on(Some(false), time(9, 0, 0, 0), true));
        let night = runs(time(22, 0, 0, 0), time(6, 0, 0, 0));
        for (at, on) in [(23, true), (5, true), (6, false), (12, false)] {
            assert_eq!(night.is_on(None, time(at, 0, 0, 0), false), on, "{at}");
        }
    }
}
