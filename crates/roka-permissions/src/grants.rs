use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Cut, Grant, Id, Over, PartAsked, Permission, Reach, Reader, Record, Refusal, Result,
    RowsOf, Schema, Scope, Tx, check, refuse,
};
use roka_web::{Created, Json, Path, Query};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ADMINISTRATOR, MANAGE_GRANTS, MANAGE_ROLES, Permissions,
    pauses::{Of, end_with},
    stand_ins::rights_changed,
    store::Row,
    told::{self, Because, Kind, Moment, counts, scope_of},
    vouching::InOtherHands,
};

/// A role somebody holds.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct GrantRow {
    pub(crate) id: Id<Grant>,
    pub(crate) account_id: Id<Account>,
    role: String,
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// In the place and all within it; else in the place alone.
    pub(crate) below: bool,
    /// From when on it counts, where that was not at once.
    pub(crate) begins_at: Option<Timestamp>,
    pub(crate) until: Option<Timestamp>,
    given_by: Option<Id<Account>>,
    given_at: Timestamp,
    /// When it was taken back, or another took its place; left out of one that is held.
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_by: Option<Id<Account>>,
    /// It is paused: it does not count now.
    paused: bool,
}

pub(crate) const SEEN: &str = "g.*, EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = g.account_id AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > now()) AND (p.role IS NULL OR (p.role, p.scope) = (g.role, g.scope) AND (p.place_kind, p.place_id) IS NOT DISTINCT FROM (g.place_kind, g.place_id))) AS paused";

impl GrantRow {
    pub(crate) fn row(&self) -> Row {
        Row {
            grant: self.id,
            as_id: None,
            role: self.role.clone(),
            scope: self.scope.as_str().to_owned(),
            place_kind: self.place_kind.clone(),
            place_id: self.place_id,
            below: self.below,
            until: self.until,
            given_by: self.given_by,
        }
    }
    pub(crate) fn of(&self) -> Of {
        Of {
            role: self.role.clone(),
            scope: self.scope,
            place: self.place_kind.clone().zip(self.place_id),
        }
    }
    pub(crate) fn over(&self) -> Scope {
        scope_of(self.scope, self.of().place, self.below)
    }
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichGrants {
    /// Those of this account.
    account: Option<Id<Account>>,
    /// Those of these accounts, with commas between: at most a hundred.
    #[check(items = ..=100)]
    accounts: Option<Vec<Id<Account>>>,
    /// Those in this place, with its kind.
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    around: Option<String>,
}

pub(crate) async fn grants(
    db: Reader,
    Query(which): Query<WhichGrants>,
) -> Result<Json<Cut<GrantRow>>> {
    db.require_anywhere(MANAGE_GRANTS)?;
    let reach = db.reach(MANAGE_GRANTS);
    let (kinds, ids) = places_of(&reach);
    let WhichGrants {
        account,
        accounts,
        place_kind,
        place_id,
        limit,
        cursor,
        around,
    } = which;
    let part = PartAsked {
        limit,
        cursor,
        around,
    };
    let sql = format!(
        "SELECT {SEEN} FROM roka_permissions.grant g WHERE ended_at IS NULL AND {} AND ($4::uuid IS NULL OR account_id = $4) AND ($5::text IS NULL OR place_kind = $5) AND ($6::uuid IS NULL OR place_id = $6) AND ($7::uuid[] IS NULL OR account_id = ANY ($7))",
        in_their_reach(),
    );
    let rows = RowsOf {
        list: &format!("grants {account:?} {accounts:?} {place_kind:?} {place_id:?}"),
        kind: "",
        of: None,
        sql: &sql,
        with: &[
            &reach.everything,
            &kinds,
            &ids,
            &account,
            &place_kind,
            &place_id,
            &accounts,
        ],
    };
    db.part_of(rows, &part, |one: &GrantRow| one.id.uuid())
        .await
        .map(Json)
}

pub(crate) async fn grant(db: Reader, Path(id): Path<Id<Grant>>) -> Result<Json<GrantRow>> {
    db.require_anywhere(MANAGE_GRANTS)?;
    let reach = db.reach(MANAGE_GRANTS);
    let (kinds, ids) = places_of(&reach);
    let sql = format!(
        "SELECT {SEEN} FROM roka_permissions.grant g WHERE {} AND id = $4",
        in_their_reach()
    );
    let with: [&(dyn roka_core::__private::ToSql + Sync); 4] =
        [&reach.everything, &kinds, &ids, &id];
    let grant: Option<GrantRow> = db.maybe(&sql, &with).await?;
    Ok(Json(grant.ok_or_else(Refusal::not_found)?))
}

pub(crate) fn places_of(reach: &Reach) -> (Vec<&str>, Vec<Uuid>) {
    let (mut kinds, mut ids) = (Vec::new(), Vec::new());
    for (kind, places) in &reach.places {
        kinds.extend(std::iter::repeat_n(kind.as_str(), places.len()));
        ids.extend(places);
    }
    (kinds, ids)
}
pub(crate) fn in_their_reach() -> &'static str {
    "($1 OR (place_kind, place_id) IN (SELECT * FROM unnest($2::text[], $3::uuid[])))"
}

