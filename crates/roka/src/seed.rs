//! What a system for trying is filled with: a seed. One is done by its people, by the interface and as they would, so that nothing is there
//! which the system itself could not have come to: permissions hold, numbers run on, the history says who. Another is written down record
//! by record and put in as it stands, for data that is in use elsewhere too, and is put in anew when the system is reset. Never into
//! the real system, and never beside records that are there.

use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context as _, anyhow, bail, ensure};
use axum::http::Method;
use futures_util::future::BoxFuture;
use jiff::{SignedDuration, Timestamp, civil::Date};
use roka_core::{
    Account, Action, Caller, Context, Error, Id, PlaceAt, RIGHTS_CHANGED, Result, Role, Scope,
    Topic, Tx,
};
use roka_permissions::{ADMINISTRATOR, Permit as _};
use roka_tasks::Queue;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Program,
    rounds::Rounds,
    visitor::{Asked, Visitor},
};

/// `App::seed`: a name, and what it does.
#[derive(Clone)]
pub(crate) struct Seed {
    pub name: &'static str,
    pub does: Does,
}
type Does = Arc<dyn Fn(Seeding) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// What a seed has at hand: the people it makes, and the clock.
#[derive(Clone)]
pub struct Seeding(Arc<Inner>);
struct Inner {
    cx: Context,
    queue: Arc<Queue>,
    rounds: Arc<Rounds>,
    router: axum::Router,
    name: &'static str,
    /// How many things were asked for so far.
    asked: AtomicU64,
    past: Mutex<Past>,
    kept: Mutex<roka_core::Shared>,
    administrator: Id<Account>,
}

/// How far back the clock was set, from where on what is done by the clock is due.
struct Past {
    first: Timestamp,
    /// The rounds do not know of it yet.
    new: bool,
}

/// One of its people, who does what he does by the interface: refused, the seed ends with what the refusal was.
#[derive(Clone)]
pub struct Seeded {
    of: Seeding,
    account: Id<Account>,
    called: String,
    visitor: Visitor,
}

impl Seeding {
    /// The clock stands at this moment from now on: earlier than now, for what has a past. What is done by the clock is due from
    /// the earliest of them on.
    pub fn at(&self, moment: Timestamp) {
        self.0.cx.clock.set(moment);
        let mut past = self.0.past.lock().unwrap_or_else(PoisonError::into_inner);
        if moment < past.first {
            *past = Past {
                first: moment,
                new: true,
            };
        }
    }
    /// The clock goes on by so long. What comes due by it is done by [`Seeding::work`].
    pub fn later(&self, by: SignedDuration) {
        let clock = &self.0.cx.clock;
        clock.set(clock.now() + by);
    }
    pub fn now(&self) -> Timestamp {
        self.0.cx.now()
    }
    /// Does the rounds and the tasks that are due by the clock, as a running system does.
    pub async fn work(&self) -> Result<()> {
        let Inner {
            cx, queue, rounds, ..
        } = &*self.0;
        let first = {
            let mut past = self.0.past.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut past.new).then_some(past.first)
        };
        if let Some(first) = first {
            rounds.anew(cx, first).await?;
        }
        rounds.work(cx).await?;
        queue.work(cx).await.map(drop)
    }

    /// Keeps something by its type for the seeds of the same name that come after this one: the people and places it made.
    pub fn keep<T: Send + Sync + 'static>(&self, it: T) {
        let mut kept = self.0.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.add(Arc::new(it));
    }
    /// What a seed before this one kept.
    pub fn kept<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let kept = self.0.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.get()
    }

    /// The administrator, who may do all.
    pub fn admin(&self) -> Seeded {
        self.somebody(self.0.administrator, "the administrator")
    }
    /// Somebody who is made up, with an account under this name or address: him who is there already, where an earlier seed made him or
    /// the system was reset.
    pub async fn person(&self, login: &str) -> Result<Seeded> {
        let there = {
            let db = self.0.cx.write.get().await?;
            let sql = "SELECT a.id FROM roka_accounts.account a JOIN roka_accounts.login l ON l.account_id = a.id WHERE l.value = lower($1) AND a.made_up AND a.state = 'active'";
            let row = db.query_opt(sql, &[&login]).await;
            let row = row.map_err(anyhow::Error::from)?;
            row.map(|row| row.try_get(0)).transpose()
        };
        if let Some(account) = there.map_err(anyhow::Error::from)? {
            return Ok(self.somebody(account, login));
        }
        let by = if login.contains('@') {
            "email"
        } else {
            "username"
        };
        let new = json!({"kind": "person", by: login});
        let added = self.admin().post("/api/accounts", new).await?;
        self.who(&added["account"]["id"], login).await
    }
    /// Somebody whose account the seed had made otherwise, by its id: a module that takes people in makes it itself.
    pub async fn who(&self, account: &Value, called: &str) -> Result<Seeded> {
        let account = account.as_str().context("the id of an account")?.parse()?;
        roka_accounts::is_made_up(&self.0.cx, account).await?;
        Ok(self.somebody(account, called))
    }
    fn somebody(&self, account: Id<Account>, called: &str) -> Seeded {
        let [.., a, b, c] = account.uuid().into_bytes();
        let from = IpAddr::V4(Ipv4Addr::new(10, a, b, c));
        Seeded {
            of: self.clone(),
            account,
            called: called.to_owned(),
            visitor: Visitor::new(self.0.router.clone(), from),
        }
    }
    /// Gives somebody a role, over everything or in a place (`Some(("store", &id))`).
    pub async fn grant(
        &self,
        to: &Seeded,
        role: &str,
        place: Option<(&str, &Value)>,
    ) -> Result<()> {
        let scope = if place.is_some() {
            "place"
        } else {
            "everything"
        };
        let (kind, id) = place.unzip();
        let new = json!({"account_id": to.account, "role": role, "scope": scope, "place_kind": kind, "place_id": id});
        self.admin().post("/api/grants", new).await.map(drop)
    }
}

