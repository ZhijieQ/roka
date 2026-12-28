//! What is to happen to a record once a time is over: a request nobody answered goes to somebody else, an order nobody paid is
//! cancelled. The time can stand still, go on and begin anew. Whoever comes to change the record after it is over finds it done:
//! what is due of a record is done before anybody else has it, in the order in which it was due.

use std::{
    collections::{BTreeMap, HashMap},
    marker::PhantomData,
    time::Duration,
};

use anyhow::anyhow;
use futures_util::future::BoxFuture;
use jiff::{SignedDuration, Timestamp, civil::Time};
use roka_core::{
    Action, Caller, Context, Id, Owed, PlaceAt, Reader, Record, Resource, Result, Setting, Tx,
    anyone,
};
use roka_database::Param;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{About, Enqueue, Job, Queue, Task};

/// Something that happens to a record of a kind once a time is over. A record has one of each at the most. The module says
/// `.deadline::<Unpaid>()`.
pub trait Deadline: Send + Sync + 'static {
    type Of: Resource;
    /// `orders.unpaid`: one that waits in the database is found by it, and it stands in the audit by it.
    const NAME: &'static str;
    /// The kinds of other records it changes too, by their names: which ones is said where it is set ([`Timed::also`]), and nobody has
    /// one of those either before it is done.
    const OVER: &'static [&'static str] = &[];
    /// The kinds of which it finds only as it is reached which ones it changes: who is next in a queue, whatever follows by then from
    /// what others did. Nobody is kept from those: until the task has come to it, mostly within a second, whoever has one sees it as it
    /// was. So only where they cannot be said before; where they can, [`Deadline::OVER`].
    const FINDS: &'static [&'static str] = &[];

    /// The time is over. In one transaction, as the system, with the record locked as it is by then: whether there is still
    /// anything to do is seen here. An error is tried again; a refusal is not, and waits for a person.
    fn reached(tx: Tx, it: Self::Of) -> impl Future<Output = Result<()>> + Send;
}

/// How long it is until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    Time(SignedDuration),
    Until(Timestamp),
    /// So much time while work is done, by the calendar of a place or of all ([`roka_core::Calendar::hours_after`]).
    WorkingTime(SignedDuration, Option<PlaceAt>),
    /// The same time of the day so many working days later ([`roka_core::Calendar::days_after`]).
    WorkingDays(u32, Option<PlaceAt>),
    /// As many of them as the setting says when it begins, in that place or for all.
    WorkingDaysSet(&'static Setting<i32>, Option<PlaceAt>),
}

impl Length {
    /// The moment it is over, counted from this one, by the calendar as it is now.
    pub async fn after(self, db: &Reader, since: Timestamp) -> Result<Timestamp> {
        if let Self::Until(at) = self {
            return Ok(at);
        }
        Row::of(db, self, since).await?.ends(db).await
    }
}

/// How a deadline of a record stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remains {
    /// Until this moment.
    Until(Timestamp),
    /// It stands still with so much to go: of working time where it is counted in that.
    Still(SignedDuration),
    /// It stands still, of one counted in working days: so many of them to go, and on the last one until this time of the day.
    StillDays(u32, Time),
}

/// Counted in what, as it is kept.
const TIME: &str = "time";
const WORKING_TIME: &str = "working_time";
const WORKING_DAYS: &str = "working_days";

#[derive(Record)]
struct Row {
    counts: String,
    amount: i64,
    since: Timestamp,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    at: Option<Timestamp>,
    remains: Option<i64>,
    /// Until which time of the day, of one counted in working days that stood still: else that of `since`.
    clock: Option<Time>,
}

/// What is left of one while it stands still.
struct Left {
    remains: i64,
    clock: Option<Time>,
}

fn millis(long: SignedDuration) -> Result<i64> {
    Ok(i64::try_from(long.as_millis())?)
}

impl Row {
    async fn of(db: &Reader, length: Length, now: Timestamp) -> Result<Self> {
        let (counts, amount, place) = match length {
            Length::Time(long) => (TIME, millis(long)?, None),
            Length::Until(at) => (TIME, millis(at.duration_since(now))?, None),
            Length::WorkingTime(long, place) => (WORKING_TIME, millis(long)?, place),
            Length::WorkingDays(n, place) => (WORKING_DAYS, i64::from(n), place),
            Length::WorkingDaysSet(days, place) => {
                let n = db.setting(days, place).await?;
                (WORKING_DAYS, n.max(0).into(), place)
            }
        };
        Ok(Self {
            counts: counts.to_owned(),
            amount,
            since: now,
            place_kind: place.map(|at| at.place.name.to_owned()),
            place_id: place.map(|at| at.id),
            at: None,
            remains: None,
            clock: None,
        })
    }

