use std::sync::Arc;

use axum::Router;
use futures_util::future::BoxFuture;
use roka_core::{
    Access, Caller, Code, Context, Happening, Id, Permission, Place, Question, Reader, Refusal,
    Resource, Result, Role, Round, Rule, Tx, Watched, Whenever, by_himself, may, owned,
};
use roka_tasks::{Deadline, Deadlines, Queue, Task};
use uuid::Uuid;

use crate::{Glance, Lookout, Route};

/// A part of a system, put together in one place: its routes, the roles and places it brings, its tasks. `App::module` takes it.
#[derive(Default)]
pub struct Module(Brought);

/// What a module brings, as whoever puts a system together takes it ([`Module::brings`]).
#[derive(Default)]
pub struct Brought {
    pub name: &'static str,
    pub routes: Vec<Route>,
    pub glances: Vec<Glance>,
    pub routers: Vec<Plain>,
    /// What those routers say of their addresses.
    pub described: Vec<(&'static str, serde_json::Value)>,
    pub permissions: Vec<Permission>,
    pub roles: Vec<Role>,
    /// What it puts into the roles of other modules.
    pub in_roles: Vec<(&'static str, &'static [Permission])>,
    pub places: Vec<(Place, Option<&'static str>)>,
    /// SQL that gives the zone of the place an account belongs to.
    pub zone_by: Option<&'static str>,
    /// What those who are made up are called, and where they belong.
    pub seats_by: Option<&'static str>,
    /// For a kind of place, SQL that gives the zone of one of it.
    pub place_zones: Vec<(Place, &'static str)>,
    pub tasks: Vec<fn(&mut Queue) -> Result<(), String>>,
    pub whenever: Vec<Watched>,
    pub deadlines: Vec<fn(&mut Deadlines, &mut Queue) -> Result<(), String>>,
    pub rounds: Vec<Round>,
    /// Kinds of records that one can be shared of.
    pub shareable: Vec<Shareable>,
    /// Kinds of records that something else points to by name.
    pub kinds: Vec<roka_core::Kind>,
    /// Which kinds go with the records of another.
    pub with: Vec<roka_core::GoesWith>,
    /// What names records of any kind in a table of the module's own, and goes with them.
    pub along: Vec<roka_core::Along>,
    pub called_as: Vec<roka_core::CalledAs>,
    /// The rows that belong to records of a kind.
    pub parts: Vec<roka_core::PartKind>,
    /// Those of them that are read of many records at once.
    pub rows: Vec<crate::Rows>,
    /// What the people who run the system may set while it runs.
    pub settings: Vec<&'static dyn roka_core::AnySetting>,
    /// Of what kinds what is old is put aside.
    pub warm: Vec<roka_core::GoesWarm>,
    /// Of which of them what was put aside is pressed, and what of it may be.
    pub cold: Vec<roka_core::GoesCold>,
    pub pressed: Vec<roka_core::MayBePressed>,
    /// The tables that stay when a system for trying is reset.
    pub keeps: Vec<&'static str>,
    /// What lets somebody change them; none: `settings.manage`.
    pub settings_by: Option<Permission>,
    /// Those that are read for everything at once, though a place could have its own.
    pub not_for_all: Vec<&'static str>,
    /// What it tells other modules and hears of them, and what it asks and answers.
    pub meets: roka_core::Meets,
    /// With what it refuses what it hears.
    pub heard_refuses: Vec<Code>,
    /// What it is told of somebody, beside the records that are his: shown to him before he goes, and given to him to take away.
    pub personal: Vec<Personal>,
    /// What it says of how it stands, for whoever looks after the system.
    pub checks: Vec<(&'static str, Check)>,
    /// What it watches of itself, for the same people to be told.
    pub lookouts: Vec<Lookout>,
    /// The sorts of notices it sends (`orders.shipped`): people choose by them where else they are told.
    pub notices: Vec<&'static str>,
    /// What people are reminded of for as long as it is so.
    pub reminders: Vec<crate::Reminding>,
    /// The names of changes it tells of, beside those of its records.
    pub topics: Vec<&'static str>,
    /// The types of files it has a use for, besides those a system takes anyway.
    pub files: Vec<FileType>,
    /// What it needs of the system it is put into, which only that knows how to read.
    pub of_system: Vec<Box<dyn std::any::Any + Send + Sync>>,
}

/// Who asks at an address a standard gives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Standard {
    /// Programs, and the pages of any site.
    ForPrograms,
    /// A browser, sent there.
    ForBrowsers,
}

/// A plain axum router, with who it is for.
#[derive(Clone)]
pub struct Plain {
    pub access: Access,
    pub router: Router,
    /// The door for assistants: what it answers who is not one of them (`WWW-Authenticate`).
    pub challenge: Option<String>,
    /// Its handlers say over which data the permission is needed.
    pub scoped: bool,
    /// Also for guests.
    pub for_guests: bool,
    /// By who one is himself, also while he sits in the seat of another ([`crate::Route::as_himself`]).
    pub as_himself: bool,
    /// Also while the system may only be looked at ([`crate::Route::always`]).
    pub always: bool,
    /// Also for who has not shown the second factor that is wanted ([`Module::opened_by_browsers`]).
    pub before_second_factor: bool,
    /// Whoever comes shows what it is by itself, to its handlers ([`Module::standard`]).
    pub standard: Option<Standard>,
}

impl Plain {
    fn of(access: Access, router: Router) -> Self {
        Self {
            access,
            router,
            challenge: None,
            scoped: false,
            for_guests: false,
            as_himself: false,
            always: false,
            before_second_factor: false,
            standard: None,
        }
    }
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
    pub may_share: MayShare,
}

/// Refuses where the caller may not give these over the record; and, where the last is given, where he as he is there may not: with
/// no more than what is his for at least as long as what he gives.
pub type MayShare = fn(Tx, Uuid, Vec<Permission>, Option<Caller>) -> BoxFuture<'static, Result<()>>;

/// To share a record that is not one's own.
pub const SHARE: Permission = Permission::new("records.share", "Share a record with somebody");

fn may_share<T: Resource>(
    tx: Tx,
    id: Uuid,
    permissions: Vec<Permission>,
    till_then: Option<Caller>,
) -> BoxFuture<'static, Result<()>> {
    Box::pin(async move {
        let id: Id<T> = id.into();
        let lasts = async |rule: Rule<T>, permission: Permission| -> Result<()> {
            let Some(he) = &till_then else { return Ok(()) };
            let still = tx.lets_each(&rule, id, std::slice::from_ref(he)).await?;
            if still == [true] {
                return Ok(());
            }
            Err(Refusal::not_allowed("longer_than_his", permission.name).into())
        };
        let shares = || by_himself(owned().or(may(SHARE)));
        tx.unchanged(&tx.lock(id, shares()).await?)?;
        lasts(shares(), SHARE).await?;
        let seen = T::visible();
        for permission in permissions {
            let rule = || {
                by_himself(if seen.permissions().contains(&permission) {
                    owned().or(may(permission))
                } else {
                    may(permission)
                })
            };
            tx.unchanged(&tx.lock(id, rule()).await?)?;
            lasts(rule(), permission).await?;
        }
        tx.changed(id);
        Ok(())
    })
}

impl Module {
    /// The name stands before that of each action: `orders` and `cancel` make `orders.cancel`.
    pub fn new(name: &'static str) -> Self {
        Self(Brought {
            name,
            ..Brought::default()
        })
    }

    #[doc(hidden)]
    #[must_use]
    pub fn of_system(mut self, needs: Box<dyn std::any::Any + Send + Sync>) -> Self {
        self.0.of_system.push(needs);
        self
    }
    #[doc(hidden)]
    pub fn takes_of_system(&mut self) -> Vec<Box<dyn std::any::Any + Send + Sync>> {
        std::mem::take(&mut self.0.of_system)
    }

    pub fn brought(&self) -> &Brought {
        &self.0
    }
    /// All of it, for whoever puts the system together.
    pub fn brings(self) -> Brought {
        self.0
    }

    #[must_use]
    pub fn routes(mut self, routes: impl IntoIterator<Item = Route>) -> Self {
        self.0.routes.extend(routes);
        self
    }

    /// A number or a few rows that a page asks for beside others, by a name no other has: `GET /api/glances?names=orders.waiting`.
    #[must_use]
    pub fn glance(mut self, glance: Glance) -> Self {
        self.0.glances.push(glance);
        self
    }

    /// Plain axum, for what no [`Route`] does: a download, a WebSocket, the program of somebody else. Its handlers can take a
    /// [`crate::Visit`] to know who is calling; in the OpenAPI description is what [`Module::describes`] says of it.
    #[must_use]
    pub fn axum(mut self, access: impl Into<Access>, router: Router) -> Self {
        self.0.routers.push(Plain::of(access.into(), router));
        self
    }

    /// The same for guests too ([`crate::Route::for_guests`]): each of its handlers says by itself what of it is for them
    /// ([`roka_core::Caller::guest`]).
    #[must_use]
    pub fn axum_for_guests(mut self, access: impl Into<Access>, router: Router) -> Self {
        self.0.routers.push(Plain {
            for_guests: true,
            ..Plain::of(access.into(), router)
        });
        self
    }

    /// The same, asked by who one is himself also while he sits in the seat of another ([`crate::Route::as_himself`]).
    #[must_use]
    pub fn axum_as_himself(mut self, access: impl Into<Access>, router: Router) -> Self {
        self.0.routers.push(Plain {
            as_himself: true,
            ..Plain::of(access.into(), router)
        });
        self
    }

    /// The same, also for its writes while the system as a whole may only be looked at, for the reason given ([`crate::Route::always`]).
    #[must_use]
    pub fn axum_always(
        mut self,
        access: impl Into<Access>,
        router: Router,
        _why: &'static str,
    ) -> Self {
        self.0.routers.push(Plain {
            always: true,
            ..Plain::of(access.into(), router)
        });
        self
    }

    /// The same for what another system has a person's browser open as a whole page, to have him sign in or out: for all, by who he is
    /// himself, and before he has shown a second factor. Its handlers see to all of that. It is only looked at (GET).
    #[must_use]
    pub fn opened_by_browsers(mut self, router: Router) -> Self {
        self.0.routers.push(Plain {
            as_himself: true,
            always: true,
            before_second_factor: true,
            ..Plain::of(roka_core::PUBLIC, router)
        });
        self
    }

    /// The same for the addresses a standard gives to other systems (tokens for codes, what keys are signed by): each of its handlers
    /// reads by itself what whoever comes shows, in `Authorization` or in the form. Nobody is known there by a session or a cookie, so any
    /// site may ask.
    #[must_use]
    pub fn standard(mut self, router: Router) -> Self {
        self.0.routers.push(Plain {
            always: true,
            standard: Some(Standard::ForPrograms),
            ..Plain::of(roka_core::PUBLIC, router)
        });
        self
    }

    /// The same for a form another system has a person's browser send as a whole page: whoever comes is nobody, and no page may read the
    /// answer.
    #[must_use]
    pub fn sent_by_browsers(mut self, router: Router) -> Self {
        self.0.routers.push(Plain {
            always: true,
            standard: Some(Standard::ForBrowsers),
            ..Plain::of(roka_core::PUBLIC, router)
        });
        self
    }

    /// The same for a permission held in places ([`Permission::in_places`]): each of its handlers says over which data it is
    /// needed, by its [`crate::Visit`] (`require`, a rule with `may`), before it does anything. Behind [`Module::axum`] only who holds
    /// it over everything comes in. An answer for which it was never asked is not given.
    #[must_use]
    pub fn axum_scoped(mut self, permission: Permission, router: Router) -> Self {
        self.0.routers.push(Plain {
            scoped: true,
            ..Plain::of(permission.into(), router)
        });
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
        self.0.routers.push(Plain {
            challenge: Some(challenge),
            ..Plain::of(access.into(), router)
        });
        self
    }

    /// Says in the description of the interface what a plain axum router of this module answers at an address, `"GET /api/files/{id}"`:
    /// an operation as OpenAPI has it, with `operationId`, `description`, `parameters` and `responses`.
    #[must_use]
    pub fn describes(mut self, address: &'static str, operation: serde_json::Value) -> Self {
        self.0.described.push((address, operation));
        self
    }

    /// Permissions that stand at no route and in no role here: else they are known from there.
    #[must_use]
    pub fn permissions(mut self, permissions: &[Permission]) -> Self {
        self.0.permissions.extend(permissions);
        self
    }

    /// A role the system comes with.
    #[must_use]
    pub fn role(mut self, role: Role) -> Self {
        self.0.roles.push(role);
        self
    }

    /// Whoever holds this role, which another module brings, holds these too: for what somebody does here by the post he has there. The
    /// other module does not know of it.
    #[must_use]
    pub fn role_holds(mut self, role: &Role, permissions: &'static [Permission]) -> Self {
        self.0.in_roles.push((role.name, permissions));
        self
    }

    /// It tells this to whoever hears it: `tx.tell(Received { … })`, in the transaction in which it happens.
    #[must_use]
    pub fn tells<H: Happening>(mut self) -> Self {
        self.0.meets.tells::<H>();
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
        self.0.meets.hears(does);
        self
    }

    /// The codes with which it refuses what it hears ([`Module::hears`]). The routes of the module that tells cannot know them: they stand in
    /// the description of the interface among those any route that writes may answer.
    #[must_use]
    pub fn refuses(mut self, codes: &[impl Into<Code> + Clone]) -> Self {
        self.0
            .heard_refuses
            .extend(codes.iter().cloned().map(Into::into));
        self
    }

    /// It asks this of whichever module knows: `db.ask(Ordered { product }).await?`. What no module answers does not start.
    #[must_use]
    pub fn asks<Q: Question>(mut self) -> Self {
        self.0.meets.asks::<Q>();
        self
    }
    /// The same of what it does without where no module of the system answers it: `db.ask_maybe(Ordered { product }).await?` gives none
    /// then, and the program starts.
    #[must_use]
    pub fn asks_maybe<Q: Question>(mut self) -> Self {
        self.0.meets.asks_maybe::<Q>();
        self
    }

    /// The same of what each knows a part of: `db.ask_each(StillOpen { unit }).await?` gives the answer of every module that answers it, in the
    /// order of the modules, and none where no module does. What is asked so is asked so everywhere.
    #[must_use]
    pub fn asks_each<Q: Question>(mut self) -> Self {
        self.0.meets.asks_each::<Q>();
        self
    }

    /// Answers what another module asks, in the transaction it asks in, as whoever is calling: it alone, or its part of it where each is asked.
    #[must_use]
    pub fn answers<Q: Question, F, Fut>(mut self, answers: F) -> Self
    where
        F: Fn(Reader, Arc<Q>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Q::Answer>> + Send + 'static,
    {
        self.0.meets.answers(answers);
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
        self.0.personal.push(Personal {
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
        self.0.personal.push(Personal {
            name,
            about,
            stays: Some(why),
            export: None,
        });
        self
    }

    /// Something the system watches by itself, each minute, by one instance: whoever looks after it is told when it is not as it should
    /// be, once a day at most, and once more when it is well again.
    #[must_use]
    pub fn looks_out(mut self, lookout: Lookout) -> Self {
        self.0.lookouts.push(lookout);
        self
    }

    /// Says how it stands, when the system is checked (`check`).
    #[must_use]
    pub fn check<F, Fut>(mut self, name: &'static str, look: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<String>>> + Send + 'static,
    {
        self.0
            .checks
            .push((name, Arc::new(move |cx| Box::pin(look(cx)))));
        self
    }

    /// The sorts of notices it sends: a notice of a sort no module names is refused, and so is a default way out for it
    /// (`App::notices_by_default`).
    #[must_use]
    pub fn notices(mut self, kinds: &[&'static str]) -> Self {
        self.0.notices.extend_from_slice(kinds);
        self
    }

    /// What people are reminded of for as long as it is so, and they may do something about it: `GET /api/me/reminders`. Its name is a sort of
    /// notice as well, by which each chooses where else he is told.
    #[must_use]
    pub fn reminder<T: Resource>(mut self, one: crate::Reminder<T>) -> Self {
        self.0.reminders.push(one.into());
        self
    }

    /// The names of changes it tells of by itself (`tx.changed("tides")`) and live answers watch (`db.watch("tides")`), beside those of
    /// its records and of places. One of many by such a name: `Topic::of("tides", id)`.
    #[must_use]
    pub fn topics(mut self, names: &[&'static str]) -> Self {
        self.0.topics.extend_from_slice(names);
        self
    }

    /// Types of files people may send because this module has a use for them, each with how one is told to be of it. Where the system
    /// is built without keeping any it says nothing. What a page would run (HTML, SVG, scripts) does not start.
    #[must_use]
    pub fn files(mut self, types: &[FileType]) -> Self {
        self.0.files.extend_from_slice(types);
        self
    }

    /// A kind of place roles can be held in.
    #[must_use]
    pub fn place(mut self, place: Place) -> Self {
        self.0.places.push((place, None));
        self
    }

    /// The same where places are within others; `parents` is SQL that gives each id and the one it is directly within
    /// (`SELECT id, parent_id FROM firm.site`). It reads the tables of records and of their parts alone, each named with its schema:
    /// of any other nobody would hear that one moved. A role held in one is held in all within it, and a setting not set in one is as
    /// in the nearest it is within. Whoever moves one with SQL of his own says so ([`roka_core::Tx::places_moved`]).
    #[must_use]
    pub fn nested_place(mut self, place: Place, parents: &'static str) -> Self {
        self.0.places.push((place, Some(parents)));
        self
    }

    /// By which clock people are told moments who belong to a place that has one (a branch): pages, notices and letters go by it.
    /// `sql` gives the name of its zone for the account `$1`, and nothing for one that belongs to none: he goes by his browser's, else
    /// by the deployment's (`SELECT b.time_zone FROM member m JOIN branch b ON b.id = m.branch_id WHERE m.id = $1`).
    #[must_use]
    pub fn zone_by(mut self, sql: &'static str) -> Self {
        self.0.zone_by = Some(sql);
        self
    }

    /// What those are called in whose seats one may sit in a system for trying, and where they belong. `sql` gives for the accounts `$1`
    /// their `account_id`, `name` and `place`, which may be null (`SELECT p.id AS account_id, p.name, u.name AS place FROM
    /// person p LEFT JOIN unit u ON u.id = p.unit_id WHERE p.id = ANY ($1)`). Whoever is not among them goes by what he signs in with.
    #[must_use]
    pub fn seats_by(mut self, sql: &'static str) -> Self {
        self.0.seats_by = Some(sql);
        self
    }

    /// By which clock the working hours and days of the places of a kind go (`db.calendar(SITE.at(id))`): `sql` gives the name of the
    /// zone of the place `$1`, and nothing for one that has none, which goes by the nearest it is within that has, else by the
    /// deployment's (`SELECT time_zone FROM site WHERE id = $1`).
    #[must_use]
    pub fn place_zone(mut self, place: Place, sql: &'static str) -> Self {
        self.0.place_zones.push((place, sql));
        self
    }

    /// Lets other parts point to records of this kind by its name, and ask whether somebody sees one: files are attached to them.
    #[must_use]
    pub fn resource<T: Resource>(mut self) -> Self {
        self.0.kinds.push(roka_core::Kind::of::<T>());
        self
    }

    /// The id of the one is that of the other, and it is called what that one is ([`Resource::label`]) where a list tells the names of
    /// those its fields name: `.called_as::<Account, Colleague>()`. An account by itself is called nothing.
    #[must_use]
    pub fn called_as<One: 'static, Other: Resource>(mut self) -> Self {
        self.0.called_as.push(roka_core::CalledAs {
            one: std::any::type_name::<One>(),
            other: std::any::type_name::<Other>(),
        });
        self
    }

    /// Records of this kind are nothing without the one of another kind that this field names: `.goes_with(Remark::order_id)`. They go when it
    /// does, by whichever way, with their files and what goes with them in turn. The field needs an index that begins with it.
    #[must_use]
    pub fn goes_with<T: Resource, V: roka_core::Points>(
        mut self,
        field: roka_core::Column<T, V>,
    ) -> Self {
        self.0.with.push(roka_core::GoesWith::by(field));
        self
    }

    /// Rows of a table that is no resource's, which name records of any kind by its name and their id: how far somebody has read under one.
    /// They go into the bin with their record, and come back with it.
    #[must_use]
    pub fn along(mut self, along: roka_core::Along) -> Self {
        self.0.along.push(along);
        self
    }

    /// Rows that belong to records of a resource, and are read as they are seen: `.part::<Line>()`.
    #[must_use]
    pub fn part<P: roka_core::Part + serde::Serialize>(mut self) -> Self {
        self.0.parts.push(roka_core::PartKind::of::<P>());
        self
    }

    /// The same, and whoever sees the record sees all of its rows: they may be asked for with many records at once, called so
    /// (`.part_of_each::<Line>("lines")`). Rows that an address shows to some of those only who see the record are a [`Module::part`].
    #[must_use]
    pub fn part_of_each<P: roka_core::Part + serde::Serialize + roka_core::Schema>(
        mut self,
        name: &'static str,
    ) -> Self {
        self.0.rows.push(crate::Rows::of::<P>(name));
        self.part::<P>()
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
        self.0.shareable.push(Shareable {
            kind: T::NAME,
            may_share: may_share::<T>,
        });
        self.0.permissions.push(SHARE);
        self.0.kinds.push(roka_core::Kind::of::<T>());
        self.0.permissions.extend(T::visible().permissions());
        self
    }

    /// Something the people who run the system may set while it runs: `tx.setting(&MOST, place)` reads it.
    #[must_use]
    pub fn setting(mut self, setting: &'static dyn roka_core::AnySetting) -> Self {
        self.0.permissions.extend(setting.changed_by());
        self.0.settings.push(setting);
        self
    }

    /// The settings of this module are changed by whoever holds this, where he holds it, and no longer by `settings.manage`; but for one that
    /// says by itself who changes it ([`roka_core::Setting::changed_by`]).
    #[must_use]
    pub fn settings_by(mut self, permission: Permission) -> Self {
        self.0.permissions.push(permission);
        self.0.settings_by = Some(permission);
        self
    }

    /// Something done again and again while the system runs, as the system, by one instance at a time.
    #[must_use]
    pub fn round(mut self, round: Round) -> Self {
        self.0.rounds.push(round);
        self
    }

    /// What is old of a kind may be put aside: those that were done with at `moment` more days ago than the setting says, and that the
    /// rule says may go, with their parts and what goes with them. None there: none is. They are found and read as ever and only looked
    /// at. Whether it is done at all, and when, whoever looks after the system says (`warm.on`). The setting is one `for_all`, and a kind
    /// is said once; else the program does not start.
    #[must_use]
    pub fn goes_warm<T: Resource, V: roka_core::Moment + 'static>(
        self,
        moment: roka_core::Column<T, V>,
        days: &'static roka_core::Setting<Option<i64>>,
        may_go: fn() -> roka_core::Rule<T>,
    ) -> Self {
        self.warm(roka_core::GoesWarm::of(moment, days, may_go))
    }
    /// The same of a table that is no record's.
    #[must_use]
    pub fn warm(mut self, it: roka_core::GoesWarm) -> Self {
        self.0.warm.push(it);
        self
    }
    /// What was put aside of a kind may be pressed, once it is older still: found, seen and read as ever, in a fraction of the room.
    /// `usual` is the date by which its records are mostly looked for: those near each other lie together. What of it is pressed is said
    /// table by table ([`Module::may_be_pressed`]); where its own is not, the record stays as it is, and only what is said goes. Whether
    /// it is done at all whoever looks after the system says (`cold.on`).
    #[must_use]
    pub fn goes_cold<T: Resource, V: roka_core::Field>(
        self,
        usual: roka_core::Column<T, V>,
        days: &'static roka_core::Setting<Option<i64>>,
    ) -> Self {
        self.cold(roka_core::GoesCold::of(usual, days))
    }
    /// The same of a table that is no record's.
    #[must_use]
    pub fn cold(mut self, it: roka_core::GoesCold) -> Self {
        self.0.cold.push(it);
        self
    }
    /// These tables, or sequences, are not emptied when a system for trying is reset (`APP_SYSTEM=develop`), and whoever sits there in the
    /// seat of somebody who is made up does not change them: what says who is there and how the system is set, not what was done in it.
    /// All others of the module are. What stays points to nothing that goes; else the program does not start there.
    #[must_use]
    pub fn keeps(mut self, tables: &[&'static str]) -> Self {
        self.0.keeps.extend_from_slice(tables);
        self
    }
    /// The rows of this table may be pressed with the record they are of. `why` says why nobody counts by what is old in it: a sum, a
    /// report, whether there ever was one. A statement of one's own over it does not find what was pressed.
    #[must_use]
    pub fn may_be_pressed(mut self, table: &'static str, why: &'static str) -> Self {
        self.0.pressed.push(roka_core::MayBePressed { table, why });
        self
    }

    /// A kind of work `tx.enqueue` can put in.
    #[must_use]
    pub fn task<T: Task>(mut self) -> Self {
        self.0.tasks.push(Queue::add::<T>);
        self
    }

    /// What goes on by itself the moment something holds of a record, in the transaction that made it so; done in the order the modules
    /// say them.
    #[must_use]
    pub fn whenever<T: Resource>(mut self, one: Whenever<T>) -> Self {
        self.0.whenever.push(one.into());
        self
    }
    /// Something that happens to a record once a time is over: `tx.deadline::<Unpaid>(id).start(…)` sets it.
    #[must_use]
    pub fn deadline<D: Deadline>(mut self) -> Self {
        self.0.deadlines.push(Deadlines::add::<D>);
        self.0.kinds.push(roka_core::Kind::of::<D::Of>());
        self
    }
}
