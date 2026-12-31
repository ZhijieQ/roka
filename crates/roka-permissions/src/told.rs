use std::time::Duration;

use jiff::Timestamp;
use roka_core::{
    Account, Action, Caller, Choice, Happening, Id, Over, Reader, Record, Result, Scope, Tx,
};
use roka_tasks::{Enqueue as _, Job, Task};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    grants::{GrantRow, SEEN},
    pauses::Pause,
    stand_ins::StandIn,
};

/// What somebody may do is another than before. It is told when all is written, so whoever hears it asks how it is now. It may be told
/// where nothing is different in the end: he has the same by another grant too.
#[derive(Clone, Debug)]
pub struct RightsChanged {
    /// Whose rights: who holds it first, then those who stand in for him now. None: of everybody who has one of `roles`.
    pub accounts: Vec<Id<Account>>,
    /// By which roles; none: all he has.
    pub roles: Vec<String>,
    /// Over what he has them; none: wherever that is.
    pub over: Vec<Scope>,
    pub because: Because,
    about: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Because {
    /// He was given a role, or it began by the clock; or it is his till another time than before.
    GrantBegan,
    /// It was taken back, or is over by the clock.
    GrantEnded,
    /// He stands in for this one from now on.
    StandInBegan {
        whom: Id<Account>,
    },
    StandInEnded {
        whom: Id<Account>,
    },
    /// What he has does not count.
    PauseBegan,
    PauseEnded,
    /// Another is in the role than before, or it was put out of use or in use again.
    RoleChanged,
}

impl Happening for RightsChanged {
    const NAME: &'static str = "permissions.rights_changed";
    fn about(&self) -> Option<Uuid> {
        Some(self.about)
    }
}

pub(crate) fn counts(begins: Option<Timestamp>, until: Option<Timestamp>, now: Timestamp) -> bool {
    begins.is_none_or(|at| at <= now) && until.is_none_or(|at| at > now)
}

pub(crate) fn scope_of(scope: Over, place: Option<(String, Uuid)>, below: bool) -> Scope {
    match (scope, place) {
        (Over::Place, Some((kind, id))) => Scope::Place { kind, id, below },
        (Over::Own, _) => Scope::Own,
        (Over::Everything | Over::Place, _) => Scope::Everything,
    }
}

async fn with_those_in_his_place(tx: &Tx, account: Id<Account>) -> Result<Vec<Id<Account>>> {
    let sql = "SELECT ARRAY(SELECT DISTINCT by_id FROM roka_permissions.stand_in WHERE for_id = $1 AND ended_at IS NULL AND begins_at <= $2 AND until > $2 ORDER BY by_id)";
    let others: Vec<Id<Account>> = tx.scalar(sql, &[&account, &tx.now()]).await?;
    Ok([account].into_iter().chain(others).collect())
}

pub(crate) async fn grants(
    tx: &Tx,
    account: Id<Account>,
    what: Vec<(String, Scope)>,
    (because, about): (Because, Uuid),
) -> Result<()> {
    if what.is_empty() {
        return Ok(());
    }
    let (mut roles, over): (Vec<_>, Vec<_>) = what.into_iter().unzip();
    roles.sort_unstable();
    roles.dedup();
    tx.tell(RightsChanged {
        accounts: with_those_in_his_place(tx, account).await?,
        roles,
        over,
        because,
        about,
    })
    .await
}

pub(crate) async fn grant(tx: &Tx, one: &GrantRow, because: Because) -> Result<()> {
    let what = vec![(one.of().role, one.over())];
    grants(tx, one.account_id, what, (because, one.id.uuid())).await
}

#[derive(Record)]
struct HeldThere {
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    below: bool,
}

pub(crate) async fn stand_in(tx: &Tx, one: &StandIn, begins: bool) -> Result<()> {
    let sql = "SELECT DISTINCT scope, place_kind, place_id, below FROM roka_permissions.grant WHERE account_id = $1 AND role = ANY ($2) AND ended_at IS NULL AND (begins_at IS NULL OR begins_at <= $3) AND (until IS NULL OR until > $3)";
    let held: Vec<HeldThere> = tx.all(sql, &[&one.for_id, &one.roles, &tx.now()]).await?;
    let whom = one.for_id;
    tx.tell(RightsChanged {
        accounts: vec![one.by_id],
        roles: one.roles.clone(),
        over: held
            .into_iter()
            .map(|at| scope_of(at.scope, at.place_kind.zip(at.place_id), at.below))
            .collect(),
        because: if begins {
            Because::StandInBegan { whom }
        } else {
            Because::StandInEnded { whom }
        },
        about: one.id.uuid(),
    })
    .await
}

pub(crate) async fn pause(tx: &Tx, one: &Pause, because: Because) -> Result<()> {
    let place = one.place_kind.clone().zip(one.place_id);
    let over = one.scope.map(|scope| scope_of(scope, place, true));
    tx.tell(RightsChanged {
        accounts: with_those_in_his_place(tx, one.account_id).await?,
        roles: one.role.iter().cloned().collect(),
        over: over.into_iter().collect(),
        because,
        about: one.id.uuid(),
    })
    .await
}

pub(crate) async fn role(tx: &Tx, name: &str) -> Result<()> {
    let print = roka_guard::print_of([b"role ".as_slice(), name.as_bytes()]);
    tx.tell(RightsChanged {
        accounts: Vec::new(),
        roles: vec![name.to_owned()],
        over: Vec::new(),
        because: Because::RoleChanged,
        about: roka_guard::id_of_print(&print),
    })
    .await
}

const AGAIN: &[Duration] = &[
    Duration::from_secs(10),
    Duration::from_mins(1),
    Duration::from_mins(5),
    Duration::from_mins(30),
];

#[derive(Serialize, Deserialize)]
pub(crate) struct Brought {
    pub(crate) role: String,
}

impl Task for Brought {
    const NAME: &'static str = "permissions.role_brought";
    const AGAIN: &'static [Duration] = AGAIN;

