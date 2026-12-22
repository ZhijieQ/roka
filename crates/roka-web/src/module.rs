use std::sync::Arc;

use axum::Router;
use futures_util::future::BoxFuture;
use roka_core::{
    Access, Context, Happening, Id, Permission, Place, Question, Reader, Resource, Result, Role,
    Tx, may, owned,
};
use roka_tasks::{Queue, Task};
use uuid::Uuid;

use crate::Route;

/// A part of a system, put together in one place: its routes, the roles and places it brings, its tasks. `App::module` takes it.
#[derive(Default)]
pub struct Module {
    pub name: &'static str,
    pub routes: Vec<Route>,
    /// Plain axum routers, each with who it is for; the door for assistants with what it answers who is not one of them
    /// (`WWW-Authenticate`).
    pub routers: Vec<(Access, Router, Option<String>)>,
    pub permissions: Vec<Permission>,
    pub roles: Vec<Role>,
    pub places: Vec<(Place, Option<roka_core::Tree>)>,
    /// SQL that gives the zone of the place an account belongs to.
    pub zone_by: Option<&'static str>,
    pub tasks: Vec<fn(&mut Queue) -> Result<(), String>>,
    pub jobs: Vec<Job>,
    /// Kinds of records that one can be shared of.
    pub shareable: Vec<Shareable>,
    /// Kinds of records that something else points to by name.
    pub kinds: Vec<roka_core::Kind>,
    /// The rows that belong to records of a kind.
    pub parts: Vec<roka_core::PartKind>,
    /// What the people who run the system may set while it runs.
    pub settings: Vec<&'static dyn roka_core::AnySetting>,
    /// What it tells other modules and hears of them, and what it asks and answers.
    pub meets: roka_core::Meets,
    /// What it is told of somebody, beside the records that are his: shown to him before he goes, and given to him to take away.
    pub personal: Vec<Personal>,
    /// What it says of how it stands, for whoever looks after the system.
    pub checks: Vec<(&'static str, Check)>,
    /// The sorts of notices it sends (`orders.shipped`): people choose by them where else they are told.
    pub notices: Vec<&'static str>,
    /// The types of files it has a use for, besides those a system takes anyway.
    pub files: Vec<FileType>,
}

/// A type of files, and how one is told to be of it: by what it is, never by its name.
#[derive(Clone, Copy, Debug)]
pub struct FileType {
    /// As browsers and mail call it: `text/csv`.
    pub name: &'static str,
    pub told: Told,
}

/// How a file is told to be of a type.
#[derive(Clone, Copy, Debug)]
pub enum Told {
    /// One of these stands where it says, counted from the beginning. Where it begins as several do, the longest is right.
    Begins(&'static [(usize, &'static [u8])]),
    /// An archive (zip) with this in it: given the name of everything in it. Nothing of it is unpacked.
    Holds(fn(&[&str]) -> bool),
    /// By its first 512 bytes, or all where it is shorter: a text, that begins as it likes. Asked where nothing else says what it is.
    By(fn(&[u8]) -> bool),
}

/// Something the system keeps of somebody, beside the records that are his.
#[derive(Clone)]
pub struct Personal {
    pub name: &'static str,
    /// What it is, in a few words.
    pub about: &'static str,
    /// It stays when he goes, for this reason; none: it goes with him (it hears [`roka_core::Leaves`]).
    pub stays: Option<&'static str>,
    pub export: Option<Export>,
}

/// What of it is his, for him to take away.
pub type Export = Arc<
    dyn Fn(
            roka_core::Reader,
            Id<roka_core::Account>,
        ) -> BoxFuture<'static, Result<serde_json::Value>>
        + Send
        + Sync,
>;

/// What a module says of how it stands: lines beginning `ok   ` or `--   `; an error where it is not as it has to be.
pub type Check = Arc<
    dyn Fn(Context) -> futures_util::future::BoxFuture<'static, Result<Vec<String>>> + Send + Sync,
>;

/// A kind of record that one can be shared of, with the question whether somebody may give these permissions over one.
#[derive(Clone, Copy)]
pub struct Shareable {
    pub kind: &'static str,
    pub may_share: fn(Tx, Uuid, Vec<Permission>) -> BoxFuture<'static, Result<()>>,
}

/// To share a record that is not one's own.
pub const SHARE: Permission = Permission::new("records.share", "Share a record with somebody");

/// Whoever it belongs to gives what lets somebody see it; anybody else needs the permission to share, and gives no more than he
/// holds over it himself.
fn may_share<T: Resource>(
    tx: Tx,
    id: Uuid,
    permissions: Vec<Permission>,
) -> BoxFuture<'static, Result<()>> {
    Box::pin(async move {
        let id: Id<T> = id.into();
        tx.lock(id, owned().or(may(SHARE))).await?;
        let seen = T::visible();
        for permission in permissions {
            let rule = if seen.permissions().contains(&permission) {
                owned().or(may(permission))
            } else {
                may(permission)
            };
            tx.lock(id, rule).await?;
        }
        tx.changed(id);
        Ok(())
    })
}

