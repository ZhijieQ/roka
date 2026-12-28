//! Standing in for somebody for a time: what he may do by some of his roles, somebody else may do too, as he. Nothing is copied: what
//! the one stood in for loses, the other has no more at his next request.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, CallersOf, Cut, Id, PartAsked, Reader, Record, Refusal, Result, ResultExt as _,
    RowsOf, Schema, Tx, check, rights_of,
};
use roka_web::{Created, Json, Path, Query};
use serde::{Deserialize, Serialize};

use crate::{InPlaceOf, MANAGE_GRANTS, Permissions};

/// Somebody stands in for somebody else: in these of his roles, from then till then.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub struct StandIn {
    pub id: Id<StandIn>,
    /// Who is stood in for.
    pub for_id: Id<Account>,
    /// Who stands in.
    pub by_id: Id<Account>,
    pub roles: Vec<String>,
    pub begins_at: Timestamp,
    pub until: Timestamp,
    /// None: the system.
    pub given_by: Option<Id<Account>>,
    pub given_at: Timestamp,
    /// When it was taken back before its time.
    pub ended_at: Option<Timestamp>,
}

/// A role as it is called: one that is `renamed` by its title, any other as the words of the pages say.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct RoleCalled {
    name: String,
    title: String,
    /// It was made here, or given another title than the program has for it.
    renamed: bool,
}

/// One of the list, with what its roles are called: whoever stands in need not know the roles of the other.
#[derive(Serialize, Schema)]
pub(crate) struct StandInSeen {
    id: Id<StandIn>,
    /// Who is stood in for.
    for_id: Id<Account>,
    /// Who stands in.
    by_id: Id<Account>,
    roles: Vec<String>,
    called: Vec<RoleCalled>,
    begins_at: Timestamp,
    until: Timestamp,
    /// None: the system.
    given_by: Option<Id<Account>>,
    given_at: Timestamp,
    /// When it was taken back before its time.
    ended_at: Option<Timestamp>,
}

impl StandInSeen {
    fn of(one: StandIn, all: &[RoleCalled]) -> Self {
        let called = all.iter().filter(|role| one.roles.contains(&role.name));
        Self {
            called: called.cloned().collect(),
            id: one.id,
            for_id: one.for_id,
            by_id: one.by_id,
            roles: one.roles,
            begins_at: one.begins_at,
            until: one.until,
            given_by: one.given_by,
            given_at: one.given_at,
            ended_at: one.ended_at,
        }
    }
}

/// What these roles are called.
async fn called(db: &Reader, names: &[String]) -> Result<Vec<RoleCalled>> {
    let all: Arc<Permissions> = db.shared()?;
    let sql = "SELECT name, title, false AS renamed FROM roka_permissions.role WHERE name = ANY ($1) ORDER BY name";
    let mut roles: Vec<RoleCalled> = db.all(sql, &[&names]).await?;
    for role in &mut roles {
        role.renamed = all.renamed(&role.name, &role.title);
    }
    Ok(roles)
}

#[derive(Deserialize, Schema)]
pub(crate) struct Whose {
    /// Of this account; the caller's own where nothing is said.
    account: Option<Id<Account>>,
}

/// The roles in which somebody may be stood in for now: the caller, or, for who gives roles everywhere, one who holds no more than he.
pub(crate) async fn roles_to_stand_in(
    db: Reader,
    Query(Whose { account }): Query<Whose>,
) -> Result<Json<Vec<RoleCalled>>> {
    let whose = account.unwrap_or(db.account()?);
    may_say_for(&db, whose).await?;
    let sql = "SELECT ARRAY(SELECT name FROM roka_permissions.role WHERE name = ANY ($1) AND NOT everything AND disabled_at IS NULL)";
    let names: Vec<String> = db.scalar(sql, &[&held_himself(&db, whose).await?]).await?;
    called(&db, &names).await.map(Json)
}

