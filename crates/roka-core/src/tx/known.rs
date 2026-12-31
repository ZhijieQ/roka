use std::{collections::HashMap, sync::Arc};

use jiff::tz::TimeZone;
use tokio_postgres::Row;
use uuid::Uuid;

use super::locked;
use crate::Reader;

const MOST: usize = 256;

#[derive(Default)]
pub(super) struct Known {
    records: HashMap<(&'static str, bool, Uuid), Arc<Row>>,
    zones: HashMap<(String, Vec<Uuid>), Option<TimeZone>>,
}

impl Known {
    pub(super) fn forgets(&mut self) {
        *self = Self::default();
    }
}

impl Reader {
    pub(crate) fn stands_still(&self) -> bool {
        self.0.after.is_none()
    }

    pub(super) fn known_record(
        &self,
        kind: &'static str,
        whole: bool,
        id: Uuid,
    ) -> Option<Arc<Row>> {
        self.0.after.is_none().then_some(())?;
        locked(&self.0.known)
            .records
            .get(&(kind, whole, id))
            .cloned()
    }
    pub(super) fn knows_record(
        &self,
        kind: &'static str,
        whole: bool,
        id: Uuid,
        row: Row,
    ) -> Arc<Row> {
        let row = Arc::new(row);
        let records = &mut locked(&self.0.known).records;
        if self.0.after.is_none() && records.len() < MOST {
            records.insert((kind, whole, id), row.clone());
        }
        row
    }

    pub(crate) fn known_zone(&self, kind: &str, near: &[Uuid]) -> Option<Option<TimeZone>> {
        self.0.after.is_none().then_some(())?;
        let zones = &locked(&self.0.known).zones;
        zones.get(&(kind.to_owned(), near.to_vec())).cloned()
    }
    pub(crate) fn knows_zone(&self, kind: &str, near: &[Uuid], zone: Option<TimeZone>) {
        let zones = &mut locked(&self.0.known).zones;
        if self.0.after.is_none() && zones.len() < MOST {
            zones.insert((kind.to_owned(), near.to_vec()), zone);
        }
    }
}
