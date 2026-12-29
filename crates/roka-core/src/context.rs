use std::{
    any::{Any, TypeId, type_name},
    collections::{BTreeSet, HashMap},
    ops::Deref,
    sync::Arc,
};

use anyhow::anyhow;
use jiff::Timestamp;
use roka_database::Pool;
use roka_guard::Keys;
use roka_values::Clock;
use tokio::sync::watch;

use futures_util::future::BoxFuture;
use uuid::Uuid;

use crate::{
    Code, Events, Id, Places, Pointer, Reader, Resource, Result, TaskDue, Topic, due::Dues,
};

/// What is told where something was put in to be done in the background, so that nobody waits until he looks by himself.
pub const WOKEN: &str = "roka.woken";

/// What a system has one of, put together before the first request.
pub struct Parts {
    /// What the system is called.
    pub name: &'static str,
    /// Which version of it this is.
    pub version: &'static str,
    /// The database: for what changes something, and for what only looks (in a transaction that only reads).
    pub write: Pool,
    /// A copy that follows it, for reports and exports alone (APP_DATABASE_URL_REPORTS), with how long a report waits for
    /// it before it reads the database itself ([`crate::Reader::for_reports`]).
    pub reports: Option<(Pool, std::time::Duration)>,
    pub clock: Clock,
    /// It is not in production: what is most likely a mistake of who wrote the system is told where it is made, at the cost of looking
    /// for it. In production it goes on as ever, and the worst of them are written into the log.
    pub strict: bool,
    /// Whether it is for trying ([`crate::System`]).
    pub system: crate::System,
    /// Whose calendar days and times of the day are of: APP_TIME_ZONE.
    pub zone: jiff::tz::TimeZone,
    /// Seal and sign.
    pub keys: Arc<Keys>,
    pub places: Arc<Places>,
    pub events: Events,
    pub shared: Shared,
    /// Goes up when there is something to do in the background.
    pub woken: watch::Sender<u64>,
    /// Each time a task was put in, or is to be done at another time.
    pub due: Arc<Dues>,
    /// The kinds of records that something else points to by name: files, shares.
    pub kinds: Arc<Kinds>,
    /// What of what is old was read last out of its blocks.
    pub blocks: crate::Blocks,
}