/// Of another only who gives roles everywhere says who stands in, and only of one who holds no more than he.
async fn may_say_for(db: &Reader, whose: Id<Account>) -> Result<()> {
    if whose == db.account()? {
        return Ok(());
    }
    let own = db.caller().own_reach(MANAGE_GRANTS);
    if !own.everything {
        let reason = if own.is_none() {
            "no_permission"
        } else {
            "out_of_scope"
        };
        return Err(Refusal::not_allowed(reason, MANAGE_GRANTS.name).into());
    }
    let callers: Arc<CallersOf> = db.shared()?;
    callers.no_more_than_caller(db, whose, MANAGE_GRANTS).await
}

/// Only what is his by a role he was given himself: what he has by standing in for another is not his to pass on.
async fn held_himself(db: &Reader, whose: Id<Account>) -> Result<Vec<String>> {
    let sql = "SELECT ARRAY(SELECT DISTINCT role FROM roka_permissions.held($2) WHERE account_id = $1 AND as_id IS NULL)";
    db.scalar(sql, &[&whose, &db.now()]).await
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichStandIns {
    /// Those in which this account is either of the two.
    account: Option<Id<Account>>,
    /// Those that are over as well.
    over: Option<bool>,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    around: Option<String>,
}

/// Those in which the caller is one of the two; all of them where he gives roles everywhere. The newest first.
pub(crate) async fn stand_ins(
    db: Reader,
    Query(which): Query<WhichStandIns>,
) -> Result<Json<Cut<StandInSeen>>> {
    let all = db.caller().own_reach(MANAGE_GRANTS).everything;
    let (now, me, over) = (db.now(), db.account()?, which.over == Some(true));
    let part = PartAsked {
        limit: which.limit,
        cursor: which.cursor,
        around: which.around,
    };
    let account = which.account;
    let rows = RowsOf {
        list: &format!("stand-ins {account:?} {over}"),
        kind: "",
        of: None,
        sql: "SELECT * FROM roka_permissions.stand_in WHERE ($5 OR ended_at IS NULL AND until > $1) AND ($2 OR $3 IN (for_id, by_id)) AND ($4::uuid IS NULL OR $4 IN (for_id, by_id))",
        with: &[&now, &all, &me, &account, &over],
    };
    let Cut {
        data,
        at,
        prev_cursor,
        next_cursor,
    } = db
        .part_of(rows, &part, |one: &StandIn| one.id.uuid())
        .await?;
    let names: Vec<String> = data.iter().flat_map(|one| one.roles.clone()).collect();
    let called = called(&db, &names).await?;
    Ok(Json(Cut {
        data: data
            .into_iter()
            .map(|one| StandInSeen::of(one, &called))
            .collect(),
        at,
        prev_cursor,
        next_cursor,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "GiveStandIn")]
pub(crate) struct Give {
    /// Who is to be stood in for; the caller himself where nothing is said.
    for_id: Option<Id<Account>>,
    #[form(answered_for)]
    by_id: Id<Account>,
    /// Which of his roles.
    #[check(items = 1..=50)]
    #[form(answered_for)]
    roles: Vec<String>,
    /// From when on; from now where nothing is said.
    begins_at: Option<Timestamp>,
    until: Timestamp,
}

/// Has somebody stand in for the caller, or, where he gives roles everywhere, for somebody who holds no more than he does.
pub(crate) async fn stand_in(tx: Tx, Json(input): Json<Give>) -> Result<Created<StandIn>> {
    let whose = input.for_id.unwrap_or(tx.account()?);
    may_say_for(&tx, whose).await?;
    let held = held_himself(&tx, whose).await?;
    check(
        input.roles.iter().all(|role| held.contains(role)),
        "role_not_held",
    )
    .at_field("roles")?;
    let begins = input.begins_at.unwrap_or(tx.now());
    let who = InPlaceOf {
        by: input.by_id,
        whom: whose,
    };
    let stand_in = stands(&tx, who, input.roles, begins, input.until).await?;
    told(&tx, &stand_in)?;
    Ok(Created(stand_in))
}

/// Writes it down, whoever says so.
pub(crate) async fn stands(
    tx: &Tx,
    InPlaceOf { by, whom: whose }: InPlaceOf,
    mut roles: Vec<String>,
    begins: Timestamp,
    until: Timestamp,
) -> Result<StandIn> {
    check(whose != by, "stands_in_for_himself").at_field("by_id")?;
    let begins = begins.max(tx.now());
    check(until > begins, "until_has_passed").at_field("until")?;
    roles.sort_unstable();
    roles.dedup();
    let sql = "SELECT ARRAY(SELECT id FROM roka_accounts.account WHERE id IN ($1, $2) AND kind = 'person' AND state = 'active')";
    let there: Vec<Id<Account>> = tx.scalar(sql, &[&whose, &by]).await?;
    check(there.contains(&whose), "account_unknown").at_field("for_id")?;
    check(there.contains(&by), "account_unknown").at_field("by_id")?;
    // Whoever may do everything makes another who may, till a day: nobody is it by standing in.
    let fit: bool = tx
        .scalar(
            "SELECT count(*) = cardinality($1::text[]) AND count(*) > 0 FROM roka_permissions.role WHERE name = ANY ($1) AND NOT everything",
            &[&roles],
        )
        .await?;
    check(fit, "role_not_to_stand_in").at_field("roles")?;
    let stand_in: StandIn = tx
        .one(
            "INSERT INTO roka_permissions.stand_in (id, for_id, by_id, roles, begins_at, until, given_by, given_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *",
            &[&tx.new_id::<StandIn>(), &whose, &by, &roles, &begins, &until, &tx.caller().account, &tx.now()],
        )
        .await?;
    tx.changed(rights_of(by));
    Ok(stand_in)
}

/// Either of the two takes it back, or who gives roles everywhere.
pub(crate) async fn stand_in_over(tx: Tx, Path(id): Path<Id<StandIn>>) -> Result<()> {
    let me = tx.account()?;
    let all = tx.caller().own_reach(MANAGE_GRANTS).everything;
    let sql = "SELECT * FROM roka_permissions.stand_in WHERE id = $1 AND ended_at IS NULL AND ($2 OR $3 IN (for_id, by_id))";
    let there: Option<StandIn> = tx.maybe(sql, &[&id, &all, &me]).await?;
    there.ok_or_else(Refusal::not_found)?;
    match over(&tx, id).await? {
        Some(gone) => told(&tx, &gone),
        None => Ok(()),
    }
}

/// It is over, whoever says so; none where there was none any more.
pub(crate) async fn over(tx: &Tx, id: Id<StandIn>) -> Result<Option<StandIn>> {
    let sql = "UPDATE roka_permissions.stand_in SET ended_at = $2 WHERE id = $1 AND ended_at IS NULL AND until > $2 RETURNING *";
    let gone: Option<StandIn> = tx.maybe(sql, &[&id, &tx.now()]).await?;
    if let Some(one) = &gone {
        tx.changed(rights_of(one.by_id));
    }
    Ok(gone)
}

/// All in which he is one of the two: for one who leaves.
pub(crate) async fn all_over(tx: &Tx, account: Id<Account>) -> Result<()> {
    let sql = "UPDATE roka_permissions.stand_in SET ended_at = $2 WHERE $1 IN (for_id, by_id) AND ended_at IS NULL AND until > $2 RETURNING *";
    let gone: Vec<StandIn> = tx.all(sql, &[&account, &tx.now()]).await?;
    for one in &gone {
        tx.changed(rights_of(one.by_id));
    }
    Ok(())
}

/// What he may do has changed: to be told to what he has open, and to what those have open who stand in for him.
pub(crate) async fn rights_changed(tx: &Tx, account: Id<Account>) -> Result<()> {
    let sql = "SELECT ARRAY(SELECT by_id FROM roka_permissions.stand_in WHERE for_id = $1 AND ended_at IS NULL AND until > $2)";
    let others: Vec<Id<Account>> = tx.scalar(sql, &[&account, &tx.now()]).await?;
    for one in others.into_iter().chain([account]) {
        tx.changed(rights_of(one));
    }
    Ok(())
}

/// In the audit, with both.
fn told(tx: &Tx, one: &StandIn) -> Result<()> {
    tx.about("account", one.for_id);
    tx.about("account", one.by_id);
    tx.note("stand_in", serde_json::to_value(one)?);
    Ok(())
}
