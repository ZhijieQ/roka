//! For a time what somebody holds does not count, and then it does again: one role in one scope, or all he holds. Nothing is taken back,
//! so nothing has to be given anew. A pause is over what it names, not over one grant: given anew meanwhile, it stays paused.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{Account, CallersOf, Id, Over, Reader, Record, Refusal, Result, Schema, Tx, check};
use roka_web::{Created, Json, Path, Query};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    MANAGE_GRANTS,
    grants::{GrantRow, SEEN, in_their_reach, may_give_again, may_give_what_was, places_of},
    keep_one_administrator,
    stand_ins::rights_changed,
};

/// What somebody holds does not count for a time.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct Pause {
    pub id: Id<Pause>,
    pub account_id: Id<Account>,
    /// The role that does not count, in this scope; none: nothing he holds does.
    pub role: Option<String>,
    pub scope: Option<Over>,
    pub place_kind: Option<String>,
    pub place_id: Option<Uuid>,
    pub why: String,
    pub begun_at: Timestamp,
    /// None: the system.
    pub begun_by: Option<Id<Account>>,
    /// It ends then by itself.
    pub until: Option<Timestamp>,
    /// When somebody ended it.
    pub ended_at: Option<Timestamp>,
    pub ended_by: Option<Id<Account>>,
}

