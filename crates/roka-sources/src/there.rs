use std::{
    ops::Deref,
    sync::{Arc, Mutex, PoisonError},
};

use roka_core::{Refusal, Result};

#[cfg(feature = "mysql")]
use crate::mysql;
use crate::{
    Cell, Rowed, Rows, Values,
    error::Failure,
    kind::Kind,
    made::{self, Answer},
    postgres,
    statement::{Read, Write},
};

pub(crate) enum Held {
    Postgres(postgres::Trip),
    #[cfg(feature = "mysql")]
    Mysql(mysql::Trip),
    Made(made::Trip),
}

pub(crate) struct Inner {
    held: Held,
    kind: Kind,
    source: &'static str,
    spoilt: Mutex<Option<Failure>>,
}

#[derive(Clone)]
pub struct There(Arc<Inner>);

#[derive(Clone)]
pub struct Changes(There);

impl Deref for Changes {
    type Target = There;
    fn deref(&self) -> &There {
        &self.0
    }
}

impl There {
    pub(crate) fn new(held: Held, kind: Kind, source: &'static str) -> Self {
        Self(Arc::new(Inner {
            held,
            kind,
            source,
            spoilt: Mutex::default(),
        }))
    }

    pub fn source(&self) -> &'static str {
        self.0.source
    }

    fn spoilt(&self) -> Option<Failure> {
        let spoilt = self.0.spoilt.lock();
        spoilt.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn done<O>(&self, done: Result<O, Failure>) -> Result<O, Failure> {
        if let Err(failure) = &done {
            let mut spoilt = self.0.spoilt.lock().unwrap_or_else(PoisonError::into_inner);
            spoilt.get_or_insert_with(|| failure.clone());
        }
        done
    }

    async fn asked(&self, sql: &str, with: Values) -> Result<Rows, Failure> {
        let one = |mut all: Vec<Rows>| all.pop().unwrap_or_default();
        match &self.0.held {
            Held::Postgres(trip) => trip.read(vec![(sql.to_owned(), with)]).await.map(one),
            #[cfg(feature = "mysql")]
            Held::Mysql(trip) => trip.read(vec![(sql.to_owned(), with)]).await.map(one),
            Held::Made(trip) => match trip.answer(sql, &with)? {
                Answer::Rows(rows) => Ok(rows),
                Answer::Changed(_) => Err(Failure::Wrong(format!(
                    "simulated, rows are asked for, and a number was given: {sql}"
                ))),
            },
        }
    }

    pub async fn all<T: Rowed>(&self, sql: &str, with: Values) -> Result<Vec<T>> {
        let rows = self.done(self.asked(sql, with).await)?;
        let read = rows.read().map_err(Failure::from);
        Ok(self.done(read)?)
    }

    pub async fn maybe<T: Rowed>(&self, sql: &str, with: Values) -> Result<Option<T>> {
        Ok(self.all(sql, with).await?.into_iter().next())
    }

    pub async fn one<T: Rowed>(&self, sql: &str, with: Values) -> Result<T> {
        let one = self.maybe(sql, with).await?;
        one.ok_or_else(|| Refusal::not_found().into())
    }

    pub(crate) async fn reads(&self, all: &[Read]) -> Result<Vec<Rows>, Failure> {
        let written = |kind| {
            let each = all.iter().map(move |one| one.text(kind));
            each.map(|text| (text.sql, text.with)).collect::<Vec<_>>()
        };
        let done = match &self.0.held {
            Held::Postgres(trip) => trip.read(written(self.0.kind)).await,
            #[cfg(feature = "mysql")]
            Held::Mysql(trip) => trip.read(written(self.0.kind)).await,
            Held::Made(trip) => all.iter().map(|one| trip.read(one)).collect(),
        };
        self.done(done)
    }
}

impl Changes {
    pub(crate) fn new(there: There) -> Self {
        Self(there)
    }

    pub async fn change(&self, sql: &str, with: Values) -> Result<u64> {
        let done = match &self.0.0.held {
            Held::Postgres(trip) => trip.change(sql.to_owned(), with).await,
            #[cfg(feature = "mysql")]
            Held::Mysql(trip) => trip.change(sql, with).await,
            Held::Made(trip) => trip.answer(sql, &with).and_then(|answer| match answer {
                Answer::Changed(n) => Ok(n),
                Answer::Rows(_) => Err(Failure::Wrong(format!(
                    "simulated, something is changed, and rows were given: {sql}"
                ))),
            }),
        };
        Ok(self.done(done)?)
    }

    pub(crate) async fn writes(&self, write: &Write) -> Result<(u64, Option<Cell>), Failure> {
        let text = write.text(self.0.0.kind);
        let is_new = matches!(write, Write::Insert { .. });
        let done = async {
            Ok(match &self.0.0.held {
                Held::Postgres(trip) if is_new => {
                    let made = trip.read(vec![(text.sql, text.with)]).await?;
                    let id = made.into_iter().flat_map(|rows| rows.rows).flatten().next();
                    (1, id)
                }
                Held::Postgres(trip) => (trip.change(text.sql, text.with).await?, None),
                #[cfg(feature = "mysql")]
                Held::Mysql(trip) if is_new => (1, trip.insert(&text.sql, text.with).await?),
                #[cfg(feature = "mysql")]
                Held::Mysql(trip) => (trip.change(&text.sql, text.with).await?, None),
                Held::Made(trip) => trip.write(write)?,
            })
        };
        let done = done.await;
        self.done(done)
    }

    pub(crate) async fn commits(&self) -> Result<(), Failure> {
        if let Some(failure) = self.spoilt() {
            return Err(failure);
        }
        match &self.0.0.held {
            Held::Postgres(trip) => trip.commit().await,
            #[cfg(feature = "mysql")]
            Held::Mysql(trip) => trip.commit().await,
            Held::Made(trip) => {
                trip.commit();
                Ok(())
            }
        }
    }
}
