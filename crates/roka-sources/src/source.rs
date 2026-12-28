use std::{marker::PhantomData, time::Duration};

use crate::kind::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnlyLooks {}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MayWrite {}

pub struct Source<W = OnlyLooks> {
    pub(crate) about: About,
    may: PhantomData<fn() -> W>,
}

impl<W> Clone for Source<W> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<W> Copy for Source<W> {}
impl<W> std::fmt::Debug for Source<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.about.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct About {
    pub name: &'static str,
    pub kind: Kind,
    pub setting: &'static str,
    pub says: &'static str,
    pub most: usize,
    pub within: Duration,
    pub may_write: bool,
    pub needed: bool,
}

impl Source<OnlyLooks> {
    const fn of(kind: Kind, name: &'static str, setting: &'static str, says: &'static str) -> Self {
        Self {
            about: About {
                name,
                kind,
                setting,
                says,
                most: 5,
                within: Duration::from_secs(10),
                may_write: false,
                needed: false,
            },
            may: PhantomData,
        }
    }
    pub const fn postgres(name: &'static str, setting: &'static str, says: &'static str) -> Self {
        Self::of(Kind::Postgres, name, setting, says)
    }
    #[cfg(feature = "mysql")]
    pub const fn mysql(name: &'static str, setting: &'static str, says: &'static str) -> Self {
        Self::of(Kind::Mysql, name, setting, says)
    }
    #[must_use]
    pub const fn may_write(self) -> Source<MayWrite> {
        Source {
            about: About {
                may_write: true,
                ..self.about
            },
            may: PhantomData,
        }
    }
}

impl<W> Source<W> {
    #[must_use]
    pub const fn most(self, connections: usize) -> Self {
        Self {
            about: About {
                most: connections,
                ..self.about
            },
            may: PhantomData,
        }
    }
    #[must_use]
    pub const fn within(self, within: Duration) -> Self {
        Self {
            about: About {
                within,
                ..self.about
            },
            may: PhantomData,
        }
    }
    #[must_use]
    pub const fn needed(self) -> Self {
        Self {
            about: About {
                needed: true,
                ..self.about
            },
            may: PhantomData,
        }
    }
    pub const fn about(&self) -> About {
        self.about
    }
}