    fn place(&self, db: &Reader) -> Result<Option<PlaceAt>> {
        let Some((kind, id)) = self.place_kind.as_deref().zip(self.place_id) else {
            return Ok(None);
        };
        let place = db.context().places.named(kind);
        let place = place.ok_or_else(|| anyhow!("{kind} is no kind of place any more"))?;
        Ok(Some(place.at(id)))
    }

    /// The moment it is over, by the calendar as it is now.
    async fn ends(&self, db: &Reader) -> Result<Timestamp> {
        let long = SignedDuration::from_millis(self.amount);
        match self.counts.as_str() {
            WORKING_TIME => {
                let place = self.place(db)?;
                db.working_hours_after(self.since, long, place).await
            }
            WORKING_DAYS => {
                let calendar = db.calendar(self.place(db)?).await?;
                let days = u32::try_from(self.amount)?;
                let end = match self.clock {
                    None => calendar.days_after(self.since, days),
                    Some(clock) => calendar.days_after_until(self.since, days, clock),
                };
                Ok(end.ok_or_else(|| anyhow!("no {days} working days within ten years"))?)
            }
            _ => Ok(self.since + long),
        }
    }

    /// How much of it is left at a moment before its end `at`.
    async fn left(&self, db: &Reader, now: Timestamp, at: Timestamp) -> Result<Left> {
        let long = |long: SignedDuration| -> Result<Left> {
            Ok(Left {
                remains: millis(long)?,
                clock: None,
            })
        };
        if self.counts == TIME {
            return long(at.duration_since(now).max(SignedDuration::ZERO));
        }
        let calendar = db.calendar(self.place(db)?).await?;
        if self.counts == WORKING_TIME {
            return long(calendar.worked_between(now, at));
        }
        // Not as working time: of one that ends in the evening none would be left once work is over.
        Ok(Left {
            remains: calendar.days_between(now, at).into(),
            clock: Some(calendar.there(at).time()),
        })
    }
}

/// The deadline `D` of one record: [`SetDeadline::deadline`].
pub struct Timed<'a, D: Deadline> {
    tx: &'a Tx,
    id: Id<D::Of>,
    also: Vec<About>,
}

/// Setting the deadlines of a record this transaction has locked or made: `tx.deadline::<Unpaid>(order.id).start(…)`.
pub trait SetDeadline {
    fn deadline<D: Deadline>(&self, id: Id<D::Of>) -> Timed<'_, D>;
}

impl SetDeadline for Tx {
    fn deadline<D: Deadline>(&self, id: Id<D::Of>) -> Timed<'_, D> {
        Timed {
            tx: self,
            id,
            also: Vec::new(),
        }
    }
}