    async fn run(self, job: Job) -> Result<()> {
        job.finish(|tx| {
            let name = self.role.clone();
            async move { role(&tx, &name).await }
        })
        .await
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Moment {
    of: Kind,
    id: Uuid,
    begins: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum Kind {
    Grant,
    StandIn,
    Pause,
}

impl Moment {
    pub(crate) fn wait(
        tx: &Tx,
        (of, id): (Kind, Uuid),
        begins: Option<Timestamp>,
        until: Option<Timestamp>,
    ) -> Result<()> {
        for (at, begins) in [(begins, true), (until, false)] {
            if let Some(at) = at.filter(|at| *at > tx.now()) {
                tx.enqueue_at(Self { of, id, begins }, at)?;
            }
        }
        Ok(())
    }

    async fn reached(self, tx: Tx) -> Result<()> {
        let Some(there) = There::read(&tx, self.of, self.id).await? else {
            return Ok(());
        };
        let (begins, until) = there.when();
        let Some(at) = (if self.begins { begins } else { until }) else {
            return Ok(());
        };
        if at > tx.now() {
            return tx.enqueue_at(self, at);
        }
        if self.begins && !counts(begins, until, tx.now()) {
            return Ok(());
        }
        match there {
            There::Grant(one) if self.begins => grant(&tx, &one, Because::GrantBegan).await,
            There::Grant(one) => grant(&tx, &one, Because::GrantEnded).await,
            There::StandIn(one) => stand_in(&tx, &one, self.begins).await,
            There::Pause(one) => pause(&tx, &one, Because::PauseEnded).await,
        }
    }
}

enum There {
    Grant(GrantRow),
    StandIn(StandIn),
    Pause(Pause),
}

impl There {
    async fn read(tx: &Tx, of: Kind, id: Uuid) -> Result<Option<Self>> {
        Ok(match of {
            Kind::Grant => {
                let sql = format!(
                    "SELECT {SEEN} FROM roka_permissions.grant g WHERE id = $1 AND ended_at IS NULL FOR UPDATE"
                );
                tx.maybe(&sql, &[&id]).await?.map(Self::Grant)
            }
            Kind::StandIn => {
                let sql = "SELECT * FROM roka_permissions.stand_in WHERE id = $1 AND ended_at IS NULL FOR UPDATE";
                tx.maybe(sql, &[&id]).await?.map(Self::StandIn)
            }
            Kind::Pause => {
                let sql = "SELECT * FROM roka_permissions.pause WHERE id = $1 AND ended_at IS NULL FOR UPDATE";
                tx.maybe(sql, &[&id]).await?.map(Self::Pause)
            }
        })
    }
    fn when(&self) -> (Option<Timestamp>, Option<Timestamp>) {
        match self {
            Self::Grant(one) => (one.begins_at, one.until),
            Self::StandIn(one) => (Some(one.begins_at), Some(one.until)),
            Self::Pause(one) => (None, one.until),
        }
    }
}

impl Task for Moment {
    const NAME: &'static str = "permissions.moment";
    const AGAIN: &'static [Duration] = AGAIN;

    fn key(&self) -> Option<String> {
        let end = if self.begins { "begins" } else { "ends" };
        Some(format!("{}:{end}", self.id))
    }

    async fn run(self, job: Job) -> Result<()> {
        job.finish(|tx| self.reached(tx)).await
    }
}

#[derive(Record)]
struct ToCome {
    of: Kind,
    id: Uuid,
    begins_at: Option<Timestamp>,
    until: Option<Timestamp>,
}

pub(crate) async fn moments(due: roka_core::Due) -> Result<()> {
    let caller = Caller::system("permissions.moments");
    let action = Action::new("permissions.moments");
    let work = |tx: Tx| async move {
        for one in to_come(&tx).await? {
            Moment::wait(&tx, (one.of, one.id), one.begins_at, one.until)?;
        }
        Ok(())
    };
    due.context().transaction(&caller, &action, work).await
}

async fn to_come(db: &Reader) -> Result<Vec<ToCome>> {
    let sql = "SELECT 'grant' AS of, id, begins_at, until FROM roka_permissions.grant WHERE ended_at IS NULL AND (begins_at > $1 OR until > $1)
        UNION ALL SELECT 'stand_in', id, begins_at, until FROM roka_permissions.stand_in WHERE ended_at IS NULL AND until > $1
        UNION ALL SELECT 'pause', id, NULL, until FROM roka_permissions.pause WHERE ended_at IS NULL AND until > $1";
    db.all(sql, &[&db.now()]).await
}
