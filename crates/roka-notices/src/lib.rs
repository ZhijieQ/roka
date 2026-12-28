//! Telling people what happened: a few words and a link, in their inbox, and by the ways out each chose for that sort of thing
//! (mail, or what a system brings). Nobody is told of what he does not see: that is looked at before it is shown or sent, as
//! whoever he is then. The words are put in his language when he reads them. Outside his quiet hours only, and of one sort no more
//! than one message in ten minutes on each way out: what comes meanwhile goes together at the end of them.

extern crate roka_core as roka;

mod mine;
mod out;
mod standing;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use futures_util::future::BoxFuture;
use jiff::{SignedDuration, civil::Time};
use roka_core::{
    Account, CallersOf, Departure, Due, GoesCold, GoesWarm, Id, Leaves, OLD_DATA, Reader, Resource,
    Result, RoleAt, Round, Secret, Setting, Tx, clear_out,
};
use roka_tasks::Enqueue as _;
use roka_web::{Module, SIGNED_IN, delete, get, post, put};
use roka_words::{Text, Words};
use serde_json::Value;
use uuid::Uuid;

pub use mine::{Shown, WayTo, ways_to};
use out::{Gather, Out};
pub use standing::Reminders;

/// So many people are told by one task.
const TOGETHER: usize = 200;

/// After how many days what somebody has read is put aside; none: it stays where it is.
pub const WARM_AFTER: Setting<Option<i64>> = Setting::new(
    "notices.warm_after_days",
    "Days until notices that were read are put aside",
    || None,
)
.least(1)
.most(36_500)
.for_all()
.in_group(OLD_DATA);

/// After how many days what was put aside of them is pressed; none: it stays as it is.
pub const COLD_AFTER: Setting<Option<i64>> = Setting::new(
    "notices.cold_after_days",
    "Days until notices that were read are pressed",
    || None,
)
.least(1)
.most(36_500)
.for_all()
.in_group(OLD_DATA);

/// A record of which somebody is still reminded is not put aside.
pub const KEEPS_HOT: &str = "FROM roka_notices.standing AS s WHERE s.record_id = {id}";

const NOT_HELD: &str = "NOT EXISTS (SELECT FROM roka_notices.sent AS s WHERE s.notice_id = roka_notices.notice.id AND s.outcome = 'held')";

/// What somebody is told.
#[derive(Clone, Debug)]
pub struct Notice {
    /// What sort of thing happened, `order_paid`: he chooses by it where else he is told.
    pub kind: &'static str,
    pub said: Text,
    /// Where he sees more; whether he may is asked when he goes there.
    pub link: Option<String>,
    about: Option<(&'static str, Uuid)>,
}

impl Notice {
    /// Words as they are, in whatever language they were written.
    pub fn new(kind: &'static str, text: impl Into<Text>) -> Self {
        Self {
            kind,
            said: text.into(),
            link: None,
            about: None,
        }
    }
    /// The words of a key, put in his language when he reads them, with what goes in: the key is its sort as well.
    pub fn words(key: &'static str, with: Value) -> Self {
        Self::new(key, Text::words(key, with))
    }
    #[must_use]
    pub fn link(self, link: impl Into<String>) -> Self {
        Self {
            link: Some(link.into()),
            ..self
        }
    }
    /// What it is about: who does not see that is not told.
    #[must_use]
    pub fn about<T: Resource>(self, id: Id<T>) -> Self {
        Self {
            about: Some((T::NAME, id.uuid())),
            ..self
        }
    }
}

/// A way out besides the inbox: mail, a message to a telephone, a messenger. It gets the words in his language, and finds the
/// address itself.
pub trait Channel: Send + Sync {
    fn name(&self) -> &'static str;
    /// Whether anything reaches him this way: he has an address there. Where he chooses how he is told, he is shown that none does.
    fn reaches<'a>(&'a self, db: &'a Reader, to: Id<Account>) -> BoxFuture<'a, Result<bool>>;
    /// The service outside it goes by, which may be simulated ([`roka_core::outside`]); none: it is what it is.
    fn service(&self) -> Option<&'static str> {
        None
    }
    /// Has it go out once the transaction is committed. The link is whole, to be opened from anywhere.
    fn send(&self, tx: &Tx, to: Id<Account>, text: &str, link: Option<&str>) -> Result<()>;
    /// It gets words to a telephone number as such, whoever has it ([`Channel::text`]): a system that sends codes to sign in by
    /// sends them by the first of its channels that does.
    fn texts(&self) -> bool {
        false
    }
    /// Has these words go to a number (`+491511234567`) once the transaction is committed. A code may be in them: the task that sends
    /// them keeps them as they are given, and opens them ([`roka_core::Context::reveal`]) only as they go out; they stand in no log.
    fn text(&self, _: &Tx, _number: &str, _words: &Secret) -> Result<()> {
        Err(anyhow::anyhow!("{} sends nothing to a number", self.name()).into())
    }
}

