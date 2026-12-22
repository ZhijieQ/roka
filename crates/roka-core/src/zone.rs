//! By which clock moments are told to somebody: that of the place he belongs to, where the system says one; else the one his browser
//! has; else the deployment's. Pages, notices and letters go by the same, so that they do not contradict each other.

use jiff::tz::TimeZone;

use crate::{Account, Choice, Id, Reader, Result};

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

impl Reader {
    /// The zone an account is told moments in; of nobody, the deployment's.
    pub async fn zone_of(&self, account: Option<Id<Account>>) -> Result<Zone> {
        let zones = self.shared::<Zones>()?;
        let known = [
            (ByZone::Place, zones.place),
            (ByZone::Browser, Some(zones.browser)),
        ];
        for (by, sql) in known {
            let (Some(account), Some(sql)) = (account, sql) else {
                continue;
            };
            let name: Option<String> = self
                .scalar_of(&format!("SELECT ({sql})"), &[&account])
                .await?;
            // One that is known no more (a list of zones taken back) is none.
            if let Some(zone) = name.and_then(|name| TimeZone::get(&name).ok()) {
                return Ok(Zone { zone, by });
            }
        }
        Ok(Zone {
            zone: self.context().zone.clone(),
            by: ByZone::System,
        })
    }

    /// The zone of whoever asks: what he calls today, and the days he looks for, are by it.
    pub async fn zone_here(&self) -> Result<Zone> {
        self.zone_of(self.caller().account).await
    }
}
