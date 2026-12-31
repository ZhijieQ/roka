use futures_util::{FutureExt, future::BoxFuture};
use std::collections::HashSet;

use roka_database::{Ask, Batch, Got};
use tokio_postgres::Row;
use uuid::Uuid;

use super::{Asking, locked};
use crate::{
    Reader, Result, Tx,
    owing::{First, Owing},
};

#[derive(Default)]
pub(super) struct Due {
    /// Something is to be done first of a record it came for: nothing of this transaction is kept, and it is done again after that.
    pub first: Option<First>,
    none_of: HashSet<&'static str>,
}

impl Tx {
    pub(crate) fn first(&self) -> Option<First> {
        locked(&self.reader.0.due).first.clone()
    }
    pub(crate) fn finds_as_they_are(&self, kinds: &[&'static str]) {
        locked(&self.reader.0.due).none_of.extend(kinds);
    }
}

impl Reader {
    pub(super) fn rows_due<'a>(
        &'a self,
        kinds: &'a [&'static str],
        ids: Option<Vec<Uuid>>,
        sql: &'a str,
        with: Asking<'a>,
    ) -> BoxFuture<'a, Result<Vec<Row>>> {
        let does = async move {
            let mut asks = Batch::default();
            let mut asked = Vec::new();
            if self.0.after.is_some()
                && !self.0.action.owed
                && let Ok(owing) = self.shared::<Owing>()
            {
                let due = locked(&self.0.due);
                for kind in kinds {
                    if !due.none_of.contains(kind)
                        && let Some((sql, with)) = owing.0.due_of(kind, self.now(), ids.clone())
                    {
                        asks.read("what is due", sql, with);
                        asked.push(*kind);
                    }
                }
            }
            if asked.is_empty() {
                let kind = kinds.first().filter(|_| kinds.len() == 1);
                let kind = kind.and_then(|name| self.context().kinds.get(name));
                return match (kind, &ids) {
                    (Some(kind), Some(ids)) => self.rows_about(kind.table, ids, sql, with).await,
                    _ => self.rows(sql, with).await,
                };
            }
            let ask = Ask {
                sql,
                with,
                rows: true,
            };
            let mut got = self.send(asks, Some(ask)).await?;
            let rows = got.pop().map(Got::rows).unwrap_or_default();
            for (kind, got) in asked.into_iter().zip(got) {
                let rows = got.rows();
                let over = rows.iter().map(|row| row.try_get(0));
                let over = over.collect::<Result<Vec<Uuid>, _>>()?;
                let mut due = locked(&self.0.due);
                if !over.is_empty() {
                    let first = First {
                        kind,
                        ids: over,
                        found: true,
                    };
                    due.first.get_or_insert_with(|| first.clone());
                    return Err(anyhow::Error::new(first).into());
                }
                if ids.is_none() {
                    due.none_of.insert(kind);
                }
            }
            Ok(rows)
        };
        does.boxed()
    }
}
