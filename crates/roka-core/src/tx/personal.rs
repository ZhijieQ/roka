//! What records say of whom they are about: counted, given to him, and emptied when he goes.

use std::collections::BTreeMap;

use anyhow::anyhow;
use serde::Serialize;
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{
    Account, Id, Moves, Part, Reader, Record, Resource, Result, Tx,
    cold::{Heads, His, Naming},
};

/// The rows of a table that are about somebody: records by their own column ([`Resource::subject`]), parts by that of the record
/// they belong to.
struct About {
    table: &'static str,
    /// The condition, with his account as `$1`.
    his: String,
    /// Where the rows do not say it themselves: whose the records are they belong to.
    heads: Option<Heads>,
    /// The field by which he is told which one it is.
    called: &'static str,
    order: String,
    /// The kind of the record, or of what the parts belong to.
    kind: &'static str,
}

fn records<T: Resource>() -> Option<About> {
    Some(About {
        kind: T::NAME,
        table: T::TABLE,
        his: match T::AMONG {
            Some((column, word)) => format!("{} = $1 AND {column} = '{word}'", T::subject()?.name),
            None => format!("{} = $1", T::subject()?.name),
        },
        heads: None,
        called: "id",
        order: "id".to_owned(),
    })
}

fn parts<P: Part>() -> Option<About> {
    let subject = <P::Of as Resource>::subject()?.name;
    let of = P::OF;
    Some(About {
        kind: <P::Of as Resource>::NAME,
        table: P::TABLE,
        his: format!(
            "{of} IN (SELECT id FROM {} WHERE {subject} = $1)",
            <P::Of as Resource>::TABLE
        ),
        heads: Some(Heads {
            table: <P::Of as Resource>::TABLE.to_owned(),
            is: format!("{subject} = $1"),
        }),
        called: of,
        order: format!("{of}, {}", P::ORDER_BY),
    })
}

impl Reader {
    /// How many are about him.
    pub(crate) async fn count_owned<T: Resource>(&self, account: Id<Account>) -> Result<i64> {
        self.count_about(records::<T>(), account).await
    }
    /// How many parts the records about him have.
    pub(crate) async fn count_owned_parts<P: Part>(&self, account: Id<Account>) -> Result<i64> {
        self.count_about(parts::<P>(), account).await
    }
    async fn count_about(&self, about: Option<About>, account: Id<Account>) -> Result<i64> {
        let Some(About {
            table, his, heads, ..
        }) = about
        else {
            return Ok(0);
        };
        let sql = format!("SELECT count(*) FROM {table} WHERE {his}");
        let mut all: i64 = self.scalar_of(&sql, &[&account]).await?;
        for row in self
            .his_in_blocks(table, heads.as_ref(), account, &sql)
            .await?
        {
            all += row.try_get::<_, i64>(0)?;
        }
        Ok(all)
    }

    /// What records about him say of him: of each its id and its personal fields (`#[record(personal)]`), nothing else; what
    /// is sealed says only that it is. The rest of a record is not his data (a store's price on his order), and whoever asks for
    /// it here need not be let see it.
    pub(crate) async fn export_owned<T: Resource>(
        &self,
        account: Id<Account>,
    ) -> Result<Vec<Json>> {
        self.export_about::<T>(records::<T>(), account).await
    }
    /// The same of the parts of the records about him: of each the record it belongs to and its personal fields.
    pub(crate) async fn export_owned_parts<P: Part + Serialize>(
        &self,
        account: Id<Account>,
    ) -> Result<Vec<Json>> {
        let speaks = !P::PERSONAL.is_empty();
        self.export_about::<P>(parts::<P>().filter(|_| speaks), account)
            .await
    }
    async fn export_about<R: Record + Serialize>(
        &self,
        about: Option<About>,
        account: Id<Account>,
    ) -> Result<Vec<Json>> {
        let Some(about) = about else {
            return Ok(Vec::new());
        };
        let sql = format!(
            "SELECT {} FROM {} WHERE {} ORDER BY {}",
            R::columns().join(", "),
            about.table,
            about.his,
            about.order
        );
        let mut all: Vec<R> = self.all_of(&sql, &[&account]).await?;
        for row in self
            .his_in_blocks(about.table, about.heads.as_ref(), account, &sql)
            .await?
        {
            all.push(R::read(&row)?);
        }
        all.iter()
            .map(|it| {
                let Json::Object(whole) = serde_json::to_value(it)? else {
                    return Err(anyhow!("a row of {} is no object", about.table).into());
                };
                let his = whole.into_iter().filter(|(field, _)| {
                    field == about.called || R::PERSONAL.contains(&field.as_str())
                });
                Ok(Json::Object(his.collect()))
            })
            .collect()
    }
}

impl Tx {
    /// Empties the personal fields of those that are about him: what a record says of the one who goes.
    pub(crate) async fn forget_owned<T: Resource>(&self, account: Id<Account>) -> Result<u64> {
        self.forget_about::<T>(records::<T>(), account).await
    }
    /// The same for the parts of the records about him: their personal fields speak of whom the record is about.
    pub(crate) async fn forget_owned_parts<P: Part>(&self, account: Id<Account>) -> Result<u64> {
        self.forget_about::<P>(parts::<P>(), account).await
    }
    async fn forget_about<R: Record>(
        &self,
        about: Option<About>,
        account: Id<Account>,
    ) -> Result<u64> {
        let sets = emptied::<R>();
        let Some(about) = about.filter(|_| !sets.is_empty()) else {
            return Ok(0);
        };
        let About {
            table,
            his,
            called,
            heads,
            kind,
            ..
        } = about;
        // A file such a field names was his record's alone, and goes with what it named.
        let mut goes: Vec<(Uuid, Uuid)> = Vec::new();
        let own = self.context().kinds.owning(R::points());
        let own = own.filter(|p| R::PERSONAL.contains(&p.field));
        let own: Vec<&'static str> = own.map(|p| p.field).collect();
        for field in &own {
            let sql = format!(
                "SELECT {called} AS of, {field} AS named FROM {table} WHERE {his} AND {field} IS NOT NULL"
            );
            let named: Vec<Named> = self.all_of(&sql, &[&account]).await?;
            goes.extend(named.into_iter().map(|one| (one.of, one.named)));
        }
        let his = His {
            table: table.to_owned(),
            is: his,
            sets: Some(sets),
            heads,
            names: (!own.is_empty()).then(|| Naming {
                fields: own.iter().map(|field| (*field).to_owned()).collect(),
                of: called.to_owned(),
                kind: kind.to_owned(),
            }),
            still: None,
        };
        let emptied = self.forgets(&his, account).await?;
        let comes = Vec::new();
        self.have_moved(Moves { kind, comes, goes }).await?;
        Ok(emptied)
    }
}

/// What a field of a record names.
#[derive(crate::Record)]
struct Named {
    of: Uuid,
    named: Uuid,
}

/// Each column of the personal fields of a record, and what it becomes when whom they speak of goes.
fn emptied<R: Record>() -> BTreeMap<String, String> {
    let mut sets = BTreeMap::new();
    let mut columns = R::columns().iter();
    for (field, count) in R::fields() {
        let empty = R::PERSONAL
            .iter()
            .position(|p| p == field)
            .and_then(|at| R::PERSONAL_EMPTY.get(at));
        for _ in 0..*count {
            let Some(column) = columns.next() else { break };
            if let Some(empty) = empty {
                // A field of several columns that is empty is empty in each of them.
                let empty = if *count > 1 { "NULL" } else { empty };
                sets.insert((*column).to_owned(), (*empty).to_owned());
            }
        }
    }
    sets
}