impl<D: Deadline> Timed<'_, D> {
    /// Another record it changes once it is reached: nobody has that one either before it is done. Its kind stands in
    /// [`Deadline::OVER`].
    #[must_use]
    pub fn also(mut self, other: About) -> Self {
        self.also.push(other);
        self
    }

    /// Begins from now, anew where it was there: what it was before is void. Gives the moment it is over.
    pub async fn start(self, length: Length) -> Result<Timestamp> {
        self.is_mine()?;
        if let Some(other) = self.also.iter().find(|one| !D::OVER.contains(&one.kind)) {
            let (name, kind) = (D::NAME, other.kind);
            return Err(anyhow!(
                "{name} does not say it is over a {kind}: name it in Deadline::OVER"
            )
            .into());
        }
        let row = Row::of(self.tx, length, self.tx.now()).await?;
        let at = if let Length::Until(at) = length {
            at
        } else {
            row.ends(self.tx).await?
        };
        let over: Vec<Uuid> = self.also.iter().map(|one| one.id).collect();
        let sql = "INSERT INTO roka_tasks.deadline (record_id, name, kind, counts, amount, since, place_kind, place_id, at, over, cause) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (record_id, name) DO UPDATE SET counts = excluded.counts, amount = excluded.amount, since = excluded.since, place_kind = excluded.place_kind, place_id = excluded.place_id, at = excluded.at, remains = NULL, clock = NULL, over = excluded.over, cause = excluded.cause, gave_up = false";
        self.tx
            .execute(
                sql,
                &[
                    &self.id,
                    &D::NAME,
                    &D::Of::NAME,
                    &row.counts,
                    &row.amount,
                    &row.since,
                    &row.place_kind,
                    &row.place_id,
                    &at,
                    &over,
                    &self.tx.action(),
                ],
            )
            .await?;
        self.wakes_at(Some(at)).await?;
        Ok(at)
    }

    /// Has it stand still with what is left of it; one that does already, or that is not there, stays as it is.
    pub async fn pause(self) -> Result<()> {
        let Some(row) = self.row().await? else {
            return Ok(());
        };
        let Some(at) = row.at else {
            return Ok(());
        };
        let Left { remains, clock } = row.left(self.tx, self.tx.now(), at).await?;
        let sql = "UPDATE roka_tasks.deadline SET at = NULL, remains = $3, clock = $4, gave_up = false WHERE record_id = $1 AND name = $2";
        let with: [&(dyn roka_core::__private::ToSql + Sync); 4] =
            [&self.id, &D::NAME, &remains, &clock];
        self.tx.execute(sql, &with).await?;
        self.wakes_at(None).await
    }

    /// Has it go on from now with what was left of it. Gives the moment it is over; none where there is none.
    pub async fn resume(self) -> Result<Option<Timestamp>> {
        let Some(row) = self.row().await? else {
            return Ok(None);
        };
        let Some(left) = row.remains else {
            return Ok(row.at);
        };
        let row = Row {
            amount: left,
            since: self.tx.now(),
            ..row
        };
        self.goes_by(&row).await.map(Some)
    }

    /// Reckons anew when it is over, by the calendar as it is now: it began when it began and is as long as it was. Gives that
    /// moment; none where there is none, or where it stands still.
    pub async fn reckon(self) -> Result<Option<Timestamp>> {
        match self.row().await? {
            Some(row) if row.at.is_some() => self.goes_by(&row).await.map(Some),
            _ => Ok(None),
        }
    }

    /// Takes it away: nothing happens any more.
    pub async fn stop(self) -> Result<()> {
        self.is_mine()?;
        let sql = "DELETE FROM roka_tasks.deadline WHERE record_id = $1 AND name = $2";
        self.tx.execute(sql, &[&self.id, &D::NAME]).await?;
        self.wakes_at(None).await
    }

    async fn goes_by(&self, row: &Row) -> Result<Timestamp> {
        let at = row.ends(self.tx).await?;
        let sql = "UPDATE roka_tasks.deadline SET amount = $3, since = $4, at = $5, remains = NULL, gave_up = false WHERE record_id = $1 AND name = $2";
        self.tx
            .execute(sql, &[&self.id, &D::NAME, &row.amount, &row.since, &at])
            .await?;
        self.wakes_at(Some(at)).await?;
        Ok(at)
    }

    async fn row(&self) -> Result<Option<Row>> {
        self.is_mine()?;
        let sql = "SELECT counts, amount, since, place_kind, place_id, at, remains, clock FROM roka_tasks.deadline WHERE record_id = $1 AND name = $2";
        self.tx.maybe(sql, &[&self.id, &D::NAME]).await
    }

    /// Two who change the same record at once would else each set it by what the record was before the other.
    fn is_mine(&self) -> Result<()> {
        if self.tx.has_locked(self.id) {
            return Ok(());
        }
        let (kind, id, name) = (D::Of::NAME, self.id.uuid(), D::NAME);
        Err(anyhow!("{name} of the {kind} {id}, which this transaction has not locked").into())
    }

    /// The task that sees to it is there for this moment, and for none it had before. One under way finds what is there now.
    async fn wakes_at(&self, at: Option<Timestamp>) -> Result<()> {
        let of = Reach::<D>::new(self.id.uuid());
        let sql = "DELETE FROM roka_tasks.task WHERE name = $1 AND key = $2 AND until IS NULL";
        self.tx.execute(sql, &[&D::NAME, &of.key()]).await?;
        match at {
            Some(at) => self.tx.enqueue_at(of, at),
            None => Ok(()),
        }
    }
}