/// One role in one scope.
#[derive(Clone, Debug)]
pub(crate) struct Of {
    pub role: String,
    pub scope: Over,
    pub place: Option<(String, Uuid)>,
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichPauses {
    account: Option<Id<Account>>,
    /// Those that are over as well.
    over: Option<bool>,
    after: Option<Id<Pause>>,
}

#[derive(Serialize, Schema)]
pub(crate) struct PausePage {
    data: Vec<Pause>,
    /// The `after` of the next page; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Id<Pause>>,
}

const PAGE: usize = 100;

/// Those in the places where the caller gives roles; those of all somebody holds, and all others, where he does so everywhere. The newest
/// first, a hundred at a time.
pub(crate) async fn pauses(
    db: Reader,
    Query(which): Query<WhichPauses>,
) -> Result<Json<PausePage>> {
    db.require_anywhere(MANAGE_GRANTS)?;
    let reach = db.reach(MANAGE_GRANTS);
    let (kinds, ids) = places_of(&reach);
    let sql = format!(
        "SELECT * FROM roka_permissions.pause WHERE {} AND ($4::uuid IS NULL OR account_id = $4) AND ($5 OR ended_at IS NULL AND (until IS NULL OR until > $6)) AND ($7::uuid IS NULL OR id < $7) ORDER BY id DESC LIMIT {}",
        in_their_reach(),
        PAGE + 1
    );
    let over = which.over == Some(true);
    let mut data: Vec<Pause> = db
        .all(
            &sql,
            &[
                &reach.everything,
                &kinds,
                &ids,
                &which.account,
                &over,
                &db.now(),
                &which.after,
            ],
        )
        .await?;
    let more = data.len() > PAGE;
    data.truncate(PAGE);
    let next = data.last().filter(|_| more).map(|one| one.id);
    Ok(Json(PausePage { data, next }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "BeginPause")]
pub(crate) struct Begin {
    account_id: Id<Account>,
    /// What this grant gives; all he holds where nothing is said.
    grant_id: Option<Id<roka_core::Grant>>,
    /// It ends then by itself; else when somebody ends it.
    until: Option<Timestamp>,
    #[check(length = ..=500)]
    why: Option<String>,
}

/// As he may take it back.
pub(crate) async fn pause(tx: Tx, Json(input): Json<Begin>) -> Result<Created<Pause>> {
    let of = match input.grant_id {
        Some(id) => {
            let sql = format!(
                "SELECT {SEEN} FROM roka_permissions.grant g WHERE id = $1 AND account_id = $2 AND ended_at IS NULL"
            );
            let grant: Option<GrantRow> = tx.maybe(&sql, &[&id, &input.account_id]).await?;
            let grant = grant.ok_or_else(Refusal::not_found)?;
            let of = grant.of();
            may_give_what_was(&tx, &of, grant.below).await?;
            Some(of)
        }
        None => {
            may_do_so_to_all(&tx, input.account_id).await?;
            None
        }
    };
    let why = input.why.unwrap_or_default();
    let pause = begin(&tx, input.account_id, of, input.until, why).await?;
    tx.about("account", pause.account_id);
    tx.note("pause", serde_json::to_value(&pause)?);
    Ok(Created(pause))
}

/// Over everything, and each of what he holds.
async fn may_do_so_to_all(tx: &Tx, account: Id<Account>) -> Result<()> {
    tx.require_everywhere(MANAGE_GRANTS)?;
    let sql = format!(
        "SELECT {SEEN} FROM roka_permissions.grant g WHERE account_id = $1 AND ended_at IS NULL"
    );
    let all: Vec<GrantRow> = tx.all(&sql, &[&account]).await?;
    for grant in &all {
        may_give_what_was(tx, &grant.of(), grant.below).await?;
    }
    Ok(())
}

#[derive(Record)]
struct There {
    below: bool,
    until: Option<Timestamp>,
}

pub(crate) async fn begin(
    tx: &Tx,
    account: Id<Account>,
    of: Option<Of>,
    until: Option<Timestamp>,
    why: String,
) -> Result<Pause> {
    check(
        until.is_none_or(|until| until > tx.now()),
        "until_has_passed",
    )?;
    let sql = "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1)";
    let there: bool = tx.scalar(sql, &[&account]).await?;
    check(there, "account_unknown")?;
    let administers = of
        .as_ref()
        .is_none_or(|of| of.role == crate::ADMINISTRATOR.name && of.scope == Over::Everything);
    if administers {
        keep_one_administrator(tx, account).await?;
    }
    let (role, scope, place) = match of {
        Some(of) => (Some(of.role), Some(of.scope), of.place),
        None => (None, None, None),
    };
    let (kind, id) = place.unzip();
    let pause: Pause = tx
        .one(
            "INSERT INTO roka_permissions.pause (id, account_id, role, scope, place_kind, place_id, why, begun_at, begun_by, until) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING *",
            &[&tx.new_id::<Pause>(), &account, &role, &scope, &kind, &id, &why, &tx.now(), &tx.caller().account, &until],
        )
        .await?;
    rights_changed(tx, account).await?;
    Ok(pause)
}

/// What he holds counts again, but for what another pause still holds back. As he may give it, and no longer than his own: nobody ends
/// his own pause.
pub(crate) async fn go_on(tx: Tx, Path(id): Path<Id<Pause>>) -> Result<()> {
    let sql = "SELECT * FROM roka_permissions.pause WHERE id = $1 AND ended_at IS NULL FOR UPDATE";
    let pause: Option<Pause> = tx.maybe(sql, &[&id]).await?;
    let pause = pause.ok_or_else(Refusal::not_found)?;
    match (&pause.role, pause.scope) {
        (Some(role), Some(scope)) => {
            let sql = "SELECT below, until FROM roka_permissions.grant WHERE account_id = $1 AND role = $2 AND scope = $3 AND place_kind IS NOT DISTINCT FROM $4 AND place_id IS NOT DISTINCT FROM $5 AND ended_at IS NULL";
            let with: [&(dyn roka_core::__private::ToSql + Sync); 5] = [
                &pause.account_id,
                role,
                &scope,
                &pause.place_kind,
                &pause.place_id,
            ];
            let there: Option<There> = tx.maybe(sql, &with).await?;
            let place = pause.place_kind.clone().zip(pause.place_id);
            let of = Of {
                role: role.clone(),
                scope,
                place,
            };
            match there {
                Some(grant) => may_give_again(&tx, &of, grant.below, grant.until).await?,
                // What the system held back before it was given is for whoever may give it there, and in all within.
                None => may_give_what_was(&tx, &of, true).await?,
            }
        }
        (_, _) => {
            may_do_so_to_all(&tx, pause.account_id).await?;
            // What he does for others counts again as well.
            let callers: Arc<CallersOf> = tx.shared()?;
            let whose = pause.account_id;
            callers
                .no_more_than_caller(&tx, whose, MANAGE_GRANTS)
                .await?;
        }
    }
    if tx.caller().account == Some(pause.account_id) {
        return Err(Refusal::not_allowed("not_to_oneself", MANAGE_GRANTS.name).into());
    }
    end(&tx, id).await?;
    tx.about("account", pause.account_id);
    tx.note("pause", serde_json::to_value(&pause)?);
    Ok(())
}

/// It is over, whoever says so; none where it was already.
pub(crate) async fn end(tx: &Tx, id: Id<Pause>) -> Result<Option<Pause>> {
    let sql = "UPDATE roka_permissions.pause SET ended_at = $2, ended_by = $3 WHERE id = $1 AND ended_at IS NULL RETURNING *";
    let ended: Option<Pause> = tx
        .maybe(sql, &[&id, &tx.now(), &tx.caller().account])
        .await?;
    if let Some(one) = &ended {
        rights_changed(tx, one.account_id).await?;
    }
    Ok(ended)
}

/// What was paused is taken back: given again some day, it counts. All of them for one whose account is closed.
pub(crate) async fn end_with(tx: &Tx, account: Id<Account>, of: Option<&Of>) -> Result<()> {
    let sql = "UPDATE roka_permissions.pause SET ended_at = $2, ended_by = $3 WHERE account_id = $1 AND ended_at IS NULL AND ($4::text IS NULL OR (role = $4 AND scope = $5 AND place_kind IS NOT DISTINCT FROM $6 AND place_id IS NOT DISTINCT FROM $7))";
    let (role, scope) = (of.map(|of| &of.role), of.map(|of| of.scope));
    let (kind, id) = of.and_then(|of| of.place.clone()).unzip();
    tx.execute(
        sql,
        &[
            &account,
            &tx.now(),
            &tx.caller().account,
            &role,
            &scope,
            &kind,
            &id,
        ],
    )
    .await?;
    Ok(())
}
