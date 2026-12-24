//! What somebody could do at a moment that has passed: grants, those of whom he stood in for, what was paused, what was in the roles and
//! when an account was shut are all kept, for as long as the audit is.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Context, Grant, Held, Id, Over, Reader, Record, Result, RoleNow, Schema, check,
};
use roka_web::{Json, Query};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    MANAGE_GRANTS, Permissions,
    grants::{in_their_reach, places_of},
    store::{Roles, Row, Shared, held_with},
};

#[derive(Deserialize, Schema)]
pub(crate) struct WhichThen {
    /// The caller himself where nothing is said.
    account: Option<Id<Account>>,
    at: Timestamp,
}

/// What somebody held at some moment.
#[derive(Serialize, Schema, Record)]
#[schema(name = "HeldThen")]
pub(crate) struct ThenSeen {
    grant_id: Id<Grant>,
    /// Whom he stood in for, where it was by that one's grant.
    as_id: Option<Id<Account>>,
    role: String,
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    below: bool,
    /// All permissions there were.
    everything: bool,
    /// What was in the role then.
    permissions: Vec<String>,
}

/// What counted at a moment that has passed: his own, or, where the caller gives roles, what somebody held there. What was paused then,
/// or of an account that was shut, is not in it.
pub(crate) async fn then(
    db: Reader,
    Query(which): Query<WhichThen>,
) -> Result<Json<Vec<ThenSeen>>> {
    let me = db.account()?;
    let whose = which.account.unwrap_or(me);
    check(which.at <= db.now(), "at_is_to_come")?;
    let reach = db.reach(MANAGE_GRANTS);
    if whose != me {
        db.require_anywhere(MANAGE_GRANTS)?;
    }
    let (kinds, ids) = places_of(&reach);
    let all = whose == me || reach.everything;
    let sql = format!(
        "SELECT * FROM roka_permissions.held_then($4, $5) WHERE {} ORDER BY as_id NULLS FIRST, grant_id",
        in_their_reach()
    );
    Ok(Json(
        db.all(&sql, &[&all, &kinds, &ids, &whose, &which.at])
            .await?,
    ))
}

impl Permissions {
    /// What he held at a moment that has passed: by the grants, stand-ins and pauses of then, with what was in each role then. The
    /// places are within each other as they are now, and what was shared with him alone is not in it: of that the audit tells.
    pub async fn held_then(
        &self,
        db: &Reader,
        account: Id<Account>,
        at: Timestamp,
    ) -> Result<Held> {
        let sql = "SELECT * FROM roka_permissions.held_then($1, $2)";
        let then: Vec<ThenSeen> = db.all(sql, &[&account, &at]).await?;
        let (mut roles, mut rows) = (Roles::new(), Vec::new());
        for one in then {
            let role = RoleNow {
                name: one.role.clone(),
                title: String::new(),
                all: one.everything,
                permissions: one.permissions.into_iter().collect(),
            };
            roles.insert(role.name.clone(), self.in_use(role));
            rows.push(Row {
                grant: one.grant_id,
                as_id: one.as_id.map(|id| id.uuid()),
                role: one.role,
                scope: one.scope.as_str().to_owned(),
                place_kind: one.place_kind,
                place_id: one.place_id,
                below: one.below,
                // It is what counted at one moment: nothing is done by it now.
                until: None,
                given_by: None,
            });
        }
        let places = Arc::new(self.places.read_in(db).await?);
        Ok(held_with(&roles, places, rows, Shared::new()))
    }

    /// What is over goes with the audit of that time ([`Permissions::held_then`] then knows nothing of it): some at a time.
    pub async fn forget_before(cx: &Context, before: Timestamp) -> Result<()> {
        let db = cx.write.get().await?;
        for sql in [
            "DELETE FROM roka_permissions.grant WHERE id IN (SELECT id FROM roka_permissions.grant WHERE least(ended_at, until) < $1 LIMIT 1000)",
            "DELETE FROM roka_permissions.pause WHERE id IN (SELECT id FROM roka_permissions.pause WHERE least(ended_at, until) < $1 LIMIT 1000)",
            "DELETE FROM roka_permissions.stand_in WHERE id IN (SELECT id FROM roka_permissions.stand_in WHERE least(ended_at, until) < $1 LIMIT 1000)",
            "DELETE FROM roka_accounts.shut WHERE (account_id, begun_at) IN (SELECT account_id, begun_at FROM roka_accounts.shut WHERE ended_at < $1 LIMIT 1000)",
            // What was in a role stays till what came after it is as old.
            "DELETE FROM roka_permissions.role_was WHERE (name, since) IN (SELECT w.name, w.since FROM roka_permissions.role_was w WHERE EXISTS (SELECT FROM roka_permissions.role_was later WHERE later.name = w.name AND later.since > w.since AND later.since < $1) LIMIT 1000)",
        ] {
            while db.execute(sql, &[&before]).await? > 0 {}
        }
        Ok(())
    }
}