/// Reading how the deadlines of records stand: `db.deadlines::<Unpaid>(&ids)`.
pub trait ReadDeadlines {
    /// Those of these records that have one.
    fn deadlines<D: Deadline>(
        &self,
        ids: &[Id<D::Of>],
    ) -> impl Future<Output = Result<HashMap<Id<D::Of>, Remains>>> + Send;
}

impl ReadDeadlines for Reader {
    async fn deadlines<D: Deadline>(
        &self,
        ids: &[Id<D::Of>],
    ) -> Result<HashMap<Id<D::Of>, Remains>> {
        #[derive(Record)]
        struct Stands {
            record_id: Uuid,
            at: Option<Timestamp>,
            remains: Option<i64>,
            clock: Option<Time>,
        }
        let sql = "SELECT record_id, at, remains, clock FROM roka_tasks.deadline WHERE record_id = ANY ($1) AND name = $2";
        let all: Vec<Stands> = self.all(sql, &[&ids, &D::NAME]).await?;
        let each = all.into_iter().map(|one| {
            let remains = one.remains.unwrap_or_default();
            let stands = match (one.at, one.clock) {
                (Some(at), _) => Remains::Until(at),
                (None, None) => Remains::Still(SignedDuration::from_millis(remains)),
                (None, Some(clock)) => Remains::StillDays(u32::try_from(remains)?, clock),
            };
            Ok((Id::new(one.record_id), stands))
        });
        each.collect()
    }
}

/// The task that has what a deadline says done, when nobody came for the record before.
#[derive(Serialize, Deserialize)]
#[serde(bound = "")]
struct Reach<D> {
    record: Uuid,
    #[serde(skip)]
    of: PhantomData<fn() -> D>,
}

impl<D> Reach<D> {
    fn new(record: Uuid) -> Self {
        Self {
            record,
            of: PhantomData,
        }
    }
}

impl<D: Deadline> Task for Reach<D> {
    const NAME: &'static str = D::NAME;
    const AGAIN: &'static [Duration] = &[
        Duration::from_secs(10),
        Duration::from_mins(1),
        Duration::from_mins(5),
    ];

    fn key(&self) -> Option<String> {
        Some(self.record.to_string())
    }
    fn about(&self) -> Option<About> {
        let (kind, id) = (D::Of::NAME, self.record);
        Some(About { kind, id })
    }

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let all = job.shared::<Deadlines>()?;
        // What was due of the record before it is done before it.
        for due in due_of(&job.read().await?, D::Of::NAME, &[self.record], D::NAME).await? {
            if due.name == D::NAME && due.record_id == self.record {
                return all.reach(cx, &due).await;
            }
            if let Err(error) = all.reach(cx, &due).await {
                // That one is tried again by itself, and once it is given up it stands before nobody.
                tracing::warn!(%error, name = due.name, "a deadline waits for one before it");
                let soon = cx.now() + SignedDuration::from_secs(10);
                let of = &self;
                return job
                    .finish(|tx| async move { tx.enqueue_at(Self::new(of.record), soon) })
                    .await;
            }
        }
        // Not due yet by the clock of this instance, or by what became of it since: looked at again then.
        let of = &self;
        job.finish(|tx| async move {
            let sql = "SELECT (SELECT at FROM roka_tasks.deadline WHERE record_id = $1 AND name = $2 AND at > $3)";
            let at: Option<Timestamp> = tx
                .scalar(sql, &[&of.record, &D::NAME, &tx.now()])
                .await?;
            at.map_or(Ok(()), |at| tx.enqueue_at(Self::new(of.record), at))
        })
        .await
    }

    async fn gave_up(self, tx: Tx) -> Result<()> {
        let sql = "UPDATE roka_tasks.deadline SET gave_up = true WHERE record_id = $1 AND name = $2 AND at <= $3";
        tx.execute(sql, &[&self.record, &D::NAME, &tx.now()])
            .await?;
        Ok(())
    }
}

/// One that is due.
#[derive(Record)]
struct Due {
    record_id: Uuid,
    name: String,
    cause: String,
}