/// A role to be given to somebody who is said elsewhere.
#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
#[schema(name = "GivenRole")]
pub struct Given {
    #[form(answered_for)]
    pub role: String,
    #[form(answered_for)]
    pub scope: Over,
    /// Where the scope is `place`.
    pub place_kind: Option<String>,
    #[form(answered_for)]
    pub place_id: Option<Uuid>,
    /// In the place alone, not in those within it: `false`. In all of them where nothing is said.
    pub below: Option<bool>,
    /// From when on it counts; at once where nothing is said.
    pub begins_at: Option<Timestamp>,
    /// Till when it counts; for good where nothing is said.
    pub until: Option<Timestamp>,
}

#[derive(Deserialize, Schema)]
#[schema(name = "GiveRole")]
pub(crate) struct Give {
    account_id: Id<Account>,
    #[form(answered_for)]
    role: String,
    #[form(answered_for)]
    scope: Over,
    /// Where the scope is `place`.
    place_kind: Option<String>,
    #[form(answered_for)]
    place_id: Option<Uuid>,
    /// In the place alone, not in those within it: `false`. In all of them where nothing is said.
    below: Option<bool>,
    /// From when on it counts; at once where nothing is said.
    begins_at: Option<Timestamp>,
    /// Till when it counts; for good where nothing is said.
    until: Option<Timestamp>,
    /// Keys, webhooks and sources of the account, by their ids, which stay though who made them does not hold all this: the giver
    /// has seen them (`passes_of_others`), and stands for them from now on.
    #[check(items = ..=1000)]
    vouches_for: Option<Vec<Uuid>>,
}

#[derive(Record)]
struct InRole {
    everything: bool,
    permissions: Vec<String>,
}

struct Asked<'a> {
    role: &'a str,
    scope: Over,
    place: Option<(&'a str, Uuid)>,
    below: bool,
}

impl Of {
    fn asked(&self, below: bool) -> Asked<'_> {
        let place = self.place.as_ref();
        Asked {
            role: &self.role,
            scope: self.scope,
            place: place.map(|(kind, id)| (kind.as_str(), *id)),
            below,
        }
    }
}

async fn may_give(tx: &Tx, asked: &Asked<'_>) -> Result<(InRole, Vec<Permission>)> {
    let all: Arc<Permissions> = tx.shared()?;
    let place = match (asked.scope, asked.place) {
        (Over::Place, Some((kind, id))) => {
            let known = all
                .places
                .named(kind)
                .ok_or_else(|| refuse("place_unknown"))?;
            Some(known.at(id))
        }
        (Over::Place, None) => return Err(refuse("place_missing")),
        (Over::Everything | Over::Own, Some(_)) => return Err(refuse("place_not_wanted")),
        (Over::Everything | Over::Own, None) => None,
    };
    let reached: Vec<_> = match place {
        Some(at) if asked.below => tx
            .trees()
            .await?
            .within(at.place.name, at.id)
            .into_iter()
            .map(|id| at.place.at(id))
            .collect(),
        Some(at) => vec![at],
        None => Vec::new(),
    };
    let holds = |permission: Permission| -> Result<()> {
        let reach = tx.caller().own_reach(permission);
        let covered = match place {
            None => reach.everything,
            Some(_) => reached.iter().all(|at| reach.covers(*at)),
        };
        if covered {
            Ok(())
        } else {
            Err(Refusal::not_allowed("not_yours_to_give", permission.name).into())
        }
    };
    match place {
        Some(at) => tx.require(MANAGE_GRANTS, at)?,
        None => tx.require_everywhere(MANAGE_GRANTS)?,
    }
    holds(MANAGE_GRANTS)?;
    let role: InRole = tx
        .maybe(
            "SELECT everything, permissions FROM roka_permissions.role WHERE name = $1",
            &[&asked.role],
        )
        .await?
        .ok_or_else(|| refuse("role_unknown"))?;
    if role.everything {
        let one = Permission::new("permissions.all", "Everything");
        holds(one)?;
        return Ok((role, vec![one]));
    }
    let mut needed = vec![MANAGE_GRANTS];
    for name in &role.permissions {
        let Some(permission) = all.find(name) else {
            continue;
        };
        if place.is_some_and(|at| !permission.held_in(at.place.name)) {
            continue;
        }
        holds(permission)?;
        needed.push(permission);
    }
    Ok((role, needed))
}

