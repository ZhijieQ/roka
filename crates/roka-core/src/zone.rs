use std::collections::BTreeSet;

use jiff::tz::TimeZone;

use crate::{Account, Choice, Id, Reader, Result, Topic};

/// What somebody's zone is known by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum ByZone {
    /// Where he belongs, as the system says.
    Place,
    /// What his browser said.
    Browser,
    /// Nothing is known of him: APP_TIME_ZONE.
    System,
}

/// The zone somebody is told moments in.
#[derive(Clone, Debug)]
pub struct Zone {
    pub zone: TimeZone,
    pub by: ByZone,
}

/// Where the zones of accounts are known from: SQL that gives the name of one for the account `$1`, or nothing. As the system knows it,
/// whoever asks: it is no secret by which clock somebody is told moments.
pub struct Zones {
    /// Of the place he belongs to, where a module says so.
    pub place: Option<&'static str>,
    /// What his browser said.
    pub browser: &'static str,
}

pub(crate) const TOLD_HOW: &str = "roka.told_how";
/// What is told where he is told things otherwise than before: by another clock, or in another language.
#[doc(hidden)]
pub fn told_how(account: Id<Account>) -> Topic {
    Topic::of(TOLD_HOW, account.uuid())
}

impl Reader {
    /// The zone an account is told moments in; of nobody, the deployment's.
    #[doc(hidden)]
    pub async fn zone_of(&self, account: Option<Id<Account>>) -> Result<Zone> {
        let mut zones = self.zones_of(account.as_slice()).await?;
        Ok(zones.pop().unwrap_or_else(|| self.zone_of_system()))
    }

    /// The same of many, in their order: as many trips as for one.
    #[doc(hidden)]
    pub async fn zones_of(&self, accounts: &[Id<Account>]) -> Result<Vec<Zone>> {
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        let zones = self.shared::<Zones>()?;
        let of = |sql: &str| format!("({})::text", sql.replace("$1", "told_to.id"));
        let place = zones.place.map_or_else(|| "NULL::text".to_owned(), of);
        let sql = format!(
            "SELECT {place}, {} FROM unnest($1::uuid[]) WITH ORDINALITY AS told_to (id, nth) ORDER BY told_to.nth",
            of(zones.browser)
        );
        let mut all = Vec::with_capacity(accounts.len());
        for row in self.rows_of(&sql, &[&accounts]).await? {
            let known = [
                (ByZone::Place, row.try_get(0)?),
                (ByZone::Browser, row.try_get(1)?),
            ];
            let known = known
                .into_iter()
                .find_map(|(by, name): (_, Option<String>)| {
                    let zone = TimeZone::get(&name?).ok()?;
                    Some(Zone { zone, by })
                });
            all.push(known.unwrap_or_else(|| self.zone_of_system()));
        }
        Ok(all)
    }

    fn zone_of_system(&self) -> Zone {
        Zone {
            zone: self.context().zone.clone(),
            by: ByZone::System,
        }
    }

    /// The kinds of which one that has changed may be why the place somebody belongs to has another zone. What his browser says is told
    /// when it is ([`told_how`]).
    #[doc(hidden)]
    pub fn zones_hang_on(&self) -> Result<BTreeSet<&'static str>> {
        let zones = self.shared::<Zones>()?;
        let of = |sql| self.context().kinds.tables_in(sql);
        let tables = zones.place.into_iter().flat_map(of);
        Ok(tables.filter_map(|table| self.kind_told(&table)).collect())
    }

    /// The zone of whoever asks: what he calls today, and the days he looks for, are by it.
    pub async fn zone_here(&self) -> Result<Zone> {
        if let (true, Some(account)) = (self.is_live(), self.caller().account) {
            self.hears(told_how(account));
        }
        self.zone_of(self.caller().account).await
    }
}
