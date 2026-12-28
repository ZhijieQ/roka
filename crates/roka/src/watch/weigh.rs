//! When something is told that is wrong, and when that it is well again.

use jiff::{SignedDuration, Timestamp};
use roka_core::Record;
use serde::Serialize;
use serde_json::Value;

/// The same is told again after so long, for as long as it goes on.
const AGAIN: SignedDuration = SignedDuration::from_hours(24);
/// It is over once it was not seen for so long: what comes and goes would be told each time.
const CALM: SignedDuration = SignedDuration::from_mins(10);
/// The same for what came back after it was over.
const CALM_AGAIN: SignedDuration = SignedDuration::from_hours(1);

/// A trouble as it is kept.
#[derive(Clone, Debug, PartialEq, Record, Serialize)]
pub(super) struct Kept {
    pub name: String,
    pub which: String,
    pub says: Value,
    pub why: Option<String>,
    pub since: Timestamp,
    pub first: Timestamp,
    pub told_at: Option<Timestamp>,
    pub calm_at: Option<Timestamp>,
    pub over_at: Option<Timestamp>,
    pub again: bool,
    pub unsaid: bool,
    pub simulated: bool,
    pub anew: bool,
}

/// One that is seen now.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    pub which: String,
    pub says: Value,
    pub why: Option<String>,
    pub since: Option<Timestamp>,
    pub lasts: SignedDuration,
    pub unsaid: bool,
    pub simulated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Tell {
    Wrong(Kept),
    Over(Kept),
}

impl Tell {
    pub fn of(&self) -> &Kept {
        match self {
            Self::Wrong(one) | Self::Over(one) => one,
        }
    }
}

/// What is to be written down, what is let go, and what is told.
#[derive(Debug, Default)]
pub(super) struct Plan {
    pub kept: Vec<Kept>,
    pub gone: Vec<(String, String)>,
    pub tells: Vec<Tell>,
}

impl Plan {
    pub fn gone_by(&self) -> (Vec<&str>, Vec<&str>) {
        let gone = self.gone.iter();
        gone.map(|(name, which)| (name.as_str(), which.as_str()))
            .unzip()
    }

    pub fn let_go<'a>(&mut self, known: impl Iterator<Item = &'a Kept>) {
        let gone = known.map(|one| (one.name.clone(), one.which.clone()));
        self.gone.extend(gone);
    }

    /// By what is known of one thing and what is seen of it now.
    pub fn weigh<'a>(
        &mut self,
        name: &str,
        known: impl Iterator<Item = &'a Kept>,
        seen: &[Seen],
        now: Timestamp,
    ) {
        let known: Vec<&Kept> = known.collect();
        for one in seen {
            let was = known.iter().find(|it| it.which == one.which);
            let kept = self.still(name, was.copied(), one, now);
            if was.is_none_or(|was| **was != kept) {
                self.kept.push(kept);
            }
        }
        for was in known {
            if !seen.iter().any(|one| one.which == was.which) {
                self.no_more(was, now);
            }
        }
    }

    fn still(&mut self, name: &str, was: Option<&Kept>, seen: &Seen, now: Timestamp) -> Kept {
        let back = was.is_some_and(|was| was.over_at.is_some());
        let goes_on = was.filter(|was| !back && was.simulated == seen.simulated);
        let first = goes_on.map_or(now, |was| was.first);
        let mut one = Kept {
            name: name.to_owned(),
            which: seen.which.clone(),
            says: seen.says.clone(),
            why: seen.why.clone(),
            since: seen.since.unwrap_or(first),
            first,
            told_at: goes_on.and_then(|was| was.told_at),
            calm_at: None,
            over_at: None,
            again: back || was.is_some_and(|was| was.again),
            unsaid: seen.unsaid,
            simulated: seen.simulated,
            anew: false,
        };
        let is_due = match one.told_at {
            Some(_) if goes_on.is_some_and(|was| was.anew) => true,
            Some(told) => now.duration_since(told) >= AGAIN,
            None => now.duration_since(first) >= seen.lasts,
        };
        if is_due {
            one.told_at = Some(now);
            // Of several that say the same, one is enough.
            let same = |tell: &Tell| matches!(tell, Tell::Wrong(it) if it.name == one.name && it.says == one.says && it.simulated == one.simulated);
            if !self.tells.iter().any(same) {
                self.tells.push(Tell::Wrong(one.clone()));
            }
        }
        one
    }

    fn no_more(&mut self, was: &Kept, now: Timestamp) {
        let long_over = was
            .over_at
            .is_some_and(|over| now.duration_since(over) >= AGAIN);
        if was.told_at.is_none() || was.unsaid || long_over {
            self.gone.push((was.name.clone(), was.which.clone()));
            return;
        }
        if was.over_at.is_some() {
            return;
        }
        let calm_at = was.calm_at.unwrap_or(now);
        let calm = if was.again { CALM_AGAIN } else { CALM };
        let over = now.duration_since(calm_at) >= calm;
        let one = Kept {
            calm_at: Some(calm_at),
            over_at: over.then_some(now),
            ..was.clone()
        };
        if over {
            self.tells.push(Tell::Over(one.clone()));
        }
        if one != *was {
            self.kept.push(one);
        }
    }
}