/// Something that is done again and again while the system runs: by one instance at a time.
#[derive(Clone)]
pub struct Job {
    pub name: &'static str,
    pub when: roka_core::When,
    pub run: Arc<dyn Fn(Context) -> BoxFuture<'static, Result<()>> + Send + Sync>,
}

impl Module {
    /// The name stands before that of each action: `orders` and `cancel` make `orders.cancel`.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn routes(mut self, routes: impl IntoIterator<Item = Route>) -> Self {
        self.routes.extend(routes);
        self
    }

    /// Plain axum, for what no [`Route`] does: a download, a WebSocket, the program of somebody else. Its handlers can take a
    /// [`crate::Visit`] to know who is calling; it is not in the OpenAPI description.
    #[must_use]
    pub fn axum(mut self, access: impl Into<Access>, router: Router) -> Self {
        self.routers.push((access.into(), router, None));
        self
    }

    /// The same, as the door an AI assistant comes in by: the only routes it reaches itself. Who comes without being let in is
    /// told `challenge` (`Bearer resource_metadata="…"`), where he finds how to be.
    #[must_use]
    pub fn assistants_door(
        mut self,
        access: impl Into<Access>,
        router: Router,
        challenge: String,
    ) -> Self {
        self.routers.push((access.into(), router, Some(challenge)));
        self
    }

    /// Permissions that stand at no route and in no role here: else they are known from there.
    #[must_use]
    pub fn permissions(mut self, permissions: &[Permission]) -> Self {
        self.permissions.extend(permissions);
        self
    }

    /// A role the system comes with.
    #[must_use]
    pub fn role(mut self, role: Role) -> Self {
        self.roles.push(role);
        self
    }

    /// It tells this to whoever hears it: `tx.tell(Received { … })`, in the transaction in which it happens.
    #[must_use]
    pub fn tells<H: Happening>(mut self) -> Self {
        self.meets.tells::<H>();
        self
    }

    /// Does its part of something another module tells, in the same transaction, or refuses it: what it knows of somebody goes when
    /// he [`roka_core::Leaves`]. What no module tells does not start.
    #[must_use]
    pub fn hears<H: Happening, F, Fut>(mut self, does: F) -> Self
    where
        F: Fn(Tx, Arc<H>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.meets.hears(does);
        self
    }

    /// It asks this of whichever module knows: `db.ask(Ordered { product }).await?`. What no module answers does not start.
    #[must_use]
    pub fn asks<Q: Question>(mut self) -> Self {
        self.meets.asks::<Q>();
        self
    }

    /// Answers what another module asks, in the transaction it asks in, as whoever is calling: it alone.
    #[must_use]
    pub fn answers<Q: Question, F, Fut>(mut self, answers: F) -> Self
    where
        F: Fn(Reader, Arc<Q>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Q::Answer>> + Send + 'static,
    {
        self.meets.answers(answers);
        self
    }

    /// Something it keeps of somebody that goes with him (it takes it away when it hears [`roka_core::Leaves`]): he is shown that before he
    /// goes, and gets what `export` gives when he asks for all that is known of him.
    #[must_use]
    pub fn personal<F, Fut>(mut self, name: &'static str, about: &'static str, export: F) -> Self
    where
        F: Fn(roka_core::Reader, Id<roka_core::Account>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<serde_json::Value>> + Send + 'static,
    {
        self.personal.push(Personal {
            name,
            about,
            stays: None,
            export: Some(Arc::new(move |db, account| Box::pin(export(db, account)))),
        });
        self
    }

    /// Something it keeps of somebody that stays when he goes, for the reason given (the law has it kept).
    #[must_use]
    pub fn personal_stays(
        mut self,
        name: &'static str,
        about: &'static str,
        why: &'static str,
    ) -> Self {
        self.personal.push(Personal {
            name,
            about,
            stays: Some(why),
            export: None,
        });
        self
    }

    /// Says how it stands, when the system is checked (`check`).
    #[must_use]
    pub fn check<F, Fut>(mut self, name: &'static str, look: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<String>>> + Send + 'static,
    {
        self.checks
            .push((name, Arc::new(move |cx| Box::pin(look(cx)))));
        self
    }

    /// The sorts of notices it sends: a notice of a sort no module names is refused, and so is a default way out for it
    /// (`App::notices_by_default`).
    #[must_use]
    pub fn notices(mut self, kinds: &[&'static str]) -> Self {
        self.notices.extend_from_slice(kinds);
        self
    }

    /// Types of files people may send because this module has a use for them, each with how one is told to be of it. Where the system
    /// is built without keeping any it says nothing. What a page would run (HTML, SVG, scripts) does not start.
    #[must_use]
    pub fn files(mut self, types: &[FileType]) -> Self {
        self.files.extend_from_slice(types);
        self
    }

    /// A kind of place roles can be held in.
    #[must_use]
    pub fn place(mut self, place: Place) -> Self {
        self.places.push((place, None));
        self
    }

    /// The same where places are within others; `parents` is SQL that gives each id and the one it is directly within
    /// (`SELECT id, parent_id FROM sites`). A role held in one is held in all within it, and a setting not set in one is as in
    /// the nearest it is within. Whoever moves one tells [`roka_core::PLACES_CHANGED`].
    #[must_use]
    pub fn nested_place(mut self, place: Place, parents: &'static str) -> Self {
        self.places
            .push((place, Some(roka_core::Tree::new(parents))));
        self
    }

    /// By which clock people are told moments who belong to a place that has one (a branch): pages, notices and letters go by it.
    /// `sql` gives the name of its zone for the account `$1`, and nothing for one that belongs to none: he goes by his browser's, else
    /// by the deployment's (`SELECT b.time_zone FROM member m JOIN branch b ON b.id = m.branch_id WHERE m.id = $1`).
    #[must_use]
    pub fn zone_by(mut self, sql: &'static str) -> Self {
        self.zone_by = Some(sql);
        self
    }

    /// Lets other parts point to records of this kind by its name, and ask whether somebody sees one: files are attached to them.
    #[must_use]
    pub fn resource<T: Resource>(mut self) -> Self {
        self.kinds.push(roka_core::Kind::of::<T>());
        self
    }

    /// Rows that belong to records of a resource, and are read as they are seen: `.part::<Line>()`.
    #[must_use]
    pub fn part<P: roka_core::Part + serde::Serialize>(mut self) -> Self {
        self.parts.push(roka_core::PartKind::of::<P>());
        self
    }

    /// Lets one record of this kind be shared with somebody by itself (`POST /api/shares`).
    #[must_use]
    pub fn shareable<T: Resource>(mut self) -> Self {
        const {
            assert!(
                T::SHAREABLE,
                "its Resource has to say so as well: const SHAREABLE: bool = true"
            )
        }
        self.shareable.push(Shareable {
            kind: T::NAME,
            may_share: may_share::<T>,
        });
        self.kinds.push(roka_core::Kind::of::<T>());
        self.permissions.extend(T::visible().permissions());
        self
    }

    /// Something the people who run the system may set while it runs: `tx.setting(&MOST, place)` reads it.
    #[must_use]
    pub fn setting(mut self, setting: &'static dyn roka_core::AnySetting) -> Self {
        self.settings.push(setting);
        self
    }

    /// Does something by the calendar, as the system, by one instance: `When::Daily(time)` in the time zone of the deployment,
    /// `When::WorkingDays(time)` on the days the firm works.
    #[must_use]
    pub fn at<F, Fut>(mut self, when: roka_core::When, name: &'static str, work: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.jobs.push(Job {
            name,
            when,
            run: Arc::new(move |cx| Box::pin(work(cx))),
        });
        self
    }

    /// Lets records of a kind go once they are old enough: those the rule says may go, whose `column` is further back than the
    /// setting says, in days; none there keeps them for good. Looked at every hour: all that are old enough go, a page of them in
    /// a transaction, each written into the audit. What another record still points to waits for that one.
    #[must_use]
    pub fn keep<T: Resource>(
        mut self,
        column: roka_core::Column<T, jiff::Timestamp>,
        days: &'static roka_core::Setting<Option<i64>>,
        may_go: fn() -> roka_core::Rule<T>,
    ) -> Self {
        let name: &'static str = Box::leak(format!("keep.{}", T::NAME).into_boxed_str());
        self.jobs.push(Job {
            name,
            when: roka_core::When::Every(std::time::Duration::from_hours(1)),
            run: Arc::new(move |cx| Box::pin(roka_core::let_old_go::<T>(cx, column, days, may_go))),
        });
        self
    }

    /// A kind of work `tx.enqueue` can put in.
    #[must_use]
    pub fn task<T: Task>(mut self) -> Self {
        self.tasks.push(Queue::add::<T>);
        self
    }

    /// Does something again and again while the system runs, at most one instance at a time.
    #[must_use]
    pub fn every<F, Fut>(mut self, every: std::time::Duration, name: &'static str, work: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.jobs.push(Job {
            name,
            when: roka_core::When::Every(every),
            run: Arc::new(move |cx| Box::pin(work(cx))),
        });
        self
    }
}