/// A kind of record, with the question whether somebody sees one of them.
#[derive(Clone, Copy)]
pub struct Kind {
    pub name: &'static str,
    /// The type it is in the code, to tell it from another of the same name.
    pub type_name: &'static str,
    /// Its table: a statement of one's own over it goes by [`crate::Reader::unchecked`].
    pub table: &'static str,
    /// Another look at the rows of another kind ([`Resource::SHOWN_ONLY`]).
    pub shown_only: bool,
    /// Guests have the files of those they see ([`Resource::FOR_GUESTS`]).
    pub for_guests: bool,
    /// Its fields that hold the id of another record.
    pub points: fn() -> &'static [Pointer],
    /// Its fields, as the code names them.
    pub fields: fn() -> Vec<&'static str>,
    /// What the columns of its table have to be.
    pub kept: fn() -> Vec<crate::Kept>,
    pub sees: fn(Reader, Uuid) -> BoxFuture<'static, Result<bool>>,
    /// Which of these he sees, in one statement.
    pub which: fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Vec<Uuid>>>,
    /// Which of these are there and out of his sight.
    pub(crate) unseen: fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Vec<Uuid>>>,
    /// Which of these others see one, in their order ([`Reader::lets_each`]).
    pub seen_by_each: fn(Reader, Uuid, Vec<crate::Caller>) -> BoxFuture<'static, Result<Vec<bool>>>,
    /// Which of these he would have seen as they were, by what the audit kept of them, in one statement: field by field as each was,
    /// its id with them (`{"id": "…", "status": "paid"}`). What is not said is as it is now; of one that is gone it is as if it were
    /// empty, so a rule that needs it says no.
    pub saw: fn(Reader, Vec<serde_json::Value>) -> BoxFuture<'static, Result<Vec<Uuid>>>,
    /// Where it keeps something sealed, for the keys.
    pub sealed: fn() -> Vec<roka_guard::Place>,
    /// The column of its version, where it has one ([`Resource::version`]).
    pub version: Option<&'static str>,
    /// Whom they are about ([`Resource::subject`]), and the fields that are personal data of him (`#[record(personal)]`).
    pub subject: Option<&'static str>,
    pub personal: &'static [&'static str],
    /// How many are his.
    pub owned: fn(Reader, Id<crate::Account>) -> BoxFuture<'static, Result<i64>>,
    /// All that are his, as they are, for him to take away.
    pub export:
        fn(Reader, Id<crate::Account>) -> BoxFuture<'static, Result<Vec<serde_json::Value>>>,
    /// Empties his personal data in those that are his, when he goes.
    pub forget: fn(crate::Tx, Id<crate::Account>) -> BoxFuture<'static, Result<u64>>,
    /// What can be done with one, each with what it is refused with where that does not hold ([`crate::Operation::when`]).
    pub operations: fn() -> Vec<(&'static str, Vec<Code>)>,
    /// Those of them that have to have an address ([`crate::Operation::unaddressed`]).
    pub addressed: fn() -> Vec<&'static str>,
    /// SQL of what the caller may see of it, each column with this before it.
    pub visible: fn(&Reader, &str, &mut crate::Params) -> String,
    /// It has something it is called by where another names it ([`Resource::label`]).
    pub labelled: bool,
    /// SQL of what those of these are called that the caller sees: `(id, label)`.
    pub(crate) labels: fn(&Reader, Vec<Uuid>, &mut crate::Params) -> String,
    /// SQL of what these are called, whoever asks: `(id, label)` ([`Reader::called`]).
    pub(crate) called: fn(Vec<Uuid>, &mut crate::Params) -> String,
    /// SQL of whether he sees the one this column names.
    pub(crate) seen_at: fn(&Reader, &str, &mut crate::Params) -> String,
    /// The columns its rule finds rows by (table, column), of other tables and of its own: each wants an index ([`crate::through`],
    /// [`crate::owned`]).
    pub searched: fn() -> Vec<(&'static str, &'static str)>,
    /// The permissions by which somebody sees one, over it and over others it is seen through, and by which what was done to it:
    /// none where nobody does, whoever he is.
    pub seen_by: fn() -> (BTreeSet<&'static str>, BTreeSet<&'static str>),
    pub history_by: fn() -> Option<(BTreeSet<&'static str>, BTreeSet<&'static str>)>,
    /// What was done to one, for whom its kind lets see it ([`Resource::history`]).
    pub history: fn(Reader, Uuid, crate::PartAsked) -> BoxFuture<'static, Result<crate::History>>,
    /// It keeps who did what was done with one ([`crate::Operation::signed`], [`Resource::apart`]).
    pub(crate) steps: bool,
    /// What he sees of some that lie in the bin, and who may take which back.
    pub(crate) judged: fn(
        Reader,
        Vec<(String, String)>,
        Vec<crate::tx::DeletedAsks>,
    ) -> BoxFuture<'static, Result<Vec<crate::tx::Judged>>>,
    /// What is wrong with how its rule was made ([`crate::Rule::broken`]), or with its operations: the program does not start with it.
    pub broken: fn() -> Option<String>,
}