/// The ways out a system has, by name, and where people open the system.
#[derive(Default)]
pub struct Channels {
    pub ways: BTreeMap<&'static str, Arc<dyn Channel>>,
    pub at: String,
}

impl Channels {
    /// A place in the system (`/orders/1`) as it is opened from outside of it, from a letter.
    fn whole(&self, link: Option<&str>) -> Option<String> {
        link.map(|link| {
            if link.starts_with('/') {
                format!("{}{link}", self.at)
            } else {
                link.to_owned()
            }
        })
    }
}

/// The ways out a sort of thing goes by for whoever has not said where else he is told (a shipment's news by mail): the system
/// says so (`App::notices_by_default`); once he chooses, his choice is all.
/// Some sorts also keep quiet hours for whoever has set none of his own (`App::quiet_by_default`): from, to, by the clock he is told moments by.
#[derive(Default)]
pub struct Defaults {
    pub ways: BTreeMap<&'static str, Vec<&'static str>>,
    pub quiet: BTreeMap<&'static str, (Time, Time)>,
}

impl Defaults {
    fn of(&self, kind: &str) -> Vec<String> {
        self.ways
            .get(kind)
            .map(|c| c.iter().map(|c| (*c).to_owned()).collect())
            .unwrap_or_default()
    }
}

