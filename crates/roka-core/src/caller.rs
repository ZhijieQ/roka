use std::{net::IpAddr, sync::Arc};

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use crate::{Account, Held, Id, Permission, Reach, Refusal, Result};

/// How somebody does something.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    /// A person, signed in or not.
    #[default]
    Person,
    /// A program with a key of its own.
    Program,
    /// An AI assistant a person let in, on his behalf: only by the tools he gave it, and what changes something only once he
    /// confirmed it.
    Assistant,
    /// The system: a task, a clock, a command.
    System,
}

impl Way {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Program => "program",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }
}

/// Where a request came from, for the audit.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    pub address: Option<IpAddr>,
    /// What the client calls itself.
    pub agent: String,
    /// The same number as in the log.
    pub trace: Option<Uuid>,
    /// The languages it asks for, best first (`Accept-Language`).
    pub languages: Vec<String>,
}

impl Origin {
    /// The network it comes from, for what is counted by where it comes from: of IPv6 what one subscriber is given, the first 64
    /// bits. All whose address is not known are one: what cannot be told apart is not let through uncounted.
    pub fn network(&self) -> IpAddr {
        match self.address.map(|a| a.to_canonical()) {
            Some(IpAddr::V6(ip)) => IpAddr::V6((ip.to_bits() & !u128::from(u64::MAX)).into()),
            Some(ip @ IpAddr::V4(_)) => ip,
            None => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        }
    }
}

/// Who does something, with what he may do at this moment.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub account: Option<Id<Account>>,
    pub way: Way,
    /// The key he came with, if it was one.
    pub key: Option<Uuid>,
    pub held: Held,
    pub origin: Origin,
    /// The session he came with, as it is kept.
    pub session: Option<Vec<u8>>,
    /// When he last showed, in this session, that it is he.
    pub confirmed: Option<Timestamp>,
    /// For the system: what does it.
    pub cause: String,
    /// He came by his password alone where a second factor is wanted: he may do nothing but set one up.
    pub second_factor_missing: bool,
    /// Who it is in truth, where that is somebody else than `account`: one who looks as him, and changes nothing.
    pub acting: Option<Id<Account>>,
    /// He showed what he came with in `Authorization`, not in a cookie: a device or a program, which no other site can make send it.
    pub bearer: bool,
    /// The language he chose for what the program says to him, if he chose one.
    pub language: Option<String>,
    /// Of an assistant: the tools it was given, by the names of their routes.
    pub tools: Option<Vec<String>>,
    /// He came by the number his session had until just now: he may look, and change nothing.
    pub former: bool,
    /// The account is shut or closed, though what it holds is still known: nothing is done in its name.
    pub shut: bool,
}

impl Caller {
    /// Somebody who is not signed in.
    pub fn anonymous(origin: Origin) -> Self {
        Self {
            origin,
            ..Self::default()
        }
    }

    /// The system, for a reason that is written down; it may do all.
    pub fn system(cause: impl Into<String>) -> Self {
        Self {
            way: Way::System,
            cause: cause.into(),
            ..Self::default()
        }
    }

    /// Refuses who has not shown in the last ten minutes, in this session, that it is he: the pages ask him for it and send the same
    /// again. For a route that always wants it: `.confirmed()`.
    pub fn confirmed_lately(&self, now: Timestamp) -> Result<()> {
        const CONFIRMED_FOR: SignedDuration = SignedDuration::from_mins(10);
        let lately = |at| now.duration_since(at) < CONFIRMED_FOR;
        if self.is_system() || self.confirmed.is_some_and(lately) {
            return Ok(());
        }
        Err(Refusal::new(401, "confirmation_required").passing().into())
    }

    pub fn is_system(&self) -> bool {
        self.way == Way::System
    }

    /// How far a permission goes for him; the system may do all.
    pub fn reach(&self, permission: Permission) -> Arc<Reach> {
        if self.is_system() {
            return Arc::new(Reach {
                everything: true,
                ..Reach::default()
            });
        }
        self.held.reach(permission.name)
    }

    pub fn account(&self) -> Result<Id<Account>> {
        self.account.ok_or_else(|| Refusal::not_signed_in().into())
    }
}

/// Who somebody is, with what he holds now, without his asking anything: to look whether he sees what he is told of, or holds
/// more than whoever does something to his account. Of an account that is shut it is what it holds as well, and says that it is
/// ([`Caller::shut`]).
pub trait Callers: Send + Sync {
    fn caller<'a>(
        &'a self,
        cx: &'a crate::Context,
        account: Id<Account>,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<Caller>>;

    /// The same of many, in their order, as this transaction sees it: as many trips as for one.
    fn callers<'a>(
        &'a self,
        db: &'a crate::Reader,
        accounts: &'a [Id<Account>],
    ) -> futures_util::future::BoxFuture<'a, crate::Result<Vec<Caller>>>;

    /// What he holds as this transaction sees it, asked in it: whoever has a connection waits for no second one.
    fn held<'a>(
        &'a self,
        db: &'a crate::Reader,
        account: Id<Account>,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<crate::Held>>;

    /// Whether the system has a permission of this name.
    fn knows(&self, permission: &str) -> bool;
}
/// That one, as it is shared.
pub struct CallersOf(pub Box<dyn Callers>);

impl CallersOf {
    /// Refuses where the account holds more than the caller, who does something for it by `permission`: whoever gets hold of the
    /// account holds what it holds, and nobody is to get by it what he has not.
    pub async fn no_more_than_caller(
        &self,
        db: &crate::Reader,
        account: Id<Account>,
        permission: crate::Permission,
    ) -> Result<()> {
        let his = self.0.held(db, account).await?;
        if db.caller().held.outranks(&his) {
            Ok(())
        } else {
            Err(Refusal::not_allowed("holds_more", permission.name).into())
        }
    }
}