impl Kind {
    pub fn of<T: Resource>() -> Self {
        const {
            assert!(
                T::WHOLE,
                "a Resource is written as JSON whole: a field that serde skips or writes otherwise would not be saved when it changes"
            );
        }
        Self {
            name: T::NAME,
            type_name: type_name::<T>(),
            table: T::TABLE,
            shown_only: T::SHOWN_ONLY,
            for_guests: T::FOR_GUESTS,
            points: T::points,
            fields: || T::fields().iter().map(|(name, _)| *name).collect(),
            kept: || {
                let mut kept = T::kept();
                for rule in T::fields_seen().iter().filter(|rule| rule.hides()) {
                    let its = kept.iter_mut().filter(|one| one.field == rule.name());
                    its.for_each(|one| one.hidden = true);
                }
                kept
            },
            sees: |db, id| {
                Box::pin(async move { Ok(db.find_maybe(Id::<T>::new(id)).await?.is_some()) })
            },
            which: |db, ids| Box::pin(async move { db.which_visible::<T>(ids).await }),
            unseen: |db, ids| Box::pin(async move { db.which_unseen::<T>(ids).await }),
            seen_by_each: |db, id, callers| {
                Box::pin(async move {
                    let one = Id::<T>::new(id);
                    db.lets_each(&T::visible(), one, &callers).await
                })
            },
            saw: |db, were| Box::pin(async move { db.would_have_seen::<T>(were).await }),
            sealed: || {
                T::SEALED
                    .iter()
                    .map(|(column, marked)| crate::sealed_place(T::TABLE, column, *marked))
                    .collect()
            },
            version: T::version().map(|c| c.name),
            subject: T::subject().map(|c| c.name),
            personal: T::PERSONAL,
            owned: |db, account| Box::pin(async move { db.count_owned::<T>(account).await }),
            export: |db, account| Box::pin(async move { db.export_owned::<T>(account).await }),
            forget: |tx, account| Box::pin(async move { tx.forget_owned::<T>(account).await }),
            operations: || {
                T::operations()
                    .iter()
                    .map(crate::Operation::codes)
                    .collect()
            },
            addressed: || {
                let all = T::operations().into_iter();
                all.filter(|one| !one.unaddressed)
                    .map(|one| one.name())
                    .collect()
            },
            visible: |db, prefix, params| db.rule_at(&T::visible(), prefix, params),
            labelled: T::label().is_some(),
            labels: crate::label::asked::<T>,
            called: crate::label::plainly::<T>,
            seen_at: crate::label::seen_at::<T>,
            searched: || T::visible().wants(),
            seen_by: || T::visible().names(),
            history_by: || T::history().map(|who| who.names()),
            history: |db, id, asked| {
                Box::pin(async move { db.history_of::<T>(Id::new(id), asked).await })
            },
            steps: !T::apart().is_empty() || T::operations().iter().any(|one| one.signed),
            judged: |db, rows, asks| Box::pin(crate::tx::judged::<T>(db, rows, asks)),
            broken: || {
                let visible = T::visible();
                let rule = visible.broken().map(str::to_owned);
                let apart = || {
                    let (column, word) = T::AMONG?;
                    (!visible.held().contains(&column)).then(|| {
                        format!("its table has other kinds too: visible() has to say that its {column} is {word}")
                    })
                };
                rule.or_else(apart)
                    .or_else(crate::operation::wrong::<T>)
                    .or_else(crate::label::wrong::<T>)
            },
        }
    }
}

/// Rows that belong to records of a kind ([`crate::Part`]), as the system knows them without their type.
#[derive(Clone, Copy)]
pub struct PartKind {
    pub table: &'static str,
    /// The kind they belong to.
    pub of: &'static str,
    /// Their fields that hold the id of another record.
    pub points: fn() -> &'static [Pointer],
    /// What the columns of their table have to be.
    pub kept: fn() -> Vec<crate::Kept>,
    /// The column with the id of what they belong to, by which they are always read.
    pub by: &'static str,
    /// The columns that tell one from all others: that of what they belong to, and theirs ([`crate::Part::KEY`]); empty where they
    /// say none.
    pub key: fn() -> Vec<&'static str>,
    /// Their fields that are personal data of whom the record they belong to is about.
    pub personal: &'static [&'static str],
    /// Whether what they belong to says whom it is about ([`Resource::subject`]): their personal fields are of him.
    pub about: bool,
    /// How many there are in the records that are his.
    pub owned: fn(Reader, Id<crate::Account>) -> BoxFuture<'static, Result<i64>>,
    /// What they say of him, for him to take away: of each the record it belongs to and its personal fields.
    pub export:
        fn(Reader, Id<crate::Account>) -> BoxFuture<'static, Result<Vec<serde_json::Value>>>,
    /// Empties his personal data in the parts of the records that are his, when he goes.
    pub forget: fn(crate::Tx, Id<crate::Account>) -> BoxFuture<'static, Result<u64>>,
}

