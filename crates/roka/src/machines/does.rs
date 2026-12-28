use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub(crate) const MOST_PLACES: i64 = 1000;
pub(crate) const MOST_OF_ONE: i64 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Span {
    pub least: usize,
    pub most: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Does {
    pub requests: bool,
    pub rounds: bool,
    pub lanes: BTreeMap<String, usize>,
    pub programs: BTreeMap<String, Span>,
    pub memory: u64,
    pub kinds: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Orders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounds: Option<bool>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub lanes: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub programs: BTreeMap<String, Span>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
}

impl Orders {
    pub fn over(&self, begins: &Does) -> Does {
        let mut does = begins.clone();
        does.requests = self.requests.unwrap_or(does.requests);
        does.rounds = self.rounds.unwrap_or(does.rounds);
        does.lanes.extend(self.lanes.clone());
        does.kinds.extend(self.kinds.clone());
        does.programs.extend(self.programs.clone());
        does.memory = self.memory.unwrap_or(does.memory);
        does
    }

    pub fn beside(mut self, begins: &Does) -> Self {
        self.requests = self.requests.filter(|on| *on != begins.requests);
        self.rounds = self.rounds.filter(|on| *on != begins.rounds);
        self.lanes
            .retain(|name, n| begins.lanes.get(name).copied().unwrap_or_default() != *n);
        self.programs
            .retain(|name, span| begins.programs.get(name).copied().unwrap_or_default() != *span);
        self.memory = self.memory.filter(|most| *most != begins.memory);
        self
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `requests=no io=4 reader=1..3 beside=1073741824`
    pub fn words(&self) -> String {
        let on = |name: &str, on: Option<bool>| {
            on.map(|on| format!("{name}={}", if on { "yes" } else { "no" }))
        };
        let duties = [on("requests", self.requests), on("rounds", self.rounds)];
        let counted = self.lanes.iter().chain(&self.kinds);
        let counted = counted.map(|(name, n)| format!("{name}={n}"));
        let programs = self.programs.iter();
        let programs = programs.map(|(name, of)| format!("{name}={}..{}", of.least, of.most));
        let memory = self.memory.map(|most| format!("beside={most}"));
        let all = duties.into_iter().flatten().chain(counted).chain(programs);
        all.chain(memory).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_altered_back_is_altered_no_more() {
        let begins = Does {
            requests: true,
            lanes: [("io".to_owned(), 8)].into(),
            ..Does::default()
        };
        let orders = Orders {
            requests: Some(false),
            lanes: [("io".to_owned(), 8), ("graphics".to_owned(), 1)].into(),
            ..Orders::default()
        };
        let kept = orders.beside(&begins);
        assert_eq!(kept.lanes.len(), 1);
        let does = kept.over(&begins);
        assert!(!does.requests && does.lanes["graphics"] == 1 && does.lanes["io"] == 8);
        assert_eq!(kept.words(), "requests=no graphics=1");
        let back = Orders {
            requests: Some(true),
            lanes: [("graphics".to_owned(), 0)].into(),
            ..kept
        };
        assert!(back.beside(&begins).is_empty());
    }
}
