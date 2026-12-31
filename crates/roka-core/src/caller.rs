use std::{borrow::Cow, net::IpAddr, sync::Arc};

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use crate::{Account, Held, Id, Permission, Reach, Refusal, Result, Topic};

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
    /// Who it is in truth, where that is somebody else than `account`: one who looks as him, and changes nothing, or who sits in his
    /// seat ([`Caller::is_seated`]). In the audit also who did it as somebody he stands in for.
    pub acting: Option<Id<Account>>,
    /// In whose seat he sits, in a system for trying: one who is made up. Where only what he is himself counts it is said all the same.
    pub seat: Option<Id<Account>>,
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
    /// When what he came with is over by the clock, or he looks as another no more, unless he goes on with it: nobody tells of that.
    pub until: Option<Timestamp>,
    /// It is the account of a guest: he reaches the addresses that are for guests, and is nobody everywhere else.
    pub guest: bool,
    /// Of who comes with a request: the marks it goes by for what is kept in memory. None: each transaction reads them itself.
    pub seen: Option<crate::Seen>,
}

pub(crate) fn seated() -> Refusal {
    Refusal::not_allowed("seated", "")
}

fn over_everything() -> Arc<Reach> {
    Arc::new(Reach {
        everything: true,
        ..Reach::default()
    })
}

impl Caller {
    /// A person who looks for himself, with all he holds.
    #[doc(hidden)]
    pub fn is_himself(&self) -> bool {
        let another = self.acting.is_some() || self.seat.is_some() || self.guest || self.shut;
        !another && self.key.is_none() && self.held.is_whole()
    }

    /// Somebody who is not signed in, as he comes with a request.
    pub fn anonymous(origin: Origin) -> Self {
        Self {
            origin,
            seen: Some(crate::Seen::default()),
            ..Self::default()
        }
    }

    /// The system, for a reason that is written down; it may do all.
    pub fn system(cause: impl Into<String>) -> Self {
        Self {
            way: Way::System,
            cause: cause.into(),
            origin: Origin {
                trace: roka_telemetry::trace_id(&tracing::Span::current()),
                ..Origin::default()
            },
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
        Err(Refusal::confirmation_required().into())
    }

    /// He does this as the one in whose seat he sits, and what a reset leaves is not his to change.
    pub fn is_seated(&self) -> bool {
        self.seat.is_some() && self.seat == self.account
    }
    /// Refuses who sits in the seat of another: what stays when a system for trying is reset is changed by himself.
    pub fn is_here_himself(&self) -> Result<()> {
        if self.is_seated() {
            return Err(seated().into());
        }
        Ok(())
    }

    pub fn is_system(&self) -> bool {
        self.way == Way::System
    }

    /// How far a permission goes for him, with that of those he stands in for; the system may do all.
    pub fn reach(&self, permission: Permission) -> Arc<Reach> {
        if self.is_system() {
            return over_everything();
        }
        self.held.reach_with_others(permission.name)
    }
    /// How far it goes by what is his own: for what nobody does by standing in for another, such as giving rights to a third.
    pub fn own_reach(&self, permission: Permission) -> Arc<Reach> {
        if self.is_system() {
            return over_everything();
        }
        self.held.reach(permission.name)
    }
    /// Whether he, or somebody he stands in for, holds it over anything at all; the system does.
    pub fn has(&self, permission: Permission) -> bool {
        self.is_system() || self.held.has_with_others(permission.name)
    }

    pub(crate) fn as_one(&self, for_whom: Option<Id<Account>>) -> Cow<'_, Self> {
        match for_whom {
            None => Cow::Borrowed(self),
            Some(other) => Cow::Owned(Self {
                account: Some(other),
                acting: self.account,
                ..self.clone()
            }),
        }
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

    /// What he holds now, and what he will hold without anybody giving it to him: what is paused, what is only to begin, in a role that
    /// is out of use for now; and so of those he stands in for, or is to. As this transaction sees it, asked in it: whoever has a
    /// connection waits for no second one. Without what he has by the roles named in `but`.
    fn sooner_or_later<'a>(
        &'a self,
        db: &'a crate::Reader,
        account: Id<Account>,
        but: &'a [String],
    ) -> futures_util::future::BoxFuture<'a, crate::Result<crate::Held>>;