impl PartKind {
    pub fn of<P: crate::Part + serde::Serialize>() -> Self {
        Self {
            table: P::TABLE,
            of: <P::Of as Resource>::NAME,
            points: P::points,
            kept: P::kept,
            by: P::OF,
            key: || match P::KEY {
                [] => Vec::new(),
                ["id"] => vec!["id"],
                key => [&[P::OF], key].concat(),
            },
            personal: P::PERSONAL,
            about: <P::Of as Resource>::subject().is_some(),
            owned: |db, account| Box::pin(async move { db.count_owned_parts::<P>(account).await }),
            export: |db, account| {
                Box::pin(async move { db.export_owned_parts::<P>(account).await })
            },
            forget: |tx, account| {
                Box::pin(async move { tx.forget_owned_parts::<P>(account).await })
            },
        }
    }
}

/// What points to records of any kind by its name and their id, where no foreign key can: it goes when they do, whichever way
/// that is ([`crate::Tx::delete`]).
#[derive(Clone, Copy)]
pub struct Along {
    /// What the statement is called where it is measured.
    pub name: &'static str,
    /// The table, and its columns with the kind and the id of the record.
    pub table: &'static str,
    pub kind: &'static str,
    pub record: &'static str,
    /// What stays while its record is in the bin, and is let go once that is gone for good: the statement, given the kind (`$1`) and the ids
    /// (`$2`, `uuid[]`). None: the rows go into the bin with the record, and come back with it.
    pub lets_go: Option<&'static str>,
}

/// Records of a kind of their own that are nothing without the record of another kind which one of their fields names: the words written
/// under an order. They go when it does, whichever way that is, and with them what goes with them; of each it is in the audit that it is
/// gone, and not what it said. Which kinds go with one, and where they lie, is asked of [`Kinds::with`]: by whoever takes all there is of a record.
#[derive(Clone, Copy)]
pub struct GoesWith {
    pub kind: &'static str,
    pub table: &'static str,
    /// The field that names the record it goes with.
    pub by: &'static str,
    /// The column that says which rows of the table are of this kind, and what it says of them ([`Resource::AMONG`]).
    pub among: Option<(&'static str, &'static str)>,
    /// The kind of that record.
    pub of: &'static str,
    pub(crate) go: fn(crate::Tx, &'static str, Vec<Uuid>) -> BoxFuture<'static, Result<()>>,
}

impl GoesWith {
    pub fn by<T: Resource, V: crate::Points>(column: crate::Column<T, V>) -> Self {
        Self {
            kind: T::NAME,
            table: T::TABLE,
            by: column.name,
            among: T::AMONG,
            of: <V::To as Resource>::NAME,
            go: |tx, by, ids| Box::pin(async move { tx.gone_with::<T>(by, ids).await }),
        }
    }
}

/// What belongs to the one record that names it in a field, and to no other: a file. It becomes that record's when the field is
/// filled in, and nobody's when the field names it no more.
#[derive(Clone, Copy)]
pub struct Belonging {
    /// Its type, as the code calls it.
    pub type_name: &'static str,
    /// Has them come and go, in the transaction in which the records are written.
    pub moves: fn(crate::Tx, Moves) -> BoxFuture<'static, Result<()>>,
}

/// What is named by records of one kind that was not before, and what is not named any more.
pub struct Moves {
    pub kind: &'static str,
    pub comes: Vec<Comes>,
    /// The record that named it, and its id.
    pub goes: Vec<(Uuid, Uuid)>,
}

pub struct Comes {
    /// The record that names it.
    pub to: Uuid,
    pub id: Uuid,
    /// Where it does, and what that field takes.
    pub field: &'static str,
    pub types: Option<&'static [&'static str]>,
}

/// The id of the one is that of the other, by which it is known what it is called ([`Resource::label`]).
#[derive(Clone, Copy, Debug)]
pub struct CalledAs {
    pub one: &'static str,
    pub other: &'static str,
}

/// All kinds of records a system has said can be pointed to, and the tables of rows that belong to them ([`crate::Part`]).
#[derive(Clone, Default)]
pub struct Kinds {
    all: HashMap<&'static str, Kind>,
    parts: Vec<PartKind>,
    along: Vec<Along>,
    with: Vec<GoesWith>,
    warm: Vec<crate::GoesWarm>,
    pub(crate) cold: Vec<crate::GoesCold>,
    pub(crate) pressed: Vec<crate::MayBePressed>,
    /// The tables of which some rows may be old.
    warm_tables: std::sync::OnceLock<std::collections::HashSet<String>>,
    keeps_hot: Vec<&'static str>,
    belongs: Option<Belonging>,
    /// Types whose records are known by name as those of another kind are, each with that one.
    called_as: HashMap<&'static str, &'static str>,
    /// What goes on by itself the moment something holds of a record, in the order it was said.
    pub(crate) whenever: Vec<crate::Watched>,
    /// With what a module refuses what another tells it, whatever is done there.
    heard: Vec<Code>,
}