#[derive(Record)]
struct Mine {
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    below: bool,
    until: Option<Timestamp>,
    everything: bool,
    permissions: Vec<String>,
}

async fn lasts(
    tx: &Tx,
    asked: &Asked<'_>,
    needed: &[Permission],
) -> Result<Option<Option<Timestamp>>> {
    let Some(me) = tx.caller().account else {
        return Ok(Some(None));
    };
    let mine: Vec<Mine> = tx
        .all(
            "SELECT g.scope, g.place_kind, g.place_id, g.below, g.until, r.everything, r.permissions FROM roka_permissions.held($2) g JOIN roka_permissions.role r ON r.name = g.role AND r.disabled_at IS NULL WHERE g.account_id = $1 AND g.as_id IS NULL",
            &[&me, &tx.now()],
        )
        .await?;
    let trees = tx.trees().await?;
    let covers = |g: &Mine| match (g.scope, asked.place) {
        (Over::Everything, _) => true,
        (Over::Place, Some((kind, id))) => {
            g.place_kind.as_deref() == Some(kind)
                && g.place_id.is_some_and(|at| {
                    if g.below {
                        trees.within(kind, at).contains(&id)
                    } else {
                        at == id && !asked.below
                    }
                })
        }
        (Over::Place | Over::Own, _) => false,
    };
    let mut least: Option<Option<Timestamp>> = Some(None);
    for permission in needed {
        let holding = mine.iter().filter(|g| {
            covers(g) && (g.everything || g.permissions.iter().any(|p| p == permission.name))
        });
        let longest = holding.fold(None, |most: Option<Option<Timestamp>>, g| {
            match (most, g.until) {
                (None, until) => Some(until),
                (Some(None), _) | (_, None) => Some(None),
                (Some(Some(a)), Some(b)) => Some(Some(a.max(b))),
            }
        });
        let Some(longest) = longest else {
            return Ok(None);
        };
        least = match (least, longest) {
            (Some(None), l) => Some(l),
            (Some(Some(a)), None) => Some(Some(a)),
            (Some(Some(a)), Some(b)) => Some(Some(a.min(b))),
            (None, _) => None,
        };
    }
    Ok(least)
}

async fn no_longer(
    tx: &Tx,
    asked: &Asked<'_>,
    needed: &[Permission],
    until: Option<Timestamp>,
) -> Result<()> {
    let longer = match lasts(tx, asked, needed).await? {
        None => true,
        Some(None) => false,
        Some(Some(his)) => until.is_none_or(|until| until > his),
    };
    if longer {
        return Err(Refusal::not_allowed("longer_than_his", MANAGE_GRANTS.name).into());
    }
    Ok(())
}

pub(crate) async fn held_for_good(tx: &Tx, permissions: &[Permission]) -> Result<()> {
    let everywhere = Asked {
        role: "",
        scope: Over::Everything,
        place: None,
        below: true,
    };
    if lasts(tx, &everywhere, permissions).await? == Some(None) {
        return Ok(());
    }
    Err(Refusal::not_allowed("longer_than_his", MANAGE_ROLES.name).into())
}

fn for_place(all: &Permissions, asked: &Asked<'_>, role: &InRole) -> Result<()> {
    let Some((kind, _)) = asked.place else {
        return Ok(());
    };
    let there = role.permissions.is_empty() || all.any_held_in(&role.permissions, kind);
    check(!role.everything && there, "role_not_for_place")
}

pub(crate) async fn give(tx: Tx, Json(input): Json<Give>) -> Result<Created<GrantRow>> {
    let given = Given {
        role: input.role,
        scope: input.scope,
        place_kind: input.place_kind,
        place_id: input.place_id,
        below: input.below,
        begins_at: input.begins_at,
        until: input.until,
    };
    let grant = given_to(
        &tx,
        input.account_id,
        &given,
        &input.vouches_for.unwrap_or_default(),
    )
    .await?;
    tx.about("account", input.account_id);
    tx.note("grant", serde_json::to_value(&grant)?);
    Ok(Created(grant))
}