impl Seeded {
    /// His account.
    pub fn account(&self) -> Id<Account> {
        self.account
    }
    pub async fn get(&self, path: &str) -> Result<Value> {
        self.ask(Method::GET, path, None).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.ask(Method::POST, path, Some(body)).await
    }
    pub async fn put(&self, path: &str, body: Value) -> Result<Value> {
        self.ask(Method::PUT, path, Some(body)).await
    }
    pub async fn patch(&self, path: &str, body: Value) -> Result<Value> {
        self.ask(Method::PATCH, path, Some(body)).await
    }
    pub async fn delete(&self, path: &str) -> Result<Value> {
        self.ask(Method::DELETE, path, None).await
    }

    async fn ask(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let seeding = &self.of.0;
        // The clock may have gone on by months: he has come in just now, whenever it is.
        let had = self.visitor.cookie(roka_web::COOKIE);
        let secret = roka_accounts::stand_in(&seeding.cx, self.account, had).await?;
        self.visitor.keep(roka_web::COOKIE, secret);
        let n = seeding.asked.fetch_add(1, Ordering::Relaxed);
        let key = format!("seed:{}:{n}", seeding.name);
        let at = format!("{method} {path} as {}", self.called);
        let body = body.map(|body| ("application/json", body.to_string().into()));
        let asked = Asked {
            key: (method != Method::GET).then_some(&*key),
            method,
            path,
            body,
            live: false,
        };
        let answered = self.visitor.ask(asked).await.context(at.clone())?;
        let said = answered.json();
        if answered.status.is_success() {
            return Ok(said);
        }
        Err(anyhow!("{at}: {} {said}", answered.status).into())
    }
}

/// `App::prepared`: a name, the moment it was written for, and what puts it in.
#[derive(Clone)]
pub(crate) struct Prepared {
    pub name: &'static str,
    pub now: Timestamp,
    pub puts: Puts,
}
type Puts = Arc<dyn Fn(Putting) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// What a seed that is written down has at hand: the transaction all of it goes in by, and the weeks it is moved by.
#[derive(Clone)]
pub struct Putting(Arc<Under>);
struct Under {
    tx: Tx,
    weeks: i64,
    /// Those it made: nobody else who is made up can be sat for.
    people: Mutex<Vec<Id<Account>>>,
    records: AtomicU64,
    kept: Mutex<roka_core::Shared>,
}

const WEEK: i64 = 7 * 24;