/// All that is due of the records of which one is over one of these, in its order; of what was given up only `own`. What this
/// program does not know stands before nobody ([`Deadlines::of_no_program`]).
async fn due_of(db: &Reader, kind: &str, ids: &[Uuid], own: &str) -> Result<Vec<Due>> {
    let all = db.shared::<Deadlines>()?;
    let sql = format!(
        "SELECT record_id, name, cause FROM roka_tasks.deadline WHERE at <= $2 AND (NOT gave_up OR name = $3) AND name = ANY ($4) AND record_id IN (SELECT record_id FROM roka_tasks.deadline WHERE at <= $2 AND name = ANY ($4) AND ({})) ORDER BY at, record_id, name",
        all.over(kind)
    );
    db.all(&sql, &[&ids, &db.now(), &own, &all.names()]).await
}

/// All deadlines a system has.
#[derive(Default)]
pub struct Deadlines {
    all: BTreeMap<&'static str, Known>,
}

struct Known {
    of: &'static str,
    over: &'static [&'static str],
    finds: &'static [&'static str],
    reach: fn(Context, Uuid, String) -> BoxFuture<'static, Result<()>>,
}

impl Deadlines {
    /// Adds one, with the task that sees to it.
    pub fn add<D: Deadline>(&mut self, queue: &mut Queue) -> Result<(), String> {
        let known = Known {
            of: D::Of::NAME,
            over: D::OVER,
            finds: D::FINDS,
            reach: |cx, id, cause| Box::pin(reach::<D>(cx, id, cause)),
        };
        self.all.insert(D::NAME, known);
        queue.add::<Reach<D>>()
    }

    /// The kinds of records they say they change besides, each with the deadline that says so.
    pub fn kinds(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        let each = self.all.iter();
        each.flat_map(|(name, known)| {
            let kinds = known.over.iter().chain(known.finds);
            kinds.map(|kind| (*name, *kind))
        })
    }

    fn names(&self) -> Vec<&'static str> {
        self.all.keys().copied().collect()
    }

    /// Those that wait and that this program does not have, and how many of each: of an older one that had them, or of a newer one that
    /// runs beside it. Nothing happens when they are over, and nobody is kept from their records.
    pub async fn of_no_program(&self, cx: &Context) -> Result<Vec<(String, i64)>> {
        let sql = "SELECT name, count(*) FROM roka_tasks.deadline WHERE name <> ALL ($1) GROUP BY name ORDER BY name";
        let rows = cx.write.get().await?.query(sql, &[&self.names()]).await?;
        let each = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        each.collect()
    }

    /// Which rows are over records of a kind, the ids of which are `$1`.
    fn over(&self, kind: &str) -> &'static str {
        // Only where one says it is over others of the kind: that index is another.
        if self.all.values().any(|known| known.over.contains(&kind)) {
            "record_id = ANY ($1) OR (over <> '{}' AND over && $1)"
        } else {
            "record_id = ANY ($1)"
        }
    }

    async fn reach(&self, cx: &Context, due: &Due) -> Result<()> {
        let Some(known) = self.all.get(due.name.as_str()) else {
            // Only those it has are looked for.
            return Err(anyhow!("this program has no deadline {}", due.name).into());
        };
        (known.reach)(cx.clone(), due.record_id, due.cause.clone()).await
    }
}

/// The others it was started over.
#[derive(Record)]
struct Over {
    over: Vec<Uuid>,
}

/// While it is made: what it changes beside its record it says it is over, or whoever has that before the task comes sees it as it no
/// longer is. What it makes nobody had before.
fn says_all<D: Deadline>(tx: &Tx, id: Uuid, over: &[Uuid]) -> Result<()> {
    if !tx.context().strict {
        return Ok(());
    }
    let (name, own) = (D::NAME, (D::Of::NAME, id));
    for (kind, one) in tx.changed_so_far() {
        if (kind, one) == own || over.contains(&one) || D::FINDS.contains(&kind) {
            continue;
        }
        let why = if D::OVER.contains(&kind) {
            format!("changes the {kind} {one} and was started without saying so")
        } else {
            format!("changes a {kind}, which it does not say it is over")
        };
        return Err(anyhow!("the deadline {name} {why}. Where it is known which {kind} it will be: Deadline::OVER names the kind, and .also(About::of(id)) before .start(…) each of them. Where only what it is by then says which: Deadline::FINDS names the kind, and until it is done whoever has one sees it as it was").into());
    }
    Ok(())
}