/// Gives a role as the caller would through `POST /api/grants`, as part of something else he does (a person joins with it): refused
/// where he may not give it, or has not shown lately that it is he.
pub async fn give_as_caller(tx: &Tx, account: Id<Account>, given: &Given) -> Result<()> {
    tx.confirmed()?;
    let grant = given_to(tx, account, given, &[]).await?;
    tx.note_one_of("grants", serde_json::to_value(&grant)?);
    Ok(())
}

async fn given_to(
    tx: &Tx,
    account: Id<Account>,
    input: &Given,
    vouches_for: &[Uuid],
) -> Result<GrantRow> {
    let place = input.place_kind.as_deref().zip(input.place_id);
    let below = input.below.unwrap_or(true);
    check(below || input.scope == Over::Place, "place_missing")?;
    let asked = Asked {
        role: &input.role,
        scope: input.scope,
        place,
        below,
    };
    let (role, needed) = may_give(tx, &asked).await?;
    for_place(&*tx.shared::<Permissions>()?, &asked, &role)?;
    let begins_at = input.begins_at.filter(|at| *at > tx.now());
    let begins = begins_at.unwrap_or(tx.now());
    check(
        input.until.is_none_or(|until| until > begins),
        "until_has_passed",
    )?;
    if tx.caller().account == Some(account) {
        return Err(Refusal::not_allowed("not_to_oneself", MANAGE_GRANTS.name).into());
    }
    no_longer(tx, &asked, &needed, input.until).await?;
    if input.role == ADMINISTRATOR.name && input.until.is_some() {
        keep_one_administrator(tx, account).await?;
    }
    if begins_at.is_some() {
        let sql = "SELECT EXISTS (SELECT FROM roka_permissions.grant WHERE ended_at IS NULL AND (begins_at IS NULL OR begins_at <= $1) AND (until IS NULL OR until > $1) AND account_id = $2 AND role = $3 AND scope = $4 AND place_kind IS NOT DISTINCT FROM $5 AND place_id IS NOT DISTINCT FROM $6)";
        let has: bool = tx
            .scalar(
                sql,
                &[
                    &tx.now(),
                    &account,
                    &input.role,
                    &input.scope,
                    &input.place_kind,
                    &input.place_id,
                ],
            )
            .await?;
        check(!has, "held_already")?;
    }
    let in_other_hands = InOtherHands::of(tx, account).await?;
    let grant = put(
        tx,
        account,
        &Given {
            begins_at,
            ..input.clone()
        },
    )
    .await?;
    in_other_hands.weigh(tx, &grant, vouches_for).await?;
    rights_changed(tx, account).await?;
    if grant.begins_at.is_none() {
        told::grant(tx, &grant, Because::GrantBegan).await?;
    }
    Ok(grant)
}

pub(crate) async fn put(tx: &Tx, account: Id<Account>, given: &Given) -> Result<GrantRow> {
    let sql = "SELECT FROM roka_accounts.account WHERE id = $1 FOR NO KEY UPDATE";
    tx.execute(sql, &[&account]).await?;
    let sql = "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND kind = 'guest')";
    let guest: bool = tx.scalar(sql, &[&account]).await?;
    check(!guest, "account_unknown")?;
    let of = Of {
        role: given.role.clone(),
        scope: given.scope,
        place: given.place_kind.clone().zip(given.place_id),
    };
    end_grant(tx, account, &of).await?;
    let sql = format!(
        "INSERT INTO roka_permissions.grant AS g (id, account_id, role, scope, place_kind, place_id, until, given_by, given_at, below, begins_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING {SEEN}"
    );
    let with: [&(dyn roka_core::__private::ToSql + Sync); 11] = [
        &tx.new_id::<Grant>(),
        &account,
        &given.role,
        &given.scope,
        &given.place_kind,
        &given.place_id,
        &given.until,
        &tx.caller().account,
        &tx.now(),
        &given.below.unwrap_or(true),
        &given.begins_at,
    ];
    let grant: GrantRow = tx.one(&sql, &with).await?;
    let which = (Kind::Grant, grant.id.uuid());
    Moment::wait(tx, which, grant.begins_at, grant.until)?;
    Ok(grant)
}
pub(crate) async fn end_grant(tx: &Tx, account: Id<Account>, of: &Of) -> Result<Option<GrantRow>> {
    let (kind, id) = of.place.clone().unzip();
    let sql = format!(
        "UPDATE roka_permissions.grant AS g SET ended_at = $6, ended_by = $7 WHERE account_id = $1 AND role = $2 AND scope = $3 AND place_kind IS NOT DISTINCT FROM $4 AND place_id IS NOT DISTINCT FROM $5 AND ended_at IS NULL RETURNING {SEEN}"
    );
    let (now, by) = (tx.now(), tx.caller().account);
    let with: [&(dyn roka_core::__private::ToSql + Sync); 7] =
        [&account, &of.role, &of.scope, &kind, &id, &now, &by];
    tx.maybe(&sql, &with).await
}