impl Putting {
    /// Records are put in by [`Putting::records`]; for the rows of a table that is none, and for what is worked out of them.
    pub fn tx(&self) -> &Tx {
        &self.0.tx
    }
    /// A moment that is written down, in the week this is put in: so many weeks later, at the same day and hour.
    pub fn moment(&self, written: Timestamp) -> Timestamp {
        written + SignedDuration::from_hours(self.0.weeks * WEEK)
    }
    pub fn day(&self, written: Date) -> Result<Date> {
        let moved = written.checked_add(jiff::Span::new().weeks(self.0.weeks));
        Ok(moved.map_err(anyhow::Error::from)?)
    }
    /// Reads what was written down as JSON, its days in the week this is put in: whatever is a day (`2027-03-01`) or a moment
    /// (`2027-03-01T01:30:00Z`) and nothing else goes on by so many weeks, and `{year:2027-03-01}` is the year of that day then: a number
    /// where it stands alone, and in a text the four figures of it.
    pub fn read<T: serde::de::DeserializeOwned>(&self, json: &str) -> Result<T> {
        let mut all: Value = serde_json::from_str(json).map_err(anyhow::Error::from)?;
        moved(&mut all, self.0.weeks)?;
        Ok(serde_json::from_value(all).map_err(anyhow::Error::from)?)
    }
    /// Puts records in as they are given, their numbers with them. Of those in a table that stays when the system is reset
    /// ([`crate::web::Module::keeps`]) one that is there already is again as it was written.
    pub async fn records<T: roka_core::Resource>(&self, all: Vec<T>) -> Result<()> {
        let made = all.len() as u64;
        self.0.records.fetch_add(made, Ordering::Relaxed);
        self.put(all)
            .await
            .map_err(|error| error.doing(|| T::NAME.to_owned()))
    }
    async fn put<T: roka_core::Resource>(&self, all: Vec<T>) -> Result<()> {
        let tx = &self.0.tx;
        let keeps = tx.shared::<crate::reset::Keeps>()?;
        if !keeps.0.contains(&T::TABLE) {
            return tx
                .unchecked("what is made up is put in as it is written")
                .insert_all(&all)
                .await;
        }
        let ids: Vec<Uuid> = all.iter().filter_map(T::id).collect();
        let sql = format!(
            "SELECT ARRAY(SELECT id FROM {} WHERE id = ANY ($1))",
            T::TABLE
        );
        let there: Vec<Uuid> = tx
            .unchecked("which of what is made up is there still")
            .scalar(&sql, &[&ids])
            .await?;
        let locked: Vec<Id<T>> = there.iter().copied().map(Id::new).collect();
        tx.unchecked("what is made up is again as it was written, whoever altered it")
            .lock_all(locked)
            .await?;
        let (mut again, new): (Vec<T>, Vec<T>) = all
            .into_iter()
            .partition(|it| it.id().is_some_and(|id| there.contains(&id)));
        tx.unchecked("what is made up is put in as it is written, where it is gone")
            .insert_all(&new)
            .await?;
        tx.save_all(&mut again).await
    }
    /// Somebody who is made up, under the number he has wherever this data is in use, as he was at the beginning: nobody signs in as him,
    /// and who may try the system sits in his seat. He holds these roles and no others; none may manage the system or let try it.
    pub async fn person(
        &self,
        account: Id<Account>,
        username: &str,
        roles: &[(&Role, Option<PlaceAt>)],
    ) -> Result<()> {
        let tx = &self.0.tx;
        roka_accounts::make_up(tx, account, username).await?;
        for sql in [
            "DELETE FROM roka_permissions.grant WHERE account_id = $1",
            "DELETE FROM roka_permissions.pause WHERE account_id = $1",
        ] {
            tx.execute(sql, &[&account]).await?;
        }
        {
            let mut people = self.0.people.lock().unwrap_or_else(PoisonError::into_inner);
            people.push(account);
        }
        for (role, at) in roles {
            self.grant(account, role, *at).await?;
        }
        Ok(())
    }
    /// Gives one of them ([`Putting::person`]) a role more: that of a module put in after the one that has the people.
    pub async fn grant(
        &self,
        account: Id<Account>,
        role: &Role,
        at: Option<PlaceAt>,
    ) -> Result<()> {
        let made = {
            let people = self.0.people.lock();
            let people = people.unwrap_or_else(PoisonError::into_inner);
            people.contains(&account)
        };
        let above = role.name == ADMINISTRATOR.name
            || role.permissions.iter().any(|one| {
                [crate::seats::TRY_OUT.name, crate::reset::RESET.name].contains(&one.name)
            });
        if !made || above {
            let why = if made {
                "whoever sat in his seat could change who may do what"
            } else {
                "he was not put in by this seed"
            };
            return Err(anyhow!("{account} is to be {}: {why}", role.name).into());
        }
        let scope = at.map_or(Scope::Everything, Scope::from);
        self.0.tx.grant(account, role, scope).await
    }
    /// A sequence of the module goes on after the last number that is written down, and never back.
    pub async fn goes_on(&self, sequence: &str, last: i64) -> Result<()> {
        let sql = "SELECT roka_system.goes_on($1, $2)";
        let done = self.0.tx.execute(sql, &[&sequence, &last]).await;
        done.map(drop)
    }
    /// Keeps something by its type for the parts of the same name that come after this one.
    pub fn keep<T: Send + Sync + 'static>(&self, it: T) {
        let mut kept = self.0.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.add(Arc::new(it));
    }
    pub fn kept<T: Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        let kept = self.0.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.get()
    }
}

