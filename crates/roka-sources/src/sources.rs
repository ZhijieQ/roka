use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{bail, ensure};
use roka_calls::Side;
use roka_core::{
    Context, Result,
    outside::{self, Answers, Leads, Service},
};
use tokio::time::timeout;

#[cfg(feature = "mysql")]
use crate::mysql;
use crate::{
    Elsewhere, Records, Rows, Source,
    error::{Failure, Unfit},
    kind::Kind,
    made::{self, Answer, Asked, Said, Table},
    postgres,
    source::About,
    statement::{Columns, Read, Select, Where},
    there::{Held, There},
};

pub struct Joined {
    pub(crate) about: About,
    records: Vec<Registered>,
    answers: Option<made::Answers>,
}

struct Registered {
    name: &'static str,
    source: &'static str,
    table: &'static str,
    columns: Columns,
    id: &'static str,
    version: Option<&'static str>,
    fits: fn(&Rows) -> Result<(), Unfit>,
    made_up: Box<dyn Fn() -> Rows + Send + Sync>,
}

impl<W> From<Source<W>> for Joined {
    fn from(source: Source<W>) -> Self {
        Self {
            about: source.about,
            records: Vec::new(),
            answers: None,
        }
    }
}

impl Joined {
    pub fn of<W>(source: Source<W>) -> Self {
        source.into()
    }
    pub fn about(&self) -> About {
        self.about
    }
    #[must_use]
    pub fn records<T: Elsewhere, W: 'static>(
        mut self,
        records: &Records<T, W>,
        made_up: impl Fn() -> Vec<T> + Send + Sync + 'static,
    ) -> Self {
        self.records.push(Registered {
            name: T::NAME,
            source: records.source().name,
            table: T::TABLE,
            columns: T::COLUMNS,
            id: T::ID,
            version: T::VERSION,
            fits: |rows| rows.read::<T>().map(drop),
            made_up: Box::new(move || Rows::given(made_up())),
        });
        self
    }
    #[must_use]
    pub fn answers(
        mut self,
        answers: impl Fn(Asked<'_>) -> Option<Answer> + Send + Sync + 'static,
    ) -> Self {
        self.answers = Some(Arc::new(answers));
        self
    }

    fn fits_together(&self) -> anyhow::Result<()> {
        let of = self.about.name;
        for (nth, one) in self.records.iter().enumerate() {
            ensure!(
                one.source == of,
                "the records {} are of the source {}, and are put in with {of}",
                one.name,
                one.source
            );
            let mut before = self.records.iter().take(nth);
            ensure!(
                before.all(|other| other.table != one.table),
                "two kinds of records of the source {of} are of the table {}",
                one.table
            );
        }
        Ok(())
    }

    fn simulated(&self, is_develop: bool) -> made::Store {
        let each = self.records.iter().map(|one| {
            let rows = match is_develop {
                true => (one.made_up)().rows,
                false => Vec::new(),
            };
            let table = Table {
                columns: one.columns.iter().map(|(_, column)| *column).collect(),
                id: one.id,
                version: one.version,
                rows,
            };
            (one.table, Arc::new(table))
        });
        let About { name, kind, .. } = self.about;
        made::Store::new(name, kind, each.collect(), self.answers.clone())
    }
}

enum Real {
    Postgres(roka_database::Pool),
    #[cfg(feature = "mysql")]
    Mysql(mysql::Pool),
}

struct Opened {
    real: Real,
    url: String,
    hosts: Vec<String>,
    is_encrypted: bool,
}

pub(crate) struct Known {
    pub about: About,
    opened: Option<Opened>,
    side: Side,
    simulated_side: Side,
    simulated: Arc<made::Store>,
    records: Vec<Registered>,
    is_there: AtomicBool,
}

pub struct Sources {
    all: BTreeMap<&'static str, Known>,
}

const MARGIN: Duration = Duration::from_secs(1);

fn open(about: &About, url: &str) -> anyhow::Result<Opened> {
    Ok(match about.kind {
        Kind::Postgres => {
            let opened = postgres::open(about, url)?;
            roka_database::watch(&opened.pool, about.name);
            Opened {
                real: Real::Postgres(opened.pool),
                url: url.to_owned(),
                hosts: opened.hosts,
                is_encrypted: opened.is_encrypted,
            }
        }
        #[cfg(feature = "mysql")]
        Kind::Mysql => {
            let opened = mysql::open(about, url)?;
            let pool = opened.pool.clone();
            roka_database::watch_by(about.name, move || pool.status());
            Opened {
                real: Real::Mysql(opened.pool),
                url: url.to_owned(),
                hosts: vec![opened.host],
                is_encrypted: opened.is_encrypted,
            }
        }
    })
}