    /// Whether all that the one holds, or will ([`Callers::sooner_or_later`]), the other holds now by grants of his own that end no
    /// earlier.
    fn lasts_as_long<'a>(
        &'a self,
        db: &'a crate::Reader,
        other: Id<Account>,
        one: Id<Account>,
        but: &'a [String],
    ) -> futures_util::future::BoxFuture<'a, crate::Result<bool>>;

    /// Nobody gives the account anything, nor puts anything into a role it has, until this transaction is done: whoever does so then
    /// finds what was made here for it.
    fn holds_no_more_meanwhile<'a>(
        &'a self,
        db: &'a crate::Tx,
        account: Id<Account>,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<()>>;

    /// Every person whose account is active who holds this role now, or stands in for one who does by it: each with what he holds by
    /// this role alone, as this transaction sees it.
    fn holders<'a>(
        &'a self,
        db: &'a crate::Reader,
        role: &'a str,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<Vec<Caller>>>;

    /// Every person whose account is active who holds any of these permissions over anything, or stands in for one who does, or has one of
    /// these records shared with him: whom a rule that asks for them might let, each with what he holds, as this transaction sees it.
    fn who_might<'a>(
        &'a self,
        db: &'a crate::Reader,
        permissions: &'a [&'a str],
        kind: &'a str,
        records: &'a [Uuid],
    ) -> futures_util::future::BoxFuture<'a, crate::Result<Vec<Caller>>>;

    /// SQL that nobody holds this permission over the record that stands there ([`crate::ReachedBy`]; none: over anything at all), but those
    /// who are left out, each with what stands before the columns of the record that says so: the administrator, who holds all, is as nobody.
    fn nobody_holds(
        &self,
        permission: crate::Permission,
        over: Option<&crate::ReachedBy>,
        but: &[(String, crate::NotHe)],
        asked: &mut crate::Asked<'_>,
    ) -> String;

    /// SQL that whom this column names is there, a person whose account is active, but those who are left out ([`Callers::nobody_holds`]).
    fn is_there(
        &self,
        column: &str,
        but: &[(String, crate::NotHe)],
        asked: &mut crate::Asked<'_>,
    ) -> String;

    /// SQL that all that this account holds is paused at that moment, what was shared with it too.
    fn is_stopped(&self, account: &str, now: &str) -> String;

    /// Of every person whose account is active what he holds, as this transaction sees it: read beneath what waits for it
    /// ([`crate::Reader::all_beneath`]).
    fn rights<'a>(
        &'a self,
        db: &'a crate::Reader,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<crate::Rights>>;

    /// When next after `since`, if at all, something begins or ends by the clock of what he holds: nobody tells of that.
    fn changes_at<'a>(
        &'a self,
        cx: &'a crate::Context,
        account: Id<Account>,
        since: Timestamp,
    ) -> futures_util::future::BoxFuture<'a, crate::Result<Option<Timestamp>>>;

    /// Whether the system has a permission of this name.
    fn knows(&self, permission: &str) -> bool;
}

/// What is told where what somebody may do has changed: he was given something, or it was taken from him.
pub fn rights_of(account: Id<Account>) -> Topic {
    Topic::of(RIGHTS_CHANGED, account.uuid())
}
/// What is told where that of many may have: what is in a role has changed.
pub const RIGHTS_CHANGED: &str = "rights";

/// That one, as it is shared.
pub struct CallersOf(
    pub Box<dyn Callers>,
    pub(crate) crate::memory::InMemory<crate::Rights>,
);

impl CallersOf {
    pub fn new(callers: impl Callers + 'static) -> Self {
        Self(Box::new(callers), crate::memory::InMemory::default())
    }

    /// Refuses where the account holds more than the caller, or the same for longer, who does something for it by `permission`: whoever
    /// gets hold of the account holds what it holds, and nobody is to get by it what he has not. Of the caller only what is his own now
    /// counts, not what he has by standing in for another; of the account also what it will hold some day ([`Callers::sooner_or_later`]), for whoever has
    /// got hold of it only has to wait. His own account gives him nothing he has not.
    pub async fn no_more_than_caller(
        &self,
        db: &crate::Reader,
        account: Id<Account>,
        permission: crate::Permission,
    ) -> Result<()> {
        match self.beyond(db, db.caller(), account, &[]).await? {
            None => Ok(()),
            Some(reason) => Err(Refusal::not_allowed(reason, permission.name).into()),
        }
    }

    /// The same before something is made that lets whoever has it be the account later on ([`crate::Pass`]).
    pub async fn may_make_pass(
        &self,
        tx: &crate::Tx,
        account: Id<Account>,
        permission: crate::Permission,
    ) -> Result<()> {
        self.0.holds_no_more_meanwhile(tx, account).await?;
        self.no_more_than_caller(tx, account, permission).await
    }

    /// The same of somebody who does not call, at the moment what he gave for the account is used (a link to come in by): false too where
    /// his own account is shut. What the account has by the roles named in `but` is not weighed.
    pub async fn reaches_still(
        &self,
        db: &crate::Reader,
        who: Id<Account>,
        account: Id<Account>,
        but: &[String],
    ) -> Result<bool> {
        let he = self.0.callers(db, &[who]).await?;
        let Some(he) = he.first().filter(|he| !he.shut) else {
            return Ok(false);
        };
        Ok(self.beyond(db, he, account, but).await?.is_none())
    }

    async fn beyond(
        &self,
        db: &crate::Reader,
        he: &Caller,
        account: Id<Account>,
        but: &[String],
    ) -> Result<Option<&'static str>> {
        if he.account == Some(account) && he.held.is_whole() {
            return Ok(None);
        }
        let his = self.0.sooner_or_later(db, account, but).await?;
        if !he.held.outranks(&his) {
            return Ok(Some("holds_more"));
        }
        if let Some(me) = he.account
            && !self.0.lasts_as_long(db, me, account, but).await?
        {
            return Ok(Some("longer_than_his"));
        }
        Ok(None)
    }
}