impl Kinds {
    pub fn add(&mut self, kind: Kind) {
        self.all.insert(kind.name, kind);
    }
    pub fn add_heard(&mut self, codes: impl IntoIterator<Item = Code>) {
        self.heard.extend(codes);
    }
    /// What anything that writes may be refused with beside its own: by what goes on by itself, and by whoever hears of it.
    pub fn refused_beside(&self) -> impl Iterator<Item = &Code> {
        let goes_on = self.whenever.iter().flat_map(|one| one.refuses().iter());
        goes_on.chain(&self.heard)
    }
    pub fn add_part(&mut self, part: PartKind) {
        self.parts.push(part);
    }
    /// Gives what was said of the first before.
    pub fn add_called_as(&mut self, one: CalledAs) -> Option<&'static str> {
        self.called_as.insert(one.one, one.other)
    }
    /// The kind that says what a record of this type is called; none where it is called nothing.
    pub(crate) fn called_as(&self, type_name: &str) -> Option<Kind> {
        let of = self.called_as.get(type_name).copied().unwrap_or(type_name);
        self.of_type(of).filter(|kind| kind.labelled)
    }
    pub fn add_along(&mut self, along: Along) {
        self.along.push(along);
    }
    pub fn add_with(&mut self, it: GoesWith) {
        self.with.push(it);
    }
    pub fn add_warm(&mut self, it: crate::GoesWarm) {
        self.warm.push(it);
    }
    /// SQL of what waits for a record, whatever its kind: for as long as there is a row (`FROM … WHERE record_id = {id}`) it is not
    /// put aside.
    pub fn add_keeps_hot(&mut self, sql: &'static str) {
        self.keeps_hot.push(sql);
    }
    pub(crate) fn keeping_hot(&self) -> impl Iterator<Item = &'static str> {
        self.keeps_hot.iter().copied()
    }
    /// The kinds of which what is old is put aside.
    pub fn warm(&self) -> impl Iterator<Item = &crate::GoesWarm> {
        self.warm.iter()
    }
    pub(crate) fn may_be_old(&self, table: &str) -> bool {
        !self.warm.is_empty()
            && self
                .warm_tables
                .get_or_init(|| self.warm_links().into_iter().map(|one| one.table).collect())
                .contains(table)
    }
    /// The kinds of records that go with one of this kind.
    pub fn with(&self, kind: &str) -> impl Iterator<Item = &GoesWith> {
        self.with.iter().filter(move |one| one.of == kind)
    }
    /// All that go with another.
    pub fn all_with(&self) -> impl Iterator<Item = &GoesWith> {
        self.with.iter()
    }
    /// What is wrong with what goes with what: of a kind there is not, or in a circle.
    pub fn wrong_with(&self) -> Option<String> {
        for one in &self.with {
            if let Some(no) = [one.kind, one.of]
                .into_iter()
                .find(|name| self.get(name).is_none())
            {
                return Some(format!(
                    "{} goes with {}, and {no} is no kind of record known here (Module::resource)",
                    one.kind, one.of
                ));
            }
            let mut way = vec![one.kind];
            let mut next = vec![one.of];
            while let Some(of) = next.pop() {
                if of == one.kind {
                    return Some(format!(
                        "{} goes with itself: {of}, {}",
                        one.kind,
                        way.join(", ")
                    ));
                }
                if !way.contains(&of) {
                    way.push(of);
                    next.extend(self.with.iter().filter(|w| w.kind == of).map(|w| w.of));
                }
            }
        }
        None
    }
    pub fn set_belonging(&mut self, it: Belonging) {
        self.belongs = Some(it);
    }
    /// The fields of a record that name something which is then its own.
    pub(crate) fn owning(
        &self,
        points: &'static [Pointer],
    ) -> impl Iterator<Item = &'static Pointer> {
        let to = self.belongs.map(|it| it.type_name);
        let of_it = move |one: &&Pointer| !one.elsewhere && Some(one.to) == to;
        points.iter().filter(of_it)
    }
    pub(crate) fn belonging(&self) -> Option<Belonging> {
        self.belongs
    }
    /// Fields that say of a file what only a file can be, and hold none.
    pub fn no_files(&self) -> Vec<String> {
        let kinds = self.all.values().map(|kind| (kind.table, kind.points));
        let parts = self.parts.iter().map(|part| (part.table, part.points));
        let to = self.belongs.map(|it| it.type_name);
        let mut all = Vec::new();
        for (table, points) in kinds.chain(parts) {
            let no = points()
                .iter()
                .filter(|p| (p.types.is_some() || p.elsewhere) && Some(p.to) != to);
            all.extend(no.map(|p| format!("{table}.{}", p.field)));
        }
        all.sort();
        all
    }
    /// What goes with a record that goes.
    pub(crate) fn along(&self) -> &[Along] {
        &self.along
    }
    pub fn get(&self, name: &str) -> Option<Kind> {
        self.all.get(name).copied()
    }
    /// The one that is this type in the code.
    pub fn of_type(&self, type_name: &str) -> Option<Kind> {
        self.all().find(|kind| kind.type_name == type_name).copied()
    }
    pub fn all(&self) -> impl Iterator<Item = &Kind> {
        self.all.values()
    }
    /// The tables of rows that belong to records, as they were added.
    pub fn parts(&self) -> impl Iterator<Item = &PartKind> {
        self.parts.iter()
    }
    pub fn is_part(&self, table: &str) -> bool {
        self.parts.iter().any(|p| p.table == table)
    }
    /// Whether a table is read by Roka alone: that of a kind, or of its parts.
    pub(crate) fn has_table(&self, table: &str) -> bool {
        self.is_part(table) || self.all.values().any(|kind| kind.table == table)
    }
}

