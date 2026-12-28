use std::{future::Future, marker::PhantomData, sync::Arc};

use futures_util::future::BoxFuture;
use roka_core::{Permission, Place, Reader, Refusal, Result};
use uuid::Uuid;

use crate::{Cell, Field, InCell, statement::Where};

const MOST_BROUGHT: usize = 10_000;

type Finds = Arc<dyn Fn(Reader) -> BoxFuture<'static, Result<Vec<Cell>>> + Send + Sync>;
type FindsIn =
    Arc<dyn Fn(Reader, Vec<Uuid>) -> BoxFuture<'static, Result<Vec<Cell>>> + Send + Sync>;

pub struct Sight<T> {
    does: Does,
    of: PhantomData<fn() -> T>,
}

impl<T> Clone for Sight<T> {
    fn clone(&self) -> Self {
        Self::new(self.does.clone())
    }
}

#[derive(Clone)]
enum Does {
    Everybody,
    His(&'static str, Finds),
    Within(&'static str, Permission, Place, FindsIn),
    Only(&'static str, Cell),
    All(Vec<Does>),
    Any(Vec<Does>),
}

fn cells<V: InCell>(all: impl IntoIterator<Item = V>) -> Vec<Cell> {
    all.into_iter().map(|one| one.cell()).collect()
}

impl<T> Sight<T> {
    fn new(does: Does) -> Self {
        Self {
            does,
            of: PhantomData,
        }
    }

    pub fn everybody() -> Self {
        Self::new(Does::Everybody)
    }

    pub fn his<V, N, F, Fut>(by: Field<T, V>, finds: F) -> Self
    where
        N: InCell,
        F: Fn(Reader) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<N>>> + Send + 'static,
    {
        let finds: Finds = Arc::new(move |db| {
            let found = finds(db);
            Box::pin(async move { found.await.map(cells) })
        });
        Self::new(Does::His(by.column, finds))
    }

    pub fn within<V, N, F, Fut>(
        by: Field<T, V>,
        permission: Permission,
        place: Place,
        finds: F,
    ) -> Self
    where
        N: InCell,
        F: Fn(Reader, Vec<Uuid>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Vec<N>>> + Send + 'static,
    {
        let finds: FindsIn = Arc::new(move |db, places| {
            let found = finds(db, places);
            Box::pin(async move { found.await.map(cells) })
        });
        Self::new(Does::Within(by.column, permission, place, finds))
    }

    pub fn only<V: InCell>(by: Field<T, V>, value: V) -> Self {
        Self::new(Does::Only(by.column, value.cell()))
    }

    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self::new(Does::All(vec![self.does, other.does]))
    }
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self::new(Does::Any(vec![self.does, other.does]))
    }

    pub(crate) async fn worked_out(&self, db: &Reader) -> Result<Where> {
        let wanted = self.does.worked_out(db).await?;
        if wanted.brings() > MOST_BROUGHT {
            return Err(Refusal::new(422, "source_too_wide").into());
        }
        Ok(wanted)
    }
}

impl Does {
    fn worked_out<'a>(&'a self, db: &'a Reader) -> BoxFuture<'a, Result<Where>> {
        Box::pin(async move {
            Ok(match self {
                Self::Everybody => {
                    if let Some(needed) = db.needs() {
                        db.require_everywhere(needed)?;
                    }
                    Where::Always
                }
                Self::His(column, finds) => {
                    if db.caller().is_system() {
                        return Ok(Where::Always);
                    }
                    if let Some(needed) = db.needs().filter(|needed| db.reach(*needed).own) {
                        db.narrowed_by(needed);
                    }
                    Where::OneOf(column, finds(db.clone()).await?)
                }
                Self::Within(column, permission, place, finds) => {
                    let reach = db.narrowed_by(*permission);
                    match reach.places.get(place.name) {
                        _ if reach.everything => Where::Always,
                        None => Where::Never,
                        Some(places) => {
                            Where::OneOf(column, finds(db.clone(), places.clone()).await?)
                        }
                    }
                }
                Self::Only(column, value) => Where::is(column, value.clone()),
                Self::All(all) => Where::All(each(all, db).await?),
                Self::Any(all) => Where::Any(each(all, db).await?),
            })
        })
    }
}

async fn each(all: &[Does], db: &Reader) -> Result<Vec<Where>> {
    let mut found = Vec::with_capacity(all.len());
    for one in all {
        found.push(one.worked_out(db).await?);
    }
    Ok(found)
}
