use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Context, Id, Permission, Reader, Record, Result, Schema, Tx, check, refuse,
};
use roka_web::{Created, Json, Query, Shareable};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::Permissions;

/// One record shared with one account by itself.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct Share {
    account_id: Id<Account>,
    kind: String,
    record_id: Uuid,
    permissions: Vec<String>,
    until: Option<Timestamp>,
    given_by: Option<Id<Account>>,
    given_at: Timestamp,
    /// `person`, given by hand here; `system`, given by what the system does (`tx.share`), which it takes back itself.
    source: String,
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichRecord {
    kind: String,
    record_id: Uuid,
}

/// With whom a record is shared: those he shared it with himself, and that with him.
pub(crate) async fn shares(db: Reader, Query(of): Query<WhichRecord>) -> Result<Json<Vec<Share>>> {
    db.all(
        "SELECT * FROM roka.share WHERE kind = $1 AND record_id = $2 AND (given_by = $3 OR account_id = $3) ORDER BY given_at",
        &[&of.kind, &of.record_id, &db.account()?],
    )
    .await
    .map(Json)
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewShare {
    account_id: Id<Account>,
    kind: String,
    record_id: Uuid,
    #[check(items = 1..=100)]
    permissions: Vec<String>,
    until: Option<Timestamp>,
}

fn of_kind(all: &Permissions, kind: &str) -> Result<Shareable> {
    let found = all.shareable.iter().find(|s| s.kind == kind);
    found.copied().ok_or_else(|| refuse("kind_not_shareable"))
}

pub(crate) async fn share(tx: Tx, Json(input): Json<NewShare>) -> Result<Created<Share>> {
    let all: Arc<Permissions> = tx.shared()?;
    let kind = of_kind(&all, &input.kind)?;
    let named = input.permissions.iter().map(|name| all.find(name));
    let named: Option<Vec<Permission>> = named.collect();
    let named = named.ok_or_else(|| refuse("permission_unknown"))?;
    check(
        input.until.is_none_or(|until| until > tx.now()),
        "until_has_passed",
    )?;
    (kind.may_share)(tx.clone(), input.record_id, named).await?;
    let share: Share = tx
        .one(
            "INSERT INTO roka.share (account_id, kind, record_id, permissions, until, given_by, given_at) SELECT id, $2, $3, $4, $5, $6, $7 FROM roka_accounts.account WHERE id = $1 ON CONFLICT (account_id, kind, record_id, source) DO UPDATE SET permissions = excluded.permissions, until = excluded.until, given_by = excluded.given_by, given_at = excluded.given_at RETURNING *",
            &[&input.account_id, &kind.kind, &input.record_id, &input.permissions, &input.until, &tx.account()?, &tx.now()],
        )
        .await
        .map_err(|error| match error.refusal() {
            Some(_) => refuse("account_unknown"),
            None => error,
        })?;
    tx.about("account", input.account_id);
    tx.changed(roka_core::Topic::of(kind.kind, input.record_id));
    tx.note("share", serde_json::to_value(&share)?);
    Ok(Created(share))
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichShare {
    account_id: Id<Account>,
    kind: String,
    record_id: Uuid,
}

/// Whoever gave it takes it back, whoever it was given to lets it go, and whoever may share the record takes back any given by
/// hand; what the system gave, it takes back itself (`tx.unshare`).
pub(crate) async fn unshare(tx: Tx, Query(which): Query<WhichShare>) -> Result<()> {
    let all: Arc<Permissions> = tx.shared()?;
    let kind = of_kind(&all, &which.kind)?;
    let me = tx.account()?;
    let share: Share = tx
        .one(
            "SELECT * FROM roka.share WHERE account_id = $1 AND kind = $2 AND record_id = $3 AND source = 'person' FOR UPDATE",
            &[&which.account_id, &kind.kind, &which.record_id],
        )
        .await?;
    if share.given_by != Some(me) && share.account_id != me {
        (kind.may_share)(tx.clone(), which.record_id, Vec::new()).await?;
    }
    tx.execute(
        "DELETE FROM roka.share WHERE account_id = $1 AND kind = $2 AND record_id = $3 AND source = 'person'",
        &[&which.account_id, &kind.kind, &which.record_id],
    )
    .await?;
    tx.changed(roka_core::Topic::of(kind.kind, which.record_id));
    let detail = json!({"kind": which.kind, "record_id": which.record_id});
    tx.about("account", which.account_id);
    tx.note("share", detail);
    Ok(())
}

/// The shares of records that go.
pub const GO_ALONG: roka_core::Along = roka_core::Along {
    name: "shares",
    sql: "DELETE FROM roka.share WHERE kind = $1 AND record_id = ANY ($2)",
};

/// Those whose time is over let nobody in any more: they go, some at a time.
pub(crate) async fn let_over_go(cx: Context) -> Result<()> {
    let db = cx.write.get().await.map_err(roka_database::Error::from)?;
    let sql = "DELETE FROM roka.share WHERE (account_id, kind, record_id, source) IN (SELECT account_id, kind, record_id, source FROM roka.share WHERE until <= $1 LIMIT 1000)";
    while db.execute(sql, &[&cx.now()]).await? > 0 {}
    Ok(())
}
