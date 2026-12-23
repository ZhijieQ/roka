//! The sources of a system, as its modules said them together.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

use super::{Inbound, Judge, Says, Take, Told, said_at, taken};

/// What is not from a source is in the audit once in so long, with how often it was: anybody can send something.
const SAID_EVERY: SignedDuration = SignedDuration::from_mins(1);

/// What does the messages of one type, or all of a source.
pub(super) struct Taker {
    /// None: whatever type it is.
    r#type: Option<&'static str>,
    pub(super) take: Take,
    about: Option<&'static str>,
    pub(super) stopped: Option<Told>,
}

/// A source as the modules said it together.
pub(super) struct Source {
    pub(super) name: &'static str,
    pub(super) judge: Arc<dyn Judge>,
    /// The field that says the type, where its messages go by that.
    field: Option<&'static str>,
    takers: Vec<Taker>,
    pub(super) keeps: Vec<&'static str>,
    pub(super) sealed: bool,
    pub(super) needs: Vec<&'static str>,
}

impl Source {
    /// What does this one; none where nobody takes its type.
    pub(super) fn taker(&self, body: &[u8]) -> Option<&Taker> {
        let Some(field) = self.field else {
            return self.takers.first();
        };
        let body: Value = serde_json::from_slice(body).ok()?;
        let r#type = body.get(field)?.as_str()?;
        self.takers.iter().find(|t| t.r#type == Some(r#type))
    }
    /// What it is about.
    pub(super) fn said_of(&self, body: &[u8]) -> Option<String> {
        let at = self.taker(body)?.about?;
        said_at(&serde_json::from_slice(body).ok()?, at)
    }
}

/// How often something came to a source that was not from it, since that was written down last.
struct NotFrom {
    said: Timestamp,
    since: u64,
}

/// The sources a system has: one for each name, those given by type put together.
#[derive(Default)]
pub struct Sources {
    pub(super) all: Vec<Source>,
    not_from: Mutex<HashMap<&'static str, NotFrom>>,
}

impl Sources {
    /// Puts together what the modules gave: the types of one source go each to its own; what does not fit is told.
    pub fn of(all: Vec<Inbound>) -> std::result::Result<Self, String> {
        let mut sources: Vec<Source> = Vec::new();
        let mut typed = Vec::new();
        for one in all {
            let name = one.name;
            let (judge, field, take) = match one.says {
                Says::Types(types, take) => {
                    typed.push((
                        types,
                        take,
                        Inbound {
                            says: Says::Types(Vec::new(), taken(|_, _| async { Ok(()) })),
                            ..one
                        },
                    ));
                    continue;
                }
                Says::All(judge, take) => (judge, None, Some(take)),
                Says::ByType(judge, field) => (judge, Some(field), None),
            };
            if sources.iter().any(|s| s.name == name) {
                return Err(format!("the source {name} is given twice"));
            }
            let takers = take.map(|take| Taker {
                r#type: None,
                take,
                about: one.about,
                stopped: one.stopped,
            });
            sources.push(Source {
                name,
                judge,
                field,
                takers: takers.into_iter().collect(),
                keeps: one.keeps,
                sealed: one.sealed,
                needs: one.needs,
            });
        }
        for (types, take, one) in typed {
            let name = one.name;
            let source = sources.iter_mut().find(|s| s.name == name);
            let Some(source) = source else {
                return Err(format!(
                    "how the source {name} is seen to be itself is said by nobody: Inbound::by_type"
                ));
            };
            if source.field.is_none() {
                return Err(format!(
                    "the source {name} is given whole and by type of message"
                ));
            }
            for r#type in types {
                if source.takers.iter().any(|t| t.r#type == Some(r#type)) {
                    return Err(format!(
                        "the messages {type} of the source {name} go to two"
                    ));
                }
                source.takers.push(Taker {
                    r#type: Some(r#type),
                    take: take.clone(),
                    about: one.about,
                    stopped: one.stopped.clone(),
                });
            }
            source.keeps.extend(one.keeps);
            source.sealed |= one.sealed;
            source.needs.extend(one.needs);
        }
        for source in &mut sources {
            source.needs.sort_unstable();
            source.needs.dedup();
            if source.takers.is_empty() {
                return Err(format!(
                    "nobody takes what the source {} sends",
                    source.name
                ));
            }
        }
        Ok(Self {
            all: sources,
            not_from: Mutex::default(),
        })
    }

    pub(super) fn get(&self, name: &str) -> Option<&Source> {
        self.all.iter().find(|s| s.name == name)
    }

    /// One more came that was not from there: how often it was since that was written down last, where it is to be written down.
    pub(super) fn not_from(&self, source: &'static str, now: Timestamp) -> Option<u64> {
        let mut all = self.not_from.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(known) = all.get_mut(source) else {
            let first = NotFrom {
                said: now,
                since: 0,
            };
            all.insert(source, first);
            return Some(1);
        };
        known.since += 1;
        if now.duration_since(known.said) < SAID_EVERY {
            return None;
        }
        known.said = now;
        Some(std::mem::take(&mut known.since))
    }
}
