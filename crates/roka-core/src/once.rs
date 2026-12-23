//! The same request sent again gets the same answer, and nothing is done twice.

use jiff::Timestamp;
use roka_database::{Batch, Got, Param};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio_postgres::types;
use uuid::Uuid;

use crate::{Caller, Refusal, Result};

/// What tells a request from others: whose it is, for what, the key it came with, and a print of all that was in it.
#[derive(Clone, Debug)]
pub struct Once {
    who: Uuid,
    action: String,
    key: String,
    print: Vec<u8>,
}

/// What is kept of it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kept {
    Answer(Json),
    Refusal(Refusal),
}

impl Once {
    /// None where the key is none: 1 to 255 letters, digits and `-_:.`.
    pub fn new(caller: &Caller, action: &str, key: &str, content: &[&[u8]]) -> Option<Self> {
        let plain = |c: u8| c.is_ascii_alphanumeric() || b"-_:.".contains(&c);
        if !(1..=255).contains(&key.len()) || !key.bytes().all(plain) {
            return None;
        }
        // With how long each is: what is in one cannot be taken for a piece of the next.
        let sizes: Vec<[u8; 8]> = content.iter().map(|p| p.len().to_le_bytes()).collect();
        let parts = sizes.iter().zip(content);
        let print = roka_guard::print_of(parts.flat_map(|(size, part)| [size.as_slice(), part]));
        Some(Self {
            // Who is not signed in is known by where he comes from: the same key from another network is another request.
            who: caller.account.map_or_else(
                || {
                    let network = caller.origin.network().to_string();
                    roka_guard::id_of_print(&roka_guard::print_of([network.as_bytes()]))
                },
                Uuid::from,
            ),
            action: action.to_owned(),
            key: key.to_owned(),
            print: print.to_vec(),
        })
    }

    fn named(&self) -> Vec<Param> {
        vec![
            Box::new(self.who),
            Box::new(self.action.clone()),
            Box::new(self.key.clone()),
        ]
    }

    /// Whoever sends the same key meanwhile waits here until this one is through.
    pub(crate) fn lock(&self, into: &mut Batch) {
        into.read(
            "request",
            "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text || '|' || $2::text || '|' || $3::text, 0))",
            self.named(),
        );
        self.look(into);
    }
    pub(crate) fn look(&self, into: &mut Batch) {
        into.read(
            "request",
            "SELECT print, kept FROM roka.request WHERE account_id = $1 AND action = $2 AND key = $3",
            self.named(),
        );
    }

    /// What was kept of it before, out of what [`Once::look`] gave.
    pub(crate) fn before(&self, got: Got) -> Result<Option<Kept>> {
        let rows = got.rows();
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let print: &[u8] = row.try_get(0)?;
        if print != self.print {
            return Ok(Some(Kept::Refusal(Refusal::conflict(
                "idempotency_conflict",
            ))));
        }
        let types::Json(kept): types::Json<Kept> = row.try_get(1)?;
        Ok(Some(kept))
    }

    pub(crate) fn keep(&self, into: &mut Batch, kept: &Kept, at: Timestamp) -> Result<()> {
        let mut with = self.named();
        with.push(Box::new(self.print.clone()));
        with.push(Box::new(serde_json::to_value(kept)?));
        with.push(Box::new(at));
        into.change(
            "request",
            None,
            "INSERT INTO roka.request (account_id, action, key, print, kept, at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
            with,
        );
        Ok(())
    }
}
