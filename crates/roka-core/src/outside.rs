//! What goes out of the system and reaches people or costs money: of each such service, whether it is the real one or is simulated.

use std::{collections::BTreeMap, time::Duration};

use anyhow::anyhow;
use jiff::{SignedDuration, Timestamp};
use roka_guard::Keys;
use serde_json::Value as Json;

use crate::{Account, Choice, Context, Id, Reader, Record, Result, System};

pub const OUTSIDE_CHANGED: &str = "roka.outside";
const STAMPED: &str = "outside";
const KEPT: SignedDuration = SignedDuration::from_hours(7 * 24);

tokio::task_local! {
    static TURN: i64;
}

pub async fn as_of<F: Future>(turn: i64, does: F) -> F::Output {
    TURN.scope(turn, does).await
}

pub fn turn() -> Option<i64> {
    TURN.try_with(|turn| *turn).ok()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Choice)]
pub enum Answers {
    #[default]
    Usual,
    Refuses,
    Slow,
    Silent,
    Twice,
}

impl Answers {
    pub async fn delays(self, within: Duration) {
        match self {
            Self::Slow => tokio::time::sleep(within * 4 / 5).await,
            Self::Silent => std::future::pending().await,
            Self::Usual | Self::Refuses | Self::Twice => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum Why {
    NoAddress,
    OnlyInMain,
    NotATestAccount,
    NotSwitched,
    Altered,
    ByDeployment,
    WasByDeployment,
    QueuedBefore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leads {
    Nowhere,
    To(Vec<String>),
    ByEach,
    OnlyInMain,
}

#[derive(Clone, Debug)]
pub struct Service {
    pub name: &'static str,
    pub before_sign_in: bool,
    pub leads: Leads,
    pub known_by: Vec<String>,
}

struct Known {
    service: Service,
    tested: Vec<String>,
    written: bool,
    stamped: Vec<u8>,
}

pub struct Outside {
    system: System,
    all: BTreeMap<&'static str, Known>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Real,
    Simulated { why: Why, answers: Answers },
}

impl Way {
    pub fn answers(self) -> Option<Answers> {
        match self {
            Self::Real => None,
            Self::Simulated { answers, .. } => Some(answers),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stands {
    pub name: &'static str,
    pub before_sign_in: bool,
    pub leads: Leads,
    pub simulated: Option<Why>,
    pub may_switch: bool,
    pub answers: Answers,
    pub changed_by: Option<Id<Account>>,
    pub changed_at: Option<Timestamp>,
    turn: i64,
    only: Option<Vec<String>>,
}

impl Stands {
    pub fn hosts(&self) -> Vec<String> {
        match (&self.leads, &self.only) {
            (Leads::To(hosts), _) | (_, Some(hosts)) => hosts.clone(),
            _ => Vec::new(),
        }
    }

    pub fn way(&self, turn: Option<i64>) -> Way {
        let before = turn.is_some_and(|turn| turn < self.turn);
        let why = self.simulated.or(before.then_some(Why::QueuedBefore));
        why.map_or(Way::Real, |why| Way::Simulated {
            why,
            answers: self.answers,
        })
    }

    pub fn way_to(&self, host: &str, turn: i64) -> Way {
        let way = self.way(Some(turn));
        if way != Way::Real {
            return way;
        }
        let elsewhere = self.only.as_ref().is_some_and(|only| !holds(only, host));
        if !elsewhere {
            return Way::Real;
        }
        Way::Simulated {
            why: Why::NotATestAccount,
            answers: self.answers,
        }
    }
}

fn holds(hosts: &[String], host: &str) -> bool {
    hosts.iter().any(|one| one.eq_ignore_ascii_case(host))
}

#[derive(Record)]
struct Row {
    name: String,
    simulated: bool,
    turn: i64,
    stamp: Option<String>,
    answers: Answers,
    changed_by: Option<Id<Account>>,
    changed_at: Option<Timestamp>,
}

impl Outside {
    pub fn of(
        system: System,
        services: Vec<Service>,
        simulated: &[String],
        tested: &[(String, String)],
    ) -> std::result::Result<Self, String> {
        let mut all = BTreeMap::new();
        for service in services {
            let name = service.name;
            let hosts = tested.iter().filter(|(of, _)| of == name);
            let hosts: Vec<_> = hosts.map(|(_, host)| host.to_ascii_lowercase()).collect();
            let leads = match &service.leads {
                Leads::Nowhere | Leads::OnlyInMain => &[][..],
                Leads::To(hosts) => hosts,
                Leads::ByEach => &hosts,
            };
            let parts = leads.iter().chain(&service.known_by);
            let known = Known {
                stamped: serde_json::to_vec(&parts.collect::<Vec<_>>()).unwrap_or_default(),
                tested: hosts,
                written: simulated.iter().any(|one| one == name),
                service,
            };
            if all.insert(name, known).is_some() {
                return Err(format!("two services outside are called {name}"));
            }
        }
        let there = || all.keys().copied().collect::<Vec<_>>().join(", ");
        for (setting, names) in [
            ("APP_SIMULATED", simulated.iter().collect::<Vec<_>>()),
            (
                "APP_TEST_ACCOUNTS",
                tested.iter().map(|(name, _)| name).collect(),
            ),
        ] {
            if let Some(name) = names.iter().find(|name| !all.contains_key(name.as_str())) {
                return Err(format!(
                    "{setting}: there is no service {name}; there are: {}",
                    there()
                ));
            }
        }
        Ok(Self { system, all })
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.all.keys().copied()
    }

    fn known(&self, name: &str) -> Result<&Known> {
        let known = self.all.get(name);
        Ok(known.ok_or_else(|| anyhow!("{name} is no service outside that was put in"))?)
    }

    fn stands_by(&self, known: &Known, row: Option<&Row>, keys: &Keys) -> Stands {
        let service = &known.service;
        let turned = row.is_some_and(|row| !row.simulated);
        let (simulated, may_switch) = match self.system {
            System::Main if known.written => (Some(Why::ByDeployment), false),
            System::Main if row.is_some_and(|row| row.simulated) => {
                (Some(Why::WasByDeployment), true)
            }
            System::Main => (None, false),
            System::Develop => {
                let tested = match &service.leads {
                    Leads::Nowhere => Err(Why::NoAddress),
                    Leads::OnlyInMain => Err(Why::OnlyInMain),
                    Leads::To(hosts) => {
                        let all = hosts.iter().all(|host| holds(&known.tested, host));
                        all.then_some(()).ok_or(Why::NotATestAccount)
                    }
                    Leads::ByEach if known.tested.is_empty() => Err(Why::NotATestAccount),
                    Leads::ByEach => Ok(()),
                };
                let stamp = row.and_then(|row| row.stamp.as_deref());
                let fits =
                    || stamp.is_some_and(|stamp| keys.signed(STAMPED, &known.stamped, stamp));
                match tested {
                    Err(why) => (Some(why), false),
                    Ok(()) if !turned => (Some(Why::NotSwitched), true),
                    Ok(()) if !fits() => (Some(Why::Altered), true),
                    Ok(()) => (None, true),
                }
            }
        };
        Stands {
            name: service.name,
            before_sign_in: service.before_sign_in,
            leads: service.leads.clone(),
            simulated,
            may_switch,
            answers: row.map(|row| row.answers).unwrap_or_default(),
            changed_by: row.and_then(|row| row.changed_by),
            changed_at: row.and_then(|row| row.changed_at),
            turn: row.map_or(0, |row| row.turn),
            only: (self.system.is_develop() && service.leads == Leads::ByEach)
                .then(|| known.tested.clone()),
        }
    }

    pub async fn all(&self, cx: &Context) -> Result<Vec<Stands>> {
        let names: Vec<_> = self.names().collect();
        Ok(self.stand_by(&rows(cx, &names).await?, &cx.keys))
    }

    pub async fn all_in(&self, db: &Reader) -> Result<Vec<Stands>> {
        let names: Vec<_> = self.names().collect();
        let rows = db.all(ROWS, &[&names]).await?;
        Ok(self.stand_by(&rows, &db.context().keys))
    }

    fn stand_by(&self, rows: &[Row], keys: &Keys) -> Vec<Stands> {
        let each = self.all.values().map(|known| {
            let row = rows.iter().find(|row| row.name == known.service.name);
            self.stands_by(known, row, keys)
        });
        each.collect()
    }

    pub async fn stands(&self, cx: &Context, name: &str) -> Result<Stands> {
        let known = self.known(name)?;
        let rows = rows(cx, &[known.service.name]).await?;
        Ok(self.stands_by(known, rows.first(), &cx.keys))
    }

    pub fn stamp(&self, keys: &Keys, name: &str) -> Result<String> {
        Ok(keys.sign(STAMPED, &self.known(name)?.stamped))
    }

    pub async fn written_down(&self, cx: &Context) -> Result<Vec<&'static str>> {
        let written = self.all.values().filter(|known| known.written);
        let written: Vec<_> = written.map(|known| known.service.name).collect();
        if !written.is_empty() {
            let db = cx.write.get().await?;
            let sql = "INSERT INTO roka.outside AS o (name, simulated, changed_at) SELECT name, true, $2 FROM unnest($1::text[]) AS a (name)
                ON CONFLICT (name) DO UPDATE SET simulated = true, changed_at = excluded.changed_at, changed_by = NULL WHERE NOT o.simulated";
            db.execute(sql, &[&written, &cx.now()]).await?;
        }
        Ok(written)
    }
}

const ROWS: &str = "SELECT name, simulated, turn, stamp, answers, changed_by, changed_at FROM roka.outside WHERE name = ANY ($1)";

async fn rows(cx: &Context, names: &[&str]) -> Result<Vec<Row>> {
    let db = cx.write.get().await?;
    let rows = roka_database::rows(&db, ROWS, &[&names]).await?;
    rows.iter()
        .map(|row| Row::read(row).map_err(Into::into))
        .collect()
}

pub async fn way(cx: &Context, name: &str) -> Result<Way> {
    let outside = cx.shared::<Outside>()?;
    Ok(outside.stands(cx, name).await?.way(turn()))
}

pub async fn sent(
    cx: &Context,
    name: &str,
    goes_to: &str,
    said: &Json,
    answers: Answers,
) -> Result<()> {
    if !cx.system.is_develop() {
        return Ok(());
    }
    let (now, answers) = (cx.now(), answers.to_string());
    let db = cx.write.get().await?;
    let sql = "INSERT INTO roka.outside_sent (id, name, at, goes_to, said, answers) VALUES ($6, $1, $2, $3, $4, $5)";
    let id = roka_values::made(now);
    db.execute(sql, &[&name, &now, &goes_to, said, &answers, &id])
        .await?;
    drop(db);
    crate::clear_out(cx, "roka.outside_sent", "at < $1", &[&(now - KEPT)]).await
}

pub fn in_words(body: &[u8]) -> String {
    const MOST: usize = 16 << 10;
    let words = String::from_utf8_lossy(body);
    let words = words.chars().filter(|letter| *letter != '\0');
    words.take(MOST).collect()
}
