use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Cut, Grant, Id, Over, PartAsked, Permission, Reach, Reader, Record, Refusal, Result,
    RowsOf, Schema, Tx, check, refuse,
};
use roka_web::{Created, Json, Path, Query};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ADMINISTRATOR, MANAGE_GRANTS, MANAGE_ROLES, Permissions,
    pauses::{Of, end_with},
    stand_ins::rights_changed,
    store::Row,
    vouching::InOtherHands,
};

/// A role somebody holds.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct GrantRow {
    id: Id<Grant>,
    pub(crate) account_id: Id<Account>,
    role: String,
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// In the place and all within it; else in the place alone.
    pub(crate) below: bool,
    /// From when on it counts, where that was not at once.
    begins_at: Option<Timestamp>,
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

/// A grant `g` with whether it is paused, which the clock of the database is good enough for: it is only shown.
pub(crate) const SEEN: &str = "g.*, EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = g.account_id AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > now()) AND (p.role IS NULL OR (p.role, p.scope) = (g.role, g.scope) AND (p.place_kind, p.place_id) IS NOT DISTINCT FROM (g.place_kind, g.place_id))) AS paused";

impl GrantRow {
    /// As the database gives what somebody holds.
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

/// Those in the places where the caller gives roles; all of them where he does so everywhere. The newest first.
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

/// One of those he sees in the list, and when it is over too: what the audit names.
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

/// The places where somebody gives roles, for [`in_their_reach`].
pub(crate) fn places_of(reach: &Reach) -> (Vec<&str>, Vec<Uuid>) {
    let (mut kinds, mut ids) = (Vec::new(), Vec::new());
    for (kind, places) in &reach.places {
        kinds.extend(std::iter::repeat_n(kind.as_str(), places.len()));
        ids.extend(places);
    }
    (kinds, ids)
}
/// `$1`: everywhere; `$2` and `$3` the [`places_of`] a reach.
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

/// What is to be given, or taken back.
struct Asked<'a> {
    role: &'a str,
    scope: Over,
    place: Option<(&'a str, Uuid)>,
    /// In the places within too.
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

/// Refuses where the caller may not give or take this: he has to give roles there, and to hold there himself whatever is in the
/// role; where it is to count in the places within too, there as well. What he has by standing in for another is not his to hand on.
/// Only an administrator makes another. What is in the role, and
/// what he has to hold for it.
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
    // Every place it is to count in: this one, and where it counts below it, those within.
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
        // Held only by who holds every permission, those that nobody has named yet too.
        let one = Permission::new("permissions.all", "Everything");
        holds(one)?;
        return Ok((role, vec![one]));
    }
    let mut needed = vec![MANAGE_GRANTS];
    for name in &role.permissions {
        // One that the program has no more gives nothing.
        let Some(permission) = all.find(name) else {
            continue;
        };
        // Neither does one that cannot be held there.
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

/// Till when the caller may give it: no longer than the grants by which he holds what is given. None: for good.
async fn lasts(
    tx: &Tx,
    asked: &Asked<'_>,
    needed: &[Permission],
) -> Result<Option<Option<Timestamp>>> {
    let Some(me) = tx.caller().account else {
        // The system gives what the code has decided.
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
        // The longest of the grants that give it him.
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

/// Refuses where he holds what is given only till before then; none: for good.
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

/// Refuses where he holds one of these over everything only till a day: in a role it would be there for whoever has that, after it too.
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

/// Refuses a role that is not for one place: none of its permissions can be held there, or it is that of who can do everything.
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
    // From now on, where it was to have begun before.
    let begins_at = input.begins_at.filter(|at| *at > tx.now());
    let begins = begins_at.unwrap_or(tx.now());
    check(
        input.until.is_none_or(|until| until > begins),
        "until_has_passed",
    )?;
    // Nobody makes more of what he holds himself: not for longer, nor anything more.
    if tx.caller().account == Some(account) {
        return Err(Refusal::not_allowed("not_to_oneself", MANAGE_GRANTS.name).into());
    }
    no_longer(tx, &asked, &needed, input.until).await?;
    // Given anew till a day, the one that was for good is no more.
    if input.role == ADMINISTRATOR.name && input.until.is_some() {
        keep_one_administrator(tx, account).await?;
    }
    // There is one of a role in one scope: what is to begin later would take the place of what he has now, and leave him without:
    // when what is paused goes on, too.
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
    Ok(grant)
}

/// The one there is of a role in a scope ends, and this one is there from now on: whatever named the other finds it as it was.
pub(crate) async fn put(tx: &Tx, account: Id<Account>, given: &Given) -> Result<GrantRow> {
    // One after the other: of two who give him the same at once, the one who comes later takes the place of the other.
    let sql = "SELECT FROM roka_accounts.account WHERE id = $1 FOR NO KEY UPDATE";
    tx.execute(sql, &[&account]).await?;
    // A guest holds nothing, so there is nothing to give him.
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
    tx.one(
        &sql,
        &[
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
        ],
    )
    .await
}
/// How many there were: one at most.
pub(crate) async fn end_grant(tx: &Tx, account: Id<Account>, of: &Of) -> Result<u64> {
    let (kind, id) = of.place.clone().unzip();
    tx.execute(
        "UPDATE roka_permissions.grant SET ended_at = $6, ended_by = $7 WHERE account_id = $1 AND role = $2 AND scope = $3 AND place_kind IS NOT DISTINCT FROM $4 AND place_id IS NOT DISTINCT FROM $5 AND ended_at IS NULL",
        &[&account, &of.role, &of.scope, &kind, &id, &tx.now(), &tx.caller().account],
    )
    .await
}

/// Whether the caller may let somebody have again what he has till then (none: for good): as he may give it, and no longer than his.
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

/// Whether the caller may do something to what somebody has: as he may give it.
pub(crate) async fn may_give_what_was(tx: &Tx, of: &Of, below: bool) -> Result<()> {
    may_give_there(tx, &of.asked(below)).await.map(drop)
}
async fn may_give_there(tx: &Tx, asked: &Asked<'_>) -> Result<Vec<Permission>> {
    may_give(tx, asked)
        .await
        .map(|(_, needed)| needed)
        .map_err(|error| match error.refusal() {
            // He is not told that there is one he has nothing to do with.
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
    rights_changed(&tx, grant.account_id).await
}

/// Before the role of who can do everything goes from him, everywhere and for good as he has it: refused where he is the last who has
/// it so.
pub(crate) async fn keep_one_administrator(tx: &Tx, but: Id<Account>) -> Result<()> {
    // One after the other: two who take each other's away at once would leave none.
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