pub(crate) async fn may_give_again(
    tx: &Tx,
    of: &Of,
    below: bool,
    until: Option<Timestamp>,
) -> Result<()> {
    let asked = of.asked(below);
    let needed = may_give_there(tx, &asked).await?;
    no_longer(tx, &asked, &needed, until).await
}

pub(crate) async fn may_give_what_was(tx: &Tx, of: &Of, below: bool) -> Result<()> {
    may_give_there(tx, &of.asked(below)).await.map(drop)
}
async fn may_give_there(tx: &Tx, asked: &Asked<'_>) -> Result<Vec<Permission>> {
    may_give(tx, asked)
        .await
        .map(|(_, needed)| needed)
        .map_err(|error| match error.refusal() {
            Some(no) if no.reason != "not_yours_to_give" => Refusal::not_found().into(),
            Some(_) | None => error,
        })
}

pub(crate) async fn take_back(tx: Tx, Path(id): Path<Id<Grant>>) -> Result<()> {
    let sql = format!(
        "SELECT {SEEN} FROM roka_permissions.grant g WHERE id = $1 AND ended_at IS NULL FOR UPDATE"
    );
    let found: Option<GrantRow> = tx.maybe(&sql, &[&id]).await?;
    let grant = found.ok_or_else(Refusal::not_found)?;
    let of = grant.of();
    may_give_what_was(&tx, &of, grant.below).await?;
    if grant.role == ADMINISTRATOR.name && grant.scope == Over::Everything && grant.until.is_none()
    {
        keep_one_administrator(&tx, grant.account_id).await?;
    }
    end_grant(&tx, grant.account_id, &of).await?;
    end_with(&tx, grant.account_id, Some(&of)).await?;
    tx.about("account", grant.account_id);
    tx.note("grant", serde_json::to_value(&grant)?);
    rights_changed(&tx, grant.account_id).await?;
    if counts(grant.begins_at, grant.until, tx.now()) {
        told::grant(&tx, &grant, Because::GrantEnded).await?;
    }
    Ok(())
}

pub(crate) async fn keep_one_administrator(tx: &Tx, but: Id<Account>) -> Result<()> {
    tx.execute(
        "SELECT FROM roka_permissions.role WHERE name = $1 FOR UPDATE",
        &[&ADMINISTRATOR.name],
    )
    .await?;
    let last = Permissions::last_administrator(tx).await?;
    check(last != Some(but), "last_administrator")
}

#[derive(Record)]
struct Administers {
    account_id: Id<Account>,
}

impl Permissions {
    /// Refuses to let the last administrator go: for who closes or disables an account, or takes back all it holds.
    pub async fn may_go(tx: &Tx, account: Id<Account>) -> Result<()> {
        keep_one_administrator(tx, account).await
    }

    /// The one who alone can do everything, everywhere and for good: nobody where two or more can.
    pub async fn last_administrator(db: &Reader) -> Result<Option<Id<Account>>> {
        let two: Vec<Administers> = db
            .all(
                "SELECT DISTINCT g.account_id FROM roka_permissions.grant g JOIN roka_accounts.account a ON a.id = g.account_id WHERE g.role = $1 AND g.scope = 'everything' AND (g.begins_at IS NULL OR g.begins_at <= $2) AND g.until IS NULL AND g.ended_at IS NULL AND a.state = 'active' AND NOT EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = g.account_id AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > $2) AND (p.role IS NULL OR (p.role, p.scope) = (g.role, g.scope))) LIMIT 2",
                &[&ADMINISTRATOR.name, &db.now()],
            )
            .await?;
        Ok(match two.as_slice() {
            [only] => Some(only.account_id),
            _ => None,
        })
    }
}