/// Does what a deadline says, once: the row goes in the same transaction.
async fn reach<D: Deadline>(cx: Context, id: Uuid, cause: String) -> Result<()> {
    let action = Action {
        owed: true,
        ..Action::new(D::NAME)
    };
    let caller = Caller::system(format!("{} after {cause}", D::NAME));
    cx.transaction(&caller, &action, |tx| async move {
        let is_due = async || {
            let sql = "SELECT EXISTS (SELECT FROM roka_tasks.deadline WHERE record_id = $1 AND name = $2 AND at <= $3)";
            tx.scalar::<bool>(sql, &[&id, &D::NAME, &tx.now()]).await
        };
        if !is_due().await? {
            return Ok(());
        }
        let it = match tx.lock(Id::<D::Of>::new(id), anyone()).await {
            // Gone since it was looked, and what was due of it with it.
            Err(error) if error.refusal().is_some_and(|no| no.status == 404) && !is_due().await? => {
                return Ok(());
            }
            locked => locked?,
        };
        let sql = "DELETE FROM roka_tasks.deadline WHERE record_id = $1 AND name = $2 AND at <= $3 RETURNING over";
        // Another did it, or set it anew, while this waited for the record.
        tx.handed_on(&it);
        let over: Option<Over> = tx.maybe(sql, &[&id, &D::NAME, &tx.now()]).await?;
        let Some(Over { over }) = over else {
            return Ok(());
        };
        D::reached(tx.clone(), it).await?;
        says_all::<D>(&tx, id, &over)
    })
    .await
}

/// So many are done before what was looked for is looked for again: the tasks do the rest meanwhile.
const AT_ONCE: usize = 100;

/// What the rest of Roka is told of them ([`roka_core::Owing`]).
pub struct DueFirst(pub std::sync::Arc<Deadlines>);

impl Owed for DueFirst {
    fn is_kept_of(&self, kind: &str) -> bool {
        let of = |known: &Known| known.of == kind || known.over.contains(&kind);
        self.0.all.values().any(of)
    }

    fn is_owed<'a>(
        &'a self,
        db: &'a Reader,
        kind: &'static str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<bool>> {
        let sql = format!(
            "SELECT EXISTS (SELECT FROM roka_tasks.deadline WHERE at <= $2 AND NOT gave_up AND name = ANY ($3) AND ({}))",
            self.0.over(kind)
        );
        let names = self.0.names();
        Box::pin(async move { db.scalar(&sql, &[&ids, &db.now(), &names]).await })
    }

    fn due_of(
        &self,
        kind: &str,
        now: Timestamp,
        ids: Option<Vec<Uuid>>,
    ) -> Option<(String, Vec<Param>)> {
        let all = self.0.all.iter();
        let names = all.filter(|(_, one)| one.of == kind || one.over.contains(&kind));
        let names: Vec<&'static str> = names.map(|(name, _)| *name).collect();
        if names.is_empty() {
            return None;
        }
        let mut with: Vec<Param> = Vec::new();
        let these = match ids {
            None => String::new(),
            Some(ids) => {
                with.push(Box::new(ids));
                format!(" AND ({})", self.0.over(kind))
            }
        };
        let (at, name) = (with.len() + 1, with.len() + 2);
        with.push(Box::new(now));
        with.push(Box::new(names));
        let sql = format!(
            "SELECT record_id FROM roka_tasks.deadline WHERE at <= ${at} AND NOT gave_up AND name = ANY (${name}){these} ORDER BY at LIMIT {AT_ONCE}"
        );
        Some((sql, with))
    }

    fn settle<'a>(
        &'a self,
        cx: &'a Context,
        kind: &'static str,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let looks = Reader::begin(cx, Caller::system("deadlines"), Action::new("deadlines"));
            let all = due_of(&looks.await?, kind, ids, "").await?;
            for due in all {
                self.0.reach(cx, &due).await?;
            }
            Ok(())
        })
    }
}

/// A record for which a deadline runs is not put aside, nor one that is changed when it is over.
pub const KEEPS_HOT: [&str; 2] = [
    "FROM roka_tasks.deadline AS d WHERE d.record_id = {id}",
    "FROM roka_tasks.deadline AS d, unnest(d.over) AS o (id) WHERE o.id = {id}",
];

/// The deadlines of a record go with it.
pub const GO_ALONG: roka_core::Along = roka_core::Along {
    name: "deadlines",
    table: "roka_tasks.deadline",
    kind: "kind",
    record: "record_id",
    lets_go: None,
};
