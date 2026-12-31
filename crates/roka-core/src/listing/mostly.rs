use std::{fmt, sync::Arc};

use serde_json::Value as Json;
use tokio_postgres::types::Json as Sent;

use super::Needs;
use crate::{Params, Reader, Resource, Result, Rule};

type Says = dyn Fn(&Reader, &mut Params) -> String + Send + Sync;

/// What holds of nearly all of a kind, by what the list says of it.
#[derive(Clone)]
pub struct Mostly {
    what: String,
    says: Arc<Says>,
}

impl fmt::Debug for Mostly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mostly({:?})", self.what)
    }
}
impl PartialEq for Mostly {
    fn eq(&self, other: &Self) -> bool {
        self.what == other.what
    }
}
impl Eq for Mostly {}

const FEW: f64 = 10_000.0;
const OUT_OF: f64 = 10.0;

impl Needs {
    pub(super) fn mostly<T: Resource>(what: String, rule: &Arc<Rule<T>>) -> Self {
        let rule = rule.clone();
        let says = Arc::new(move |db: &Reader, params: &mut Params| db.rule(&rule, params));
        Self::Mostly(Mostly { what, says })
    }
}

impl Mostly {
    /// What is said where the database, by what it keeps count of, knows it to be few of many. It is asked how many it would expect, and
    /// reads none of them.
    #[doc(hidden)]
    pub async fn is_few(&self, db: &Reader, table: &str) -> Result<Option<String>> {
        let mut params = Params::default();
        let holds = (self.says)(db, &mut params);
        let all = "SELECT reltuples::float8 FROM pg_class WHERE oid = to_regclass($1)";
        let all = db.rows_of(all, &[&table]).await?;
        let all: f64 = all.first().map_or(Ok(0.0), |row| row.try_get(0))?;
        if all < FEW {
            return Ok(None);
        }
        let with: Vec<_> = params.refs().collect();
        let plan = format!("EXPLAIN (FORMAT JSON) SELECT FROM {table} WHERE {holds}");
        let plan = db.rows_of(&plan, &with).await?;
        let its = match plan.first() {
            Some(row) => row.try_get::<_, Sent<Json>>(0)?.0[0]["Plan"]["Plan Rows"].as_f64(),
            None => None,
        };
        let its = its.unwrap_or(all);
        Ok((its * OUT_OF < all).then(|| {
            format!(
                "{} is said to be nearly all of {table}, and is about {its:.0} of its {all:.0}: Listing::view asks for the index that finds them",
                self.what
            )
        }))
    }
}