/// The parts of a running system, held by everything that works in it.
#[derive(Clone)]
pub struct Context(Arc<Whole>);

struct Whole {
    parts: Parts,
    unseen: crate::audit::Unseen,
    proving: crate::proof::Kept,
    order: crate::tx::Order,
}

impl Context {
    pub fn new(parts: Parts) -> Self {
        Self(Arc::new(Whole {
            parts,
            unseen: crate::audit::Unseen::default(),
            proving: crate::proof::Kept::default(),
            order: crate::tx::Order::default(),
        }))
    }
    /// In which order its kinds are locked, as it was met.
    pub(crate) fn order(&self) -> &crate::tx::Order {
        &self.0.order
    }
    pub(crate) fn unseen(&self) -> &crate::audit::Unseen {
        &self.0.unseen
    }
    pub(crate) fn proving(&self) -> &crate::proof::Kept {
        &self.0.proving
    }
    /// The one time the whole system goes by.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }
    /// Something is there to be done in the background: this instance knows at once, the others with what has changed. Only for
    /// what is committed ([`crate::Tx::wakes`]). Within a transaction a NOTIFY would have each wait for the one before it.
    pub fn wake(&self) {
        self.woken.send_modify(|n| *n += 1);
        self.events.tell([Topic::from(WOKEN)]);
    }
    /// The same for a task that is due from this moment on: whoever does them looks at none that was due before it.
    pub fn wake_from(&self, at: Timestamp) {
        let at = at.min(self.now()); // of what is due later it is enough to look again from now on
        self.due.tell(TaskDue::From(at));
        self.events.tell([TaskDue::topic(at)]);
    }
    /// Something the system was given at the start, by its type.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.shared.get()
    }
}
impl Deref for Context {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.0.parts
    }
}

/// One of each type, for who needs it later: a client of another system, a setting.
#[derive(Clone, Default)]
pub struct Shared(HashMap<TypeId, Arc<dyn Any + Send + Sync>>);

impl Shared {
    pub fn add<T: Send + Sync + 'static>(&mut self, it: Arc<T>) {
        self.0.insert(TypeId::of::<T>(), it);
    }
    pub fn get<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let there = self.0.get(&TypeId::of::<T>()).cloned();
        there
            .and_then(|it| it.downcast().ok())
            .ok_or_else(|| anyhow!("the system was not given a {}", type_name::<T>()).into())
    }
}
