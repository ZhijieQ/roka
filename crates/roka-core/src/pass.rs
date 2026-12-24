//! What is in somebody's hands and lets something in, or has something done, as an account: a key of a program, a webhook that is told
//! what the account sees, a source whose messages are done as it. Whoever made it held all that the account held then. When the account
//! gets more, he would have it too: so it is looked, as it gets it, who stands for each ([`Passes`]).

use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use uuid::Uuid;

use crate::{Account, Happening, Id, Result, Tx};

/// Which of them it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PassKind {
    Key,
    Hook,
    Source,
}

/// One of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pass {
    pub kind: PassKind,
    pub id: Uuid,
    /// As whom it lets in, sees or does.
    pub account_id: Id<Account>,
    /// What somebody knows it by: its name, or where it goes.
    pub name: String,
    /// Who stands for it: who made it, or whoever said later that it stays. None: the system.
    pub by: Option<Id<Account>>,
    /// No more than these of what the account holds.
    #[serde(skip)]
    pub only: Option<Vec<String>>,
}

/// Which there are that work now, of one account or of all: whoever keeps some hears it, and puts his in ([`Passes::found`]).
#[derive(Clone, Default)]
pub struct Passes {
    pub of: Option<Id<Account>>,
    all: Arc<Mutex<Vec<Pass>>>,
}

impl Happening for Passes {
    const NAME: &'static str = "permissions.passes";
}

impl Passes {
    /// Those there are, but for what somebody made for his own account: it never does more than he may.
    pub async fn in_other_hands(tx: &Tx, of: Option<Id<Account>>) -> Result<Vec<Pass>> {
        let asked = Self {
            of,
            ..Self::default()
        };
        tx.tell(asked.clone()).await?;
        let mut all = asked.all.lock().unwrap_or_else(PoisonError::into_inner);
        let others = |pass: &Pass| pass.by.is_some_and(|by| by != pass.account_id);
        let mut found: Vec<Pass> = std::mem::take(&mut *all)
            .into_iter()
            .filter(others)
            .collect();
        // Those who tell of them are heard in no order.
        found.sort_by_key(|pass| (pass.kind, pass.id));
        Ok(found)
    }

    pub fn found(&self, some: impl IntoIterator<Item = Pass>) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend(some);
    }
}

/// Somebody has said that these stay, knowing who made them: from now on he stands for them.
#[derive(Clone, Debug)]
pub struct Vouched {
    pub ids: Vec<Uuid>,
    pub by: Id<Account>,
}

impl Happening for Vouched {
    const NAME: &'static str = "permissions.vouched";
}