fn moved(it: &mut Value, weeks: i64) -> anyhow::Result<()> {
    match it {
        Value::Array(all) => all.iter_mut().try_for_each(|one| moved(one, weeks)),
        Value::Object(all) => all.values_mut().try_for_each(|one| moved(one, weeks)),
        Value::String(text) => {
            if let Some(other) = moved_text(text, weeks)? {
                *it = other;
            }
            Ok(())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

const YEAR: &str = "{year:";

/// The same as the practice front of a project does with it (`moved` of its `written.ts`).
fn moved_text(text: &str, weeks: i64) -> anyhow::Result<Option<Value>> {
    let on = |day: Date| day.checked_add(jiff::Span::new().weeks(weeks));
    let shape = |like: &str| {
        text.len() == like.len()
            && text.bytes().zip(like.bytes()).all(|(is, like)| {
                if like == b'0' {
                    is.is_ascii_digit()
                } else {
                    is == like
                }
            })
    };
    if shape("0000-00-00") {
        return Ok(Some(on(text.parse()?)?.to_string().into()));
    }
    if shape("0000-00-00T00:00:00Z") || shape("0000-00-00T00:00:00.000Z") {
        let moment: Timestamp = text.parse()?;
        let there = moment + SignedDuration::from_hours(weeks * WEEK);
        return Ok(Some(there.to_string().into()));
    }
    if !text.contains(YEAR) {
        return Ok(None);
    }
    let (mut out, mut left, mut alone) = (String::new(), text, None);
    while let Some((before, rest)) = left.split_once(YEAR) {
        let (day, after) = rest
            .split_once('}')
            .with_context(|| format!("{text}: {YEAR} is not closed"))?;
        let year = on(day.parse()?)?.year();
        alone = (before.is_empty() && after.is_empty() && out.is_empty()).then_some(year);
        out += before;
        out += &format!("{year:04}");
        left = after;
    }
    out += left;
    Ok(Some(alone.map_or_else(|| out.into(), Value::from)))
}

/// Puts in all parts of one name, in the order the modules gave them; how many records those are.
async fn put_in(tx: &Tx, name: &str) -> Result<i64> {
    let all = tx.shared::<Vec<Prepared>>()?;
    let parts: Vec<_> = all.iter().filter(|one| one.name == name).collect();
    let Some(first) = parts.first() else {
        return Ok(0);
    };
    let putting = Putting(Arc::new(Under {
        tx: tx.clone(),
        weeks: tx
            .now()
            .duration_since(first.now)
            .as_hours()
            .div_euclid(WEEK),
        people: Mutex::default(),
        records: AtomicU64::new(0),
        kept: Mutex::default(),
    }));
    for part in parts {
        (part.puts)(putting.clone()).await?;
    }
    // Whoever was made up before and is not any more has no seat.
    let people = {
        let people = &putting.0.people;
        people
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    };
    let sql = "UPDATE roka_accounts.account SET state = 'disabled' WHERE made_up AND state = 'active' AND id <> ALL ($1)";
    tx.execute(sql, &[&people]).await?;
    tx.changed(Topic::new(RIGHTS_CHANGED));
    let sql = "INSERT INTO roka.seed (name, begun_at, done_at) VALUES ($1, $2, $2) ON CONFLICT (name) DO UPDATE SET begun_at = excluded.begun_at, done_at = excluded.done_at";
    tx.execute(sql, &[&name, &tx.now()]).await?;
    let made = putting.0.records.load(Ordering::Relaxed);
    Ok(i64::try_from(made).unwrap_or(i64::MAX))
}

/// What is written down and was put in once is put in anew, as the system is reset: how many records. What the people of a seed did is
/// not done again: it is forgotten that it was, and the command does it anew.
pub(crate) async fn put_in_again(tx: &Tx) -> Result<i64> {
    let all = tx.shared::<Vec<Prepared>>()?;
    let written: BTreeSet<_> = all.iter().map(|one| one.name).collect();
    let sql =
        "SELECT ARRAY(SELECT name FROM roka.seed WHERE done_at IS NOT NULL ORDER BY done_at, name)";
    let there: Vec<String> = tx.scalar(sql, &[]).await?;
    tx.execute("DELETE FROM roka.seed", &[]).await?;
    let mut records = 0;
    for name in there.iter().filter(|name| written.contains(name.as_str())) {
        records += put_in(tx, name).await?;
    }
    Ok(records)
}

/// What the command `seed` did.
#[derive(Debug)]
pub struct Filled {
    /// The password of the administrator it made, whose username is `admin`: none where there was one.
    pub administrator: Option<String>,
}

impl Program {
    /// Fills the database of a system for trying by a seed (`App::seed`, `App::prepared`); nothing where that was done already. Refused in
    /// the real system, and where there are records: they go when it is reset. Who has an account and how the system is set may be
    /// there.
    pub async fn seed(&self, name: &str) -> anyhow::Result<Option<Filled>> {
        self.is_for_trying()?;
        let prepared = self.cx.shared::<Vec<Prepared>>();
        let prepared = prepared.map_err(Error::into_anyhow)?;
        let written = prepared.iter().any(|one| one.name == name);
        let seeds: Vec<_> = self.seeds.iter().filter(|one| one.name == name).collect();
        if !written && seeds.is_empty() {
            let all = prepared.iter().map(|one| one.name);
            let all: BTreeSet<_> = all.chain(self.seeds.iter().map(|seed| seed.name)).collect();
            let all: Vec<_> = all.into_iter().collect();
            bail!("there is no seed {name}; there is: {}", all.join(", "));
        }
        self.check_tables().await?;
        let roles = self.permissions.bring_up_to_date(&self.cx.write).await;
        roles.map_err(Error::into_anyhow)?;
        let db = self.cx.write.get().await?;
        let sql = "SELECT done_at IS NOT NULL FROM roka.seed WHERE name = $1";
        if let Some(row) = db.query_opt(sql, &[&name]).await? {
            ensure!(
                row.try_get::<_, bool>(0)?,
                "the seed {name} ended halfway the last time: reset the system, and it begins again"
            );
            return Ok(None);
        }
        let sql = "SELECT account_id FROM roka_permissions.grant WHERE role = $1 AND scope = 'everything' AND ended_at IS NULL ORDER BY id LIMIT 1";
        let there = db.query_opt(sql, &[&ADMINISTRATOR.name]).await?;
        drop(db);
        // Nobody can read it off the program: it is of the keys of this deployment, and the same each time.
        let password = self.settings.keys.sign("seed", b"password");
        let password: String = password.chars().rev().take(16).collect();
        let (caller, action) = (Caller::system("command seed"), Action::new("system.seed"));
        let look = Action::new("system.seed_look");
        let kinds = self
            .cx
            .transaction(&caller, &look, |tx| async move {
                crate::reset::there(&tx).await
            })
            .await
            .map_err(Error::into_anyhow)?;
        ensure!(
            kinds.is_empty(),
            "there are records already: {}; reset the system first, a seed is put in beside nothing",
            kinds.join(", ")
        );
        let (administrator, made) = match there {
            Some(row) => (row.try_get(0)?, None),
            None => (
                self.first_administrator("admin", &password).await?,
                Some(password),
            ),
        };
        if written {
            let put = self.cx.transaction(&caller, &action, |tx| async move {
                let records = put_in(&tx, name).await?;
                tx.note("seed", name);
                tx.note("put_in", records);
                crate::reset::all_is_another(&tx);
                Ok(())
            });
            put.await.map_err(Error::into_anyhow)?;
        } else {
            self.lived(&seeds, administrator).await?;
        }
        Ok(Some(Filled {
            administrator: made,
        }))
    }

    /// Has its people do what they do.
    async fn lived(&self, seeds: &[&Seed], administrator: Id<Account>) -> anyhow::Result<()> {
        let name = seeds.first().map_or("", |seed| seed.name);
        let db = self.cx.write.get().await?;
        let sql = "INSERT INTO roka.seed (name, begun_at) VALUES ($1, now())";
        db.execute(sql, &[&name]).await?;
        drop(db);
        let seeding = Seeding(Arc::new(Inner {
            router: self.server.router()?,
            cx: self.cx.clone(),
            queue: self.queue.clone(),
            rounds: self.rounds.clone(),
            name,
            asked: AtomicU64::new(0),
            past: Mutex::new(Past {
                first: self.cx.now(),
                new: true,
            }),
            kept: Mutex::default(),
            administrator,
        }));
        for seed in seeds {
            let done = (seed.does)(seeding.clone()).await;
            done.map_err(Error::into_anyhow)?;
        }
        seeding.work().await.map_err(Error::into_anyhow)?;
        let stood_in = roka_accounts::stood_in(&self.cx).await;
        stood_in.map_err(Error::into_anyhow)?;
        let db = self.cx.write.get().await?;
        let sql = "UPDATE roka.seed SET done_at = now() WHERE name = $1";
        db.execute(sql, &[&name]).await?;
        Ok(())
    }
}
