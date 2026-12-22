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

use crate::{Events, Id, Places, Reader, Resource, Result, Topic};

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
    /// Whose calendar days and times of the day are of: APP_TIME_ZONE.
    pub zone: jiff::tz::TimeZone,
    /// Seal and sign.
    pub keys: Arc<Keys>,
    pub places: Arc<Places>,
    pub events: Events,
    pub shared: Shared,
    /// Goes up when there is something to do in the background.
    pub woken: watch::Sender<u64>,
    /// The kinds of records that something else points to by name: files, shares.
    pub kinds: Arc<Kinds>,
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
    /// Its fields, as the code names them.
    pub fields: fn() -> Vec<&'static str>,
    pub sees: fn(Reader, Uuid) -> BoxFuture<'static, Result<bool>>,
    /// Which of these he sees, in one statement.
    pub which: fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Vec<Uuid>>>,
    /// Whether he would have seen one that is gone, by what the audit kept of it: field by field as it was (`{"status": "paid"}`).
    /// What the audit does not keep is as if it were empty, so a rule that needs it says no.
    pub saw: fn(Reader, serde_json::Value) -> BoxFuture<'static, Result<bool>>,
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
    /// The columns of other tables its rule looks rows up by (table, column): each wants an index ([`crate::through`]).
    pub searched: fn() -> Vec<(&'static str, &'static str)>,
    /// The permissions by which somebody sees one, over it and over others it is seen through, and by which what was done to it:
    /// none where nobody does, whoever he is.
    pub seen_by: fn() -> (BTreeSet<&'static str>, BTreeSet<&'static str>),
    pub history_by: fn() -> Option<(BTreeSet<&'static str>, BTreeSet<&'static str>)>,
    /// What was done to one, for whom its kind lets see it ([`Resource::history`]).
    pub history: fn(Reader, Uuid, Option<Uuid>) -> BoxFuture<'static, Result<crate::History>>,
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
            fields: || T::fields().iter().map(|(name, _)| *name).collect(),
            sees: |db, id| {
                Box::pin(async move { Ok(db.find_maybe(Id::<T>::new(id)).await?.is_some()) })
            },
            which: |db, ids| Box::pin(async move { db.which_visible::<T>(ids).await }),
            saw: |db, was| Box::pin(async move { db.would_have_seen::<T>(was).await }),
            sealed: || {
                T::SEALED
                    .iter()
                    .map(|column| crate::sealed_place(T::TABLE, column))
                    .collect()
            },
            version: T::version().map(|c| c.name),
            subject: T::subject().map(|c| c.name),
            personal: T::PERSONAL,
            owned: |db, account| Box::pin(async move { db.count_owned::<T>(account).await }),
            export: |db, account| Box::pin(async move { db.export_owned::<T>(account).await }),
            forget: |tx, account| Box::pin(async move { tx.forget_owned::<T>(account).await }),
            searched: || T::visible().searched().to_vec(),
            seen_by: || T::visible().names(),
            history_by: || T::history().map(|who| who.names()),
            history: |db, id, after| {
                Box::pin(async move { db.history_of::<T>(Id::new(id), after).await })
            },
            broken: || {
                let rule = T::visible().broken().map(str::to_owned);
                rule.or_else(crate::operation::wrong::<T>)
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
/// that is ([`crate::Tx::delete`], [`crate::let_old_go`]).
#[derive(Clone, Copy)]
pub struct Along {
    /// What the statement is called where it is measured.
    pub name: &'static str,
    /// Given the kind (`$1`) and the ids (`$2`, `uuid[]`), sent with the commit.
    pub sql: &'static str,
}

/// All kinds of records a system has said can be pointed to, and the tables of rows that belong to them ([`crate::Part`]).
#[derive(Clone, Default)]
pub struct Kinds {
    all: HashMap<&'static str, Kind>,
    parts: Vec<PartKind>,
    along: Vec<Along>,
}

impl Kinds {
    pub fn add(&mut self, kind: Kind) {
        self.all.insert(kind.name, kind);
    }
    pub fn add_part(&mut self, part: PartKind) {
        self.parts.push(part);
    }
    pub fn add_along(&mut self, along: Along) {
        self.along.push(along);
    }
    /// What goes with a record that goes.
    pub(crate) fn along(&self) -> &[Along] {
        &self.along
    }
    pub fn get(&self, name: &str) -> Option<Kind> {
        self.all.get(name).copied()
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
pub struct Context(Arc<Parts>);

impl Context {
    pub fn new(parts: Parts) -> Self {
        Self(Arc::new(parts))
    }
    /// The one time the whole system goes by.
    pub fn now(&self) -> Timestamp {
        self.0.clock.now()
    }
    /// Something is there to be done in the background: this instance knows at once, the others with what has changed. Only for
    /// what is committed ([`crate::Tx::wakes`]). Within a transaction a NOTIFY would have each wait for the one before it.
    pub fn wake(&self) {
        self.woken.send_modify(|n| *n += 1);
        self.events.tell([Topic::from(WOKEN)]);
    }
    /// Something the system was given at the start, by its type.
    pub fn shared<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.0.shared.get()
    }
}
impl Deref for Context {
    type Target = Parts;
    fn deref(&self) -> &Parts {
        &self.0
    }
}

/// One of each type, for who needs it later: a client of another system, a setting.
#[derive(Default)]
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