/// The sorts of notices the modules send (`Module::notices`).
#[derive(Default)]
pub struct Kinds(pub BTreeSet<&'static str>);

pub trait Notify {
    /// Tells him, once this is committed. A notice of a sort no module sends is a mistake of the code: nobody could choose
    /// where else he is told of it.
    fn notify(&self, to: Id<Account>, notice: Notice) -> Result<()> {
        self.notify_all(&[to], notice)
    }
    /// Tells all of them the same, each once: as many trips as for one.
    fn notify_all(&self, to: &[Id<Account>], notice: Notice) -> Result<()>;
    /// Tells every person who holds a role now, and whoever stands in for one who does: `tx.notify_role(&CLERK, notice)`, or in one
    /// place, `CLERK.at(STORE.at(store.id))`: those who hold it there, around it, or over everything. Of a notice about a record it
    /// is those who see that one by this role, whatever else they hold. How many were told: where it is nobody, whoever says it
    /// decides what then, for nobody will hear of it.
    fn notify_role(
        &self,
        to: impl Into<RoleAt> + Send,
        notice: Notice,
    ) -> impl Future<Output = Result<usize>> + Send;
}

impl Notify for Tx {
    fn notify_all(&self, to: &[Id<Account>], notice: Notice) -> Result<()> {
        let kinds: Arc<Kinds> = self.shared()?;
        if !kinds.0.contains(notice.kind) {
            return Err(anyhow::anyhow!(
                "a notice of {}, which no module sends: Module::notices",
                notice.kind
            )
            .into());
        }
        if self.shared::<Reminders>()?.of(notice.kind).is_some() {
            return Err(anyhow::anyhow!(
                "a notice of {}, of which people are reminded for as long as it is so: that is told by itself",
                notice.kind
            )
            .into());
        }
        if let Some((about, _)) = notice.about
            && self.context().kinds.get(about).is_none()
        {
            return Err(anyhow::anyhow!(
                "a notice about a {about} that is no resource of a module: Module::resource"
            )
            .into());
        }
        if self.context().strict {
            notice.said.is_whole(&*self.shared::<Words>()?)?;
        }
        let mut seen = BTreeSet::new();
        let to: Vec<Uuid> = to
            .iter()
            .map(|id| id.uuid())
            .filter(|id| seen.insert(*id))
            .collect();
        let (kind, id_of) = notice.about.unzip();
        let now = self.now();
        let said = serde_json::to_value(&notice.said)?;
        for some in to.chunks(TOGETHER) {
            let ids: Vec<Uuid> = some.iter().map(|_| self.new_id::<Shown>().uuid()).collect();
            let (all, to, said) = (ids.clone(), some.to_vec(), said.clone());
            self.with_commit(|last| {
                last.change(
                    "notice",
                    Some(some.len() as u64),
                    "INSERT INTO roka_notices.notice (id, account_id, kind, said, link, about_kind, about_id, at) SELECT id, account_id, $3, $4, $5, $6, $7, $8 FROM unnest($1::uuid[], $2::uuid[]) AS t (id, account_id)",
                    vec![
                        Box::new(all),
                        Box::new(to),
                        Box::new(notice.kind),
                        Box::new(said),
                        Box::new(notice.link.clone()),
                        Box::new(kind),
                        Box::new(id_of),
                        Box::new(now),
                    ],
                );
            });
            self.enqueue(Out { notices: ids })?;
        }
        Ok(())
    }

    async fn notify_role(&self, to: impl Into<RoleAt> + Send, notice: Notice) -> Result<usize> {
        let RoleAt { role, place } = to.into();
        let callers: Arc<CallersOf> = self.shared()?;
        let mut all = callers.0.holders(self, role).await?;
        if let Some(place) = place {
            all.retain(|one| one.held.counts_in(place));
        }
        if let Some((kind, id)) = notice.about
            && let Some(kind) = self.context().kinds.get(kind)
        {
            let sees = (kind.seen_by_each)(Reader::clone(self), id, all.clone()).await?;
            let mut sees = sees.into_iter();
            all.retain(|_| sees.next() == Some(true));
        }
        let to: Vec<Id<Account>> = all.iter().filter_map(|one| one.account).collect();
        if to.is_empty() {
            tracing::warn!(
                role,
                notice = notice.kind,
                "nobody holds the role a notice is for"
            );
        }
        self.notify_all(&to, notice)?;
        Ok(to.len())
    }
}

/// The routes of the inbox.
pub fn module() -> Module {
    Module::new("notices")
        .notices(&["roka.notices.address_bounced"])
        // What he was told goes with him.
        .hears(|tx: Tx, left: Arc<Leaves>| async move {
            if left.how == Departure::Closed {
                for table in ["choice", "chose", "quiet", "sent", "notice"] {
                    let table = format!("roka_notices.{table}");
                    tx.unchecked("what he was told goes with him, that which is old too")
                        .removes(left.account, &table, "account_id = $1")
                        .await?;
                }
            }
            Ok(())
        })
        .task::<Out>()
        .task::<Gather>()
        .setting(&WARM_AFTER)
        .warm(
            GoesWarm::rows(
                ("notices", "roka_notices.notice"),
                "at",
                &WARM_AFTER,
                format!(
                    "(NOT roka_notices.notice.shown OR roka_notices.notice.read_at IS NOT NULL) AND {NOT_HELD}"
                ),
            )
            .with(&[("roka_notices.sent", "notice_id")]),
        )
        .setting(&COLD_AFTER)
        .cold(GoesCold::rows("notices", "account_id", &COLD_AFTER))
        .may_be_pressed(
            "roka_notices.notice",
            "what was read counts among nothing: only what is unread is counted",
        )
        .may_be_pressed(
            "roka_notices.sent",
            "it is looked at beside its notice, and counted only while it is new",
        )
        .round(Round::every(
            Duration::from_hours(1),
            "notices.forget_told",
            forget_told,
        ))
        .topics(&[standing::STANDING])
        .round(Round::every(
            Duration::from_mins(1),
            standing::REMIND,
            standing::remind,
        ).at_least_every(Duration::from_mins(5)))
        .routes([
            get("/api/me/notices", SIGNED_IN, mine::inbox).live(),
            get("/api/me/reminders", SIGNED_IN, standing::mine).live(),
            post("/api/me/notices/read", SIGNED_IN, mine::read).always("how it looks to him is his own")
                .repeatable("what is read once is read"),
            get("/api/me/notices/choices", SIGNED_IN, mine::choices),
            put("/api/me/notices/choices", SIGNED_IN, mine::choose).always("how it looks to him is his own")
                .refuses(&["channel_unknown", "notice_unknown"]),
            get("/api/me/notices/quiet", SIGNED_IN, mine::quiet),
            put("/api/me/notices/quiet", SIGNED_IN, mine::be_quiet).always("how it looks to him is his own")
                .refuses(&["quiet_empty", "zone_unknown"]),
            delete("/api/me/notices/quiet", SIGNED_IN, mine::no_quiet).always("how it looks to him is his own"),
        ])
}

/// Lets go of what people were reminded of once it went out: it is in no inbox, and nobody asks for it.
async fn forget_told(due: Due) -> Result<()> {
    let cx = due.context();
    let reminders = cx.shared::<Reminders>()?;
    let reminders: Vec<&str> = reminders.0.iter().map(|one| one.name).collect();
    let old = format!("at < $1 AND kind = ANY ($2) AND {NOT_HELD}");
    let day = cx.now() - SignedDuration::from_hours(24);
    clear_out(cx, "roka_notices.notice", &old, &[&day, &reminders]).await
}

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "notices");
