//! What a system watches of itself: whether something is as it should be, looked at again and again, so that who runs the system is told
//! before the people who use it notice.

use std::{future::Future, sync::Arc, time::Duration};

use futures_util::future::BoxFuture;
use jiff::Timestamp;
use roka_core::{AtWork, Permission, Result};
use serde_json::{Value, json};

/// To see how the system is, and to be told when something is wrong with it: of all that has nobody else to be told ([`Lookout::told_to`]).
pub const LOOK_AFTER_SYSTEM: Permission = Permission::new(
    "watch.look_after",
    "See how the system is, and be told when something is wrong with it",
);

type Look = Arc<dyn Fn(AtWork) -> BoxFuture<'static, Result<Found>> + Send + Sync>;

/// One thing that is watched: `Module::looks_out` takes it.
///
/// All it says goes by keys of the words of the system (`App::words`). Under its name is what it is called. Under the key of each trouble
/// is what is wrong, in one line; under `<key>.means` what that means for people, and under `<key>.first` what is to be done first.
#[derive(Clone)]
pub struct Lookout {
    pub name: &'static str,
    /// The keys of the troubles it may find.
    pub troubles: &'static [&'static str],
    /// Who is told; none: whoever looks after the system as a whole.
    pub told_to: Option<Permission>,
    pub every: Duration,
    /// Where the pages show more of it.
    pub shown_at: Option<&'static str>,
    /// Tasks whose failing it tells of itself.
    pub tasks: &'static [&'static str],
    look: Look,
}

impl Lookout {
    /// Looks each minute. What takes longer than ten seconds is broken off, and counts as not seen. Nothing secret goes into what it
    /// finds, nor anything of the records of the system: it goes out by mail.
    pub fn new<F, Fut>(name: &'static str, troubles: &'static [&'static str], look: F) -> Self
    where
        F: Fn(AtWork) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Found>> + Send + 'static,
    {
        Self {
            name,
            troubles,
            told_to: None,
            every: Duration::from_mins(1),
            shown_at: None,
            tasks: &[],
            look: Arc::new(move |at| Box::pin(look(at))),
        }
    }
    /// Whoever holds this is told, and not who looks after the system as a whole.
    #[must_use]
    pub fn told_to(self, permission: Permission) -> Self {
        Self {
            told_to: Some(permission),
            ..self
        }
    }
    /// For what changes slowly, or costs something to look at.
    #[must_use]
    pub fn every(self, every: Duration) -> Self {
        Self { every, ..self }
    }

    /// Where the pages of the module show more of it, `"/scales"`: whoever is told gets there by it.
    #[must_use]
    pub fn shown_at(self, page: &'static str) -> Self {
        Self {
            shown_at: Some(page),
            ..self
        }
    }
    /// It tells of itself that these tasks fail, by their names: that they stopped is not told once more beside it.
    #[must_use]
    pub fn speaks_for(self, tasks: &'static [&'static str]) -> Self {
        Self { tasks, ..self }
    }

    #[doc(hidden)]
    pub async fn look(&self, at: AtWork) -> Result<Found> {
        (self.look)(at).await
    }
}

/// Words by their key, with what goes into them.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub key: &'static str,
    pub with: Value,
}

impl Said {
    pub fn new(key: &'static str, with: Value) -> Self {
        Self { key, with }
    }
}

/// What a look came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// All is well, and how it stands, where there is something to be said of it: 43 % left.
    Well(Option<Said>),
    /// There is nothing to be looked at here, and why.
    Nothing(Said),
    Wrong(Vec<Trouble>),
}

impl Found {
    /// All is well where there is no trouble.
    pub fn of(troubles: Vec<Trouble>, well: Option<Said>) -> Self {
        if troubles.is_empty() {
            Self::Well(well)
        } else {
            Self::Wrong(troubles)
        }
    }
}

/// Something that is wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct Trouble {
    /// Which of its kind it is, where there may be several at once: told of one, people are told of the other too.
    pub which: String,
    pub says: Said,
    /// Since when; none: since it was first seen.
    pub since: Option<Timestamp>,
    /// It is told only once it has been so for this long.
    pub lasts: Duration,
    /// Nothing is said when it is over: it ends by itself, and not because all is well.
    pub ends_unsaid: bool,
    /// In the words of the program, for whoever looks into it: seen by who looks after the system, and never sent out.
    pub why: Option<String>,
    /// It is the simulated side of a service outside that does not go well: whoever is told is told that too.
    pub simulated: bool,
}

impl Trouble {
    pub fn new(key: &'static str) -> Self {
        Self {
            which: String::new(),
            says: Said::new(key, json!({})),
            since: None,
            lasts: Duration::ZERO,
            ends_unsaid: false,
            why: None,
            simulated: false,
        }
    }
    /// What goes into its words. That it changes is no other trouble.
    #[must_use]
    pub fn with(mut self, with: Value) -> Self {
        self.says.with = with;
        self
    }
    #[must_use]
    pub fn which(self, which: impl Into<String>) -> Self {
        Self {
            which: which.into(),
            ..self
        }
    }
    #[must_use]
    pub fn since(self, since: Timestamp) -> Self {
        Self {
            since: Some(since),
            ..self
        }
    }
    /// What comes and goes by itself is not told at once.
    #[must_use]
    pub fn once_it_lasts(self, lasts: Duration) -> Self {
        Self { lasts, ..self }
    }
    /// That it is seen no more does not mean that all is well: it is let go without a word.
    #[must_use]
    pub fn ends_unsaid(self) -> Self {
        Self {
            ends_unsaid: true,
            ..self
        }
    }
    #[must_use]
    pub fn simulated(self, simulated: bool) -> Self {
        Self { simulated, ..self }
    }
    #[must_use]
    pub fn why(self, why: impl Into<String>) -> Self {
        Self {
            why: Some(why.into()),
            ..self
        }
    }
}
