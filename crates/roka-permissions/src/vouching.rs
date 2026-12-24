//! When an account gets more, whoever has a key of it in his hands would have it too: so each that is in other hands ([`Passes`]) is
//! weighed then, by what he who stands for it holds himself. One that he does not reach is made anew first, or whoever gives the account
//! more says that he knows of it, and stands for it himself from then on.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use jiff::Timestamp;
use roka_core::{
    Account, Held, Id, Pass, Passes, Places, Record, Refusal, Result, RoleNow, Tx, Vouched,
};
use tokio_postgres::types::Json;
use uuid::Uuid;

use crate::{
    Permissions,
    grants::GrantRow,
    store::{Part, ROWS, Roles, Row, Shared, held_with},
};

/// Those in other hands, and what the account held before it got more.
pub(crate) struct InOtherHands {
    passes: Vec<Pass>,
    had: Vec<Part>,
}

/// What an account gets, till then (none: for good), and what it held for as long before.
struct More {
    account: Id<Account>,
    until: Option<Timestamp>,
    more: Held,
    had: Held,
}

impl InOtherHands {
    /// Before the account is given something: nobody makes another key of it until this is done.
    pub(crate) async fn of(tx: &Tx, account: Id<Account>) -> Result<Self> {
        Permissions::holds_no_more_meanwhile(tx, account).await?;
        let passes = Passes::in_other_hands(tx, Some(account)).await?;
        let had = if passes.is_empty() {
            Vec::new()
        } else {
            Permissions::parts_to_come(tx, account, &[]).await?
        };
        Ok(Self { passes, had })
    }

    /// Refuses where one is in the hands of somebody who does not hold what this gives.
    pub(crate) async fn weigh(self, tx: &Tx, given: &GrantRow, vouches_for: &[Uuid]) -> Result<()> {
        if self.passes.is_empty() {
            return Ok(());
        }
        let all: Arc<Permissions> = tx.shared()?;
        let places = Arc::new(all.places.read_in(tx).await?);
        let roles = all.all_roles_in(tx, true).await?;
        let more = More {
            account: given.account_id,
            until: given.until,
            more: held_with(&roles, places.clone(), vec![given.row()], Shared::new()),
            had: held_as_long(&roles, &places, &self.had, given.until),
        };
        weigh(tx, &places, self.passes, &[more], vouches_for).await
    }
}

/// The same of all who have a role into which this was put, once it is in it.
pub(crate) async fn weigh_role(
    tx: &Tx,
    role: &str,
    put_in: BTreeSet<String>,
    vouches_for: &[Uuid],
) -> Result<()> {
    if put_in.is_empty() {
        return Ok(());
    }
    let mut passes = Passes::in_other_hands(tx, None).await?;
    let whose: BTreeSet<Id<Account>> = passes.iter().map(|pass| pass.account_id).collect();
    let whose: Vec<_> = whose.into_iter().collect();
    let sql = "SELECT DISTINCT account_id FROM roka_permissions.grant WHERE role = $1 AND account_id = ANY ($2) AND ended_at IS NULL AND (until IS NULL OR until > $3)";
    let have: Vec<Whose> = tx.all(sql, &[&role, &whose, &tx.now()]).await?;
    passes.retain(|pass| have.iter().any(|one| one.account_id == pass.account_id));
    if passes.is_empty() {
        return Ok(());
    }
    let all: Arc<Permissions> = tx.shared()?;
    let places = Arc::new(all.places.read_in(tx).await?);
    let mut before = all.all_roles_in(tx, true).await?;
    let was = |name: &String| !put_in.contains(name);
    let was = before
        .get(role)
        .map(|now| now.permissions().filter(|n| was(n)).cloned().collect());
    let of = |permissions| {
        all.in_use(RoleNow {
            name: role.to_owned(),
            title: String::new(),
            all: false,
            permissions,
        })
    };
    before.insert(role.to_owned(), of(was.unwrap_or_default()));
    let only_new: Roles = [(role.to_owned(), of(put_in))].into();
    let mut each = Vec::new();
    for Whose { account_id } in have {
        let had = Permissions::parts_to_come(tx, account_id, &[]).await?;
        for part in &had {
            each.push(More {
                account: account_id,
                until: part.until,
                // Without what he has by standing in for others: no key of his has it.
                more: held_with(
                    &only_new,
                    places.clone(),
                    part.grants.0.clone(),
                    Shared::new(),
                )
                .by_himself(),
                had: held_as_long(&before, &places, &had, part.until),
            });
        }
    }
    weigh(tx, &places, passes, &each, vouches_for).await
}

#[derive(Record)]
struct Whose {
    account_id: Id<Account>,
}

#[derive(Record)]
struct His {
    account_id: Id<Account>,
    until: Option<Timestamp>,
    grants: Json<Vec<Row>>,
}

/// What of it counts for as long as that.
fn held_as_long(
    roles: &Roles,
    places: &Arc<Places>,
    parts: &[Part],
    until: Option<Timestamp>,
) -> Held {
    let parts = parts.iter().filter(|part| part.lasts(until));
    let rows = parts
        .flat_map(|part| part.grants.0.iter().cloned())
        .collect();
    held_with(roles, places.clone(), rows, Shared::new())
}

async fn weigh(
    tx: &Tx,
    places: &Arc<Places>,
    passes: Vec<Pass>,
    each: &[More],
    vouches_for: &[Uuid],
) -> Result<()> {
    // What the code gives, it has decided.
    let Some(me) = tx.caller().account else {
        return Ok(());
    };
    let by: BTreeSet<Id<Account>> = passes.iter().filter_map(|pass| pass.by).collect();
    let by: Vec<_> = by.into_iter().collect();
    // Of his own, as it is now. Whoever is shut out reaches nothing, and may still have the key.
    let sql = format!(
        "SELECT account_id, until, {ROWS} AS grants
         FROM roka_permissions.held($2) JOIN roka_accounts.account a ON a.id = account_id AND a.state = 'active'
         WHERE account_id = ANY ($1) AND as_id IS NULL GROUP BY 1, 2"
    );
    let mut holds: BTreeMap<Id<Account>, Vec<Part>> = BTreeMap::new();
    for one in tx.all::<His>(&sql, &[&by, &tx.now()]).await? {
        let His {
            account_id,
            until,
            grants,
        } = one;
        holds
            .entry(account_id)
            .or_default()
            .push(Part { until, grants });
    }
    let all: Arc<Permissions> = tx.shared()?;
    let in_use = all.roles_in(tx).await?;
    let nothing = Vec::new();
    let reached = |pass: &Pass| {
        let his = pass.by.and_then(|by| holds.get(&by)).unwrap_or(&nothing);
        each.iter()
            .filter(|got| got.account == pass.account_id)
            .all(|got| {
                let more = match &pass.only {
                    Some(only) => got.more.clone().only(only.iter().cloned().collect()),
                    None => got.more.clone(),
                };
                got.had.outranks(&more)
                    || held_as_long(&in_use, places, his, got.until).outranks(&more)
            })
    };
    let open: Vec<Pass> = passes.into_iter().filter(|pass| !reached(pass)).collect();
    if open.iter().any(|pass| !vouches_for.contains(&pass.id)) {
        return Err(Refusal::conflict("passes_of_others").about(&open)?.into());
    }
    if open.is_empty() {
        return Ok(());
    }
    for pass in &open {
        tx.about("account", pass.account_id);
    }
    tx.note("vouched", serde_json::to_value(&open)?);
    let ids = open.iter().map(|pass| pass.id).collect();
    tx.tell(Vouched { ids, by: me }).await
}