impl Sources {
    pub fn open(
        joined: Vec<Joined>,
        address: impl Fn(&'static str) -> Option<String>,
        is_real: impl Fn(&str) -> bool,
        is_develop: bool,
    ) -> anyhow::Result<Self> {
        let mut all = BTreeMap::new();
        for one in joined {
            one.fits_together()?;
            let about = one.about;
            let opened = match address(about.setting) {
                Some(url) => Some(open(&about, &url)?),
                None if is_real(about.name) => {
                    bail!(
                        "{} is not set: the address of the source {}",
                        about.setting,
                        about.name
                    )
                }
                None => None,
            };
            let side = || Side::new(about.name, about.within + MARGIN);
            let known = Known {
                about,
                opened,
                side: side(),
                simulated_side: side(),
                simulated: Arc::new(one.simulated(is_develop)),
                records: one.records,
                is_there: AtomicBool::new(false),
            };
            ensure!(
                all.insert(about.name, known).is_none(),
                "the source {} is put in twice",
                about.name
            );
        }
        Ok(Self { all })
    }

    pub fn services(&self) -> Vec<Service> {
        let each = self.all.values().map(|one| Service {
            name: one.about.name,
            before_sign_in: false,
            leads: match &one.opened {
                Some(opened) => Leads::To(opened.hosts.clone()),
                None => Leads::Nowhere,
            },
            known_by: one.opened.iter().map(|opened| opened.url.clone()).collect(),
        });
        each.collect()
    }

    pub(crate) fn known(&self, name: &str) -> Result<&Known> {
        let known = self.all.get(name);
        Ok(known.ok_or_else(|| anyhow::anyhow!("the source {name} is not put in: App::source"))?)
    }

    fn needed(&self) -> impl Iterator<Item = &Known> {
        self.all.values().filter(|one| one.about.needed)
    }

    pub fn any_needed(&self) -> bool {
        self.needed().next().is_some()
    }

    pub fn needed_are_there(&self) -> bool {
        let mut needed = self.needed();
        needed.all(|one| one.is_there.load(Ordering::Acquire))
    }

    pub async fn watch_needed(&self, cx: &Context) {
        const EACH: Duration = Duration::from_secs(5);
        let mut next = tokio::time::interval(EACH);
        loop {
            next.tick().await;
            let looks = self.needed().map(|one| async {
                let there = one.answers(cx, EACH).await.is_ok();
                one.is_there.store(there, Ordering::Release);
            });
            futures_util::future::join_all(looks).await;
        }
    }

    pub async fn stand(&self, cx: &Context, within: Duration) -> Result<Vec<Standing>> {
        let each = self.all.values().map(|one| one.stands(cx, within));
        let each = futures_util::future::join_all(each).await;
        each.into_iter().collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub name: &'static str,
    pub kind: Kind,
    pub is_simulated: bool,
    pub is_encrypted: bool,
    pub tables: usize,
    pub version: Result<String, String>,
    pub unfit: Vec<Unfitting>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfitting {
    pub table: &'static str,
    pub why: String,
}

impl Known {
    pub(crate) fn side(&self, is_simulated: bool) -> &Side {
        match is_simulated {
            true => &self.simulated_side,
            false => &self.side,
        }
    }

    pub(crate) async fn way(&self, cx: &Context) -> Result<Option<Answers>> {
        Ok(outside::way(cx, self.about.name).await?.answers())
    }

    pub(crate) async fn begin(
        &self,
        simulated: Option<&Said>,
        writes: bool,
    ) -> Result<There, Failure> {
        let About { name, kind, .. } = self.about;
        let held = match (&self.opened, simulated) {
            (_, Some(said)) => Held::Made(made::Trip::begin(&self.simulated, said, writes).await),
            (None, None) => return Err(Failure::Away("it has no address".to_owned())),
            (Some(opened), None) => match &opened.real {
                Real::Postgres(pool) => Held::Postgres(postgres::Trip::begin(pool, writes).await?),
                #[cfg(feature = "mysql")]
                Real::Mysql(pool) => Held::Mysql(mysql::Trip::begin(pool, writes).await?),
            },
        };
        Ok(There::new(held, kind, name))
    }

    async fn version(&self, simulated: Option<Answers>) -> Result<String, Failure> {
        if let Some(answers) = simulated {
            if answers == Answers::Refuses {
                return Err(Failure::Away("simulated: it refuses".to_owned()));
            }
            answers.delays(self.about.within).await;
            return Ok("simulated".to_owned());
        }
        let there = self.begin(None, false).await?;
        let sql = match self.about.kind {
            Kind::Postgres => "SELECT current_setting('server_version')",
            #[cfg(feature = "mysql")]
            Kind::Mysql => "SELECT version()",
        };
        let (version,) = there
            .one::<(String,)>(sql, Vec::new())
            .await
            .map_err(|error| Failure::Away(error.to_string()))?;
        Ok(version)
    }

    async fn fits(&self, one: &Registered) -> Result<(), Failure> {
        let there = self.begin(None, false).await?;
        let mut select = Select::new(one.table, one.columns, Where::Always);
        select.limit = Some(1);
        let rows = there.reads(&[Read::Rows(select)]).await?;
        for rows in rows {
            (one.fits)(&rows)?;
        }
        Ok(())
    }

    async fn answers(&self, cx: &Context, within: Duration) -> Result<String, String> {
        let asked = async {
            let way = self.way(cx).await.map_err(|error| error.to_string())?;
            self.version(way).await.map_err(|error| error.to_string())
        };
        let late = || Err("it does not answer".to_owned());
        timeout(within, asked).await.unwrap_or_else(|_| late())
    }

    async fn stands(&self, cx: &Context, within: Duration) -> Result<Standing> {
        let way = self.way(cx).await?;
        let version = self.answers(cx, within).await;
        let mut unfit = Vec::new();
        if way.is_none() && version.is_ok() {
            let looks = async {
                for one in &self.records {
                    if let Err(Failure::Unfit(why)) = self.fits(one).await {
                        let table = one.table;
                        unfit.push(Unfitting { table, why });
                    }
                }
            };
            if timeout(within, looks).await.is_err() {
                tracing::debug!(
                    source = self.about.name,
                    "not all its tables were looked at"
                );
            }
        }
        Ok(Standing {
            name: self.about.name,
            kind: self.about.kind,
            is_simulated: way.is_some(),
            is_encrypted: self.opened.as_ref().is_some_and(|one| one.is_encrypted),
            tables: self.records.len(),
            version,
            unfit,
        })
    }
}
