//! What a new database is filled with to look at: a seed. It does what people would have done, by the interface and as they would, so
//! that nothing is there which the system itself could not have come to: permissions hold, numbers run on, the history says who.
//! Only in development, and never beside what people have written.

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
use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Context, Error, Id, Result};
use roka_tasks::Queue;
use serde_json::{Value, json};

use crate::{
    Environment, Program,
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
    password: String,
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
    /// Somebody new with an account under this name or address.
    pub async fn person(&self, login: &str) -> Result<Seeded> {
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
        roka_accounts::seeded(&self.0.cx, account, &self.0.password).await?;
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

impl Program {
    /// Fills a new database by a seed (`App::seed`) and says the password everybody in it has; nothing where the seed was done
    /// already. Refused in production, and where people have accounts that no seed made: only administrators may be there.
    pub async fn seed(&self, name: &str) -> anyhow::Result<Option<String>> {
        ensure!(
            self.settings.environment != Environment::Production,
            "a seed fills a database with what is not true: never in production"
        );
        let seeds: Vec<_> = self.seeds.iter().filter(|one| one.name == name).collect();
        let Some(seed) = seeds.first() else {
            let all: BTreeSet<_> = self.seeds.iter().map(|seed| seed.name).collect();
            let all: Vec<_> = all.into_iter().collect();
            bail!("there is no seed {name}; there is: {}", all.join(", "));
        };
        self.check_tables().await?;
        let roles = self.permissions.bring_up_to_date(&self.cx.write).await;
        roles.map_err(Error::into_anyhow)?;
        let db = self.cx.write.get().await?;
        let sql = "SELECT done_at IS NOT NULL FROM roka.seed WHERE name = $1";
        if let Some(row) = db.query_opt(sql, &[&name]).await? {
            ensure!(
                row.try_get::<_, bool>(0)?,
                "the seed {name} ended halfway the last time: it begins on a new database"
            );
            return Ok(None);
        }
        let all = roka_permissions::ADMINISTRATOR.name;
        let sql = "SELECT count(*) FROM roka_accounts.account a WHERE NOT EXISTS (SELECT FROM roka.seed) AND NOT EXISTS (SELECT FROM roka_permissions.grant g WHERE g.account_id = a.id AND g.ended_at IS NULL AND g.role = $1 AND g.scope = 'everything')";
        let others: i64 = db.query_one(sql, &[&all]).await?.try_get(0)?;
        ensure!(
            others == 0,
            "{others} accounts are there that no seed made: a seed is for a new database"
        );
        let sql = "SELECT account_id FROM roka_permissions.grant WHERE role = $1 AND scope = 'everything' AND ended_at IS NULL ORDER BY id LIMIT 1";
        let there = db.query_opt(sql, &[&all]).await?;
        db.execute(
            "INSERT INTO roka.seed (name, begun_at) VALUES ($1, now())",
            &[&name],
        )
        .await?;
        drop(db);
        // Nobody can read it off the program: it is of the keys of this deployment, and the same each time.
        let password = self.settings.keys.sign("seed", b"password");
        let password: String = password.chars().rev().take(16).collect();
        let administrator = match there {
            Some(row) => row.try_get(0)?,
            None => self.first_administrator("admin", &password).await?,
        };
        let seeding = Seeding(Arc::new(Inner {
            router: self.server.router()?,
            cx: self.cx.clone(),
            queue: self.queue.clone(),
            rounds: self.rounds.clone(),
            name: seed.name,
            password: password.clone(),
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
        let db = self.cx.write.get().await?;
        roka_accounts::stood_in(&self.cx)
            .await
            .map_err(Error::into_anyhow)?;
        db.execute(
            "UPDATE roka.seed SET done_at = now() WHERE name = $1",
            &[&name],
        )
        .await?;
        Ok(Some(password))
    }
}
