use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Choice, Event, Fault, Id, Outcome, Permission, Reader, Record, Refusal, Result, Role,
    Schema, Scope, Tx, check, refuse,
};
use roka_web::{Created, Json, Path, Query};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{ADMINISTRATOR, MANAGE_GRANTS, Permissions};

/// Giving a role out of code: no matter what the caller holds, for the code has decided it.
pub trait Permit {
    /// `tx.grant(account, &MANAGER, STORE.at(store.id)).await`, or with `Scope::Everything`. One he has already he keeps.
    /// Done in the transaction where it stands, as all of these: what is asked after it in the same one (who_may) counts it.
    fn grant(
        &self,
        account: Id<Account>,
        role: &Role,
        scope: impl Into<Scope> + Send,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Takes back one role he holds in one scope, given by code or by hand (he is no longer what made it so); one he does not
    /// hold changes nothing. The last administrator keeps his role: it is refused. In the audit when one was taken.
    fn take_role(
        &self,
        account: Id<Account>,
        role: &Role,
        scope: impl Into<Scope> + Send,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Takes back every role he holds, and says which those were: for one who leaves, and may come back. Refused of the last
    /// administrator.
    fn take_all(&self, account: Id<Account>) -> impl Future<Output = Result<Vec<Given>>> + Send;
    /// Shares one record with somebody, as part of what the system does (a contract handed to whoever is to sign it): these
    /// permissions over it, until then or for good. The kind has to be shareable, the account there and the permissions some;
    /// given again, it is given anew. It stands beside what a person shared by hand, and neither takes the other's place. In the
    /// audit, and told to whoever looks at the record.
    fn share<T: roka_core::Resource>(
        &self,
        account: Id<Account>,
        id: Id<T>,
        permissions: &[Permission],
        until: Option<jiff::Timestamp>,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Takes back what the system shared of one record with somebody ([`Permit::share`]), when what made it so is over (he is
    /// no longer the one to sign it, the contract is closed); what a person shared by hand stays. In the audit.
    fn unshare<T: roka_core::Resource>(
        &self,
        account: Id<Account>,
        id: Id<T>,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Takes back all the system shared of one record, with whomever (the order is closed); what people shared by hand stays.
    /// In the audit, a line for each one it is taken back from.
    fn unshare_all<T: roka_core::Resource>(
        &self,
        id: Id<T>,
    ) -> impl Future<Output = Result<()>> + Send;
}

#[derive(Record)]
struct From {
    account_id: Id<Account>,
}

impl Permit for Tx {
    async fn grant(
        &self,
        account: Id<Account>,
        role: &Role,
        scope: impl Into<Scope> + Send,
    ) -> Result<()> {
        let all: Arc<Permissions> = self.shared()?;
        let scope = scope.into();
        if let Scope::Place { kind, .. } = &scope
            && !all.places.knows(kind)
        {
            return Err(refuse("place_unknown"));
        }
        let (scope, kind, id, below) = parts(&scope);
        let (grant, by, now, role) = (
            self.new_id::<GrantRow>(),
            self.caller().account,
            self.now(),
            role.name,
        );
        let detail = json!({"role": role, "scope": scope, "place_kind": kind, "place_id": id, "below": below});
        self.execute(
            "INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, given_by, given_at, below) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT (account_id, role, scope, place_kind, place_id) DO UPDATE SET until = NULL, below = excluded.below",
            &[&grant, &account, &role, &scope, &kind, &id, &by, &now, &below],
        )
        .await?;
        audited(self, "permissions.grant", account, detail);
        Ok(())
    }

    async fn take_role(
        &self,
        account: Id<Account>,
        role: &Role,
        scope: impl Into<Scope> + Send,
    ) -> Result<()> {
        let scope = scope.into();
        let (scope, kind, id, _) = parts(&scope);
        let role = role.name;
        let gone = self
            .execute(
                "DELETE FROM roka_permissions.grant WHERE account_id = $1 AND role = $2 AND scope = $3 AND place_kind IS NOT DISTINCT FROM $4 AND place_id IS NOT DISTINCT FROM $5",
                &[&account, &role, &scope, &kind, &id],
            )
            .await?;
        if gone > 0 {
            if role == ADMINISTRATOR.name {
                keep_one_administrator(self, account).await?;
            }
            let detail = json!({"role": role, "scope": scope, "place_kind": kind, "place_id": id});
            audited(self, "permissions.take_role", account, detail);
        }
        Ok(())
    }

    async fn share<T: roka_core::Resource>(
        &self,
        account: Id<Account>,
        id: Id<T>,
        permissions: &[Permission],
        until: Option<jiff::Timestamp>,
    ) -> Result<()> {
        if !T::SHAREABLE {
            return Err(refuse("kind_not_shareable"));
        }
        // Said at once, not when the commit finds nobody there or a share of nothing.
        check(!permissions.is_empty(), "permissions_missing")?;
        let there: bool = self
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1)",
                &[&account],
            )
            .await?;
        check(there, "account_unknown")?;
        let names: Vec<String> = permissions.iter().map(|p| p.name.to_owned()).collect();
        let (by, now) = (self.caller().account, self.now());
        let detail =
            json!({"kind": T::NAME, "record_id": id.uuid(), "permissions": names, "until": until});
        // In the transaction, where it stands: a share and a taking back in one are done in their order.
        self.execute(
            "INSERT INTO roka.share (account_id, kind, record_id, permissions, until, given_by, given_at, source) VALUES ($1, $2, $3, $4, $5, $6, $7, 'system') ON CONFLICT (account_id, kind, record_id, source) DO UPDATE SET permissions = excluded.permissions, until = excluded.until, given_by = excluded.given_by, given_at = excluded.given_at",
            &[&account, &T::NAME, &id.uuid(), &names, &until, &by, &now],
        )
        .await?;
        audited(self, "permissions.share", account, detail);
        self.changed(roka_core::Topic::of(T::NAME, id.uuid()));
        Ok(())
    }

    async fn unshare_all<T: roka_core::Resource>(&self, id: Id<T>) -> Result<()> {
        let gone: Vec<From> = self
            .all(
                "DELETE FROM roka.share WHERE kind = $1 AND record_id = $2 AND source = 'system' RETURNING account_id",
                &[&T::NAME, &id.uuid()],
            )
            .await?;
        for one in &gone {
            let detail = json!({"kind": T::NAME, "record_id": id.uuid()});
            audited(self, "permissions.unshare", one.account_id, detail);
        }
        if !gone.is_empty() {
            self.changed(roka_core::Topic::of(T::NAME, id.uuid()));
        }
        Ok(())
    }

    async fn unshare<T: roka_core::Resource>(&self, account: Id<Account>, id: Id<T>) -> Result<()> {
        let gone = self
            .execute(
                "DELETE FROM roka.share WHERE account_id = $1 AND kind = $2 AND record_id = $3 AND source = 'system'",
                &[&account, &T::NAME, &id.uuid()],
            )
            .await?;
        if gone > 0 {
            let detail = json!({"kind": T::NAME, "record_id": id.uuid()});
            audited(self, "permissions.unshare", account, detail);
            self.changed(roka_core::Topic::of(T::NAME, id.uuid()));
        }
        Ok(())
    }

    async fn take_all(&self, account: Id<Account>) -> Result<Vec<Given>> {
        Permissions::may_go(self, account).await?;
        let held: Vec<Given> = self
            .all(
                "DELETE FROM roka_permissions.grant WHERE account_id = $1 RETURNING role, scope, place_kind, place_id, below, until",
                &[&account],
            )
            .await?;
        audited(self, "permissions.take_all", account, json!({}));
        Ok(held)
    }
}

/// A line of the audit about a share, written with the commit.
fn audited(tx: &Tx, action: &'static str, account: Id<Account>, detail: serde_json::Value) {
    let (caller, now) = (tx.caller().clone(), tx.now());
    tx.with_commit(|last| {
        let mut event = Event::new(action, Outcome::Done);
        event.record = Some(("account", account.uuid()));
        event.detail = Some(detail);
        event.write(last, &caller, now);
    });
}

fn parts(scope: &Scope) -> (&'static str, Option<String>, Option<Uuid>, bool) {
    match scope {
        Scope::Everything => ("everything", None, None, true),
        Scope::Own => ("own", None, None, true),
        Scope::Place { kind, id, below } => ("place", Some(kind.clone()), Some(*id), *below),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum Over {
    Everything,
    Own,
    Place,
}

/// A role somebody holds.
#[derive(Clone, Debug, Serialize, Schema, Record)]
pub(crate) struct GrantRow {
    id: Id<GrantRow>,
    account_id: Id<Account>,
    role: String,
    scope: Over,
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// In the place and all within it; else in the place alone.
    below: bool,
    until: Option<Timestamp>,
    given_by: Option<Id<Account>>,
    given_at: Timestamp,
}

#[derive(Deserialize, Schema)]
pub(crate) struct WhichGrants {
    /// Those of this account.
    account: Option<Id<Account>>,
    /// Those of these accounts, with commas between: at most a hundred.
    accounts: Option<String>,
    /// Those in this place, with its kind.
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    after: Option<Id<GrantRow>>,
}

#[derive(Serialize, Schema)]
pub(crate) struct GrantPage {
    data: Vec<GrantRow>,
    /// The `after` of the next page; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Id<GrantRow>>,
}

const PAGE: usize = 100;

/// Those in the places where the caller gives roles; all of them where he does so everywhere. The newest first, a hundred at a time.
pub(crate) async fn grants(
    db: Reader,
    Query(which): Query<WhichGrants>,
) -> Result<Json<GrantPage>> {
    db.require_anywhere(MANAGE_GRANTS)?;
    let reach = db.reach(MANAGE_GRANTS);
    let several = which.accounts.as_deref().map(ids).transpose()?;
    let (mut kinds, mut ids) = (Vec::new(), Vec::new());
    for (kind, places) in reach.places {
        kinds.extend(std::iter::repeat_n(kind, places.len()));
        ids.extend(places);
    }
    let sql = format!(
        "SELECT * FROM roka_permissions.grant WHERE ($1 OR (place_kind, place_id) IN (SELECT * FROM unnest($2::text[], $3::uuid[]))) AND ($4::uuid IS NULL OR account_id = $4) AND ($5::text IS NULL OR place_kind = $5) AND ($6::uuid IS NULL OR place_id = $6) AND ($7::uuid IS NULL OR id < $7) AND ($8::uuid[] IS NULL OR account_id = ANY ($8)) ORDER BY id DESC LIMIT {}",
        PAGE + 1
    );
    let mut data: Vec<GrantRow> = db
        .all(
            &sql,
            &[
                &reach.everything,
                &kinds,
                &ids,
                &which.account,
                &which.place_kind,
                &which.place_id,
                &which.after,
                &several,
            ],
        )
        .await?;
    let more = data.len() > PAGE;
    data.truncate(PAGE);
    let next = data.last().filter(|_| more).map(|g| g.id);
    Ok(Json(GrantPage { data, next }))
}

/// The ids of `a,b`.
fn ids(said: &str) -> Result<Vec<Uuid>> {
    let ids: Vec<Uuid> = said
        .split(',')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| Refusal::invalid(vec![Fault::new("accounts", "invalid")]))?;
    if ids.len() > PAGE {
        return Err(Refusal::invalid(vec![Fault::new("accounts", "too_long")]).into());
    }
    Ok(ids)
}

/// A role to be given to somebody who is said elsewhere.
#[derive(Clone, Debug, Serialize, Deserialize, Schema, Record)]
pub struct Given {
    pub role: String,
    pub scope: Over,
    /// Where the scope is `place`.
    pub place_kind: Option<String>,
    pub place_id: Option<Uuid>,
    /// In the place alone, not in those within it: `false`. In all of them where nothing is said.
    pub below: Option<bool>,
    /// Till when it counts; for good where nothing is said.
    pub until: Option<Timestamp>,
}

#[derive(Deserialize, Schema)]
pub(crate) struct Give {
    account_id: Id<Account>,
    role: String,
    scope: Over,
    /// Where the scope is `place`.
    place_kind: Option<String>,
    place_id: Option<Uuid>,
    /// In the place alone, not in those within it: `false`. In all of them where nothing is said.
    below: Option<bool>,
    /// Till when it counts; for good where nothing is said.
    until: Option<Timestamp>,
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

/// Refuses where the caller may not give or take this: he has to give roles there, and to hold there himself whatever is in the
/// role; where it is to count in the places within too, there as well. Only an administrator makes another.
async fn may_give(tx: &Tx, asked: &Asked<'_>) -> Result<Vec<Permission>> {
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
        Some(at) if asked.below => all
            .places
            .within(at.place.name, at.id)
            .into_iter()
            .map(|id| at.place.at(id))
            .collect(),
        Some(at) => vec![at],
        None => Vec::new(),
    };
    let holds = |permission: Permission| -> Result<()> {
        let reach = tx.reach(permission);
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
        tx.require_everywhere(one)?;
        return Ok(vec![one]);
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
    Ok(needed)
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
    let all: Arc<Permissions> = tx.shared()?;
    let mine: Vec<Mine> = tx
        .all(
            "SELECT g.scope, g.place_kind, g.place_id, g.below, g.until, r.everything, r.permissions FROM roka_permissions.grant g JOIN roka_permissions.role r ON r.name = g.role WHERE g.account_id = $1 AND (g.until IS NULL OR g.until > $2)",
            &[&me, &tx.now()],
        )
        .await?;
    let covers = |g: &Mine| match (g.scope, asked.place) {
        (Over::Everything, _) => true,
        (Over::Place, Some((kind, id))) => {
            g.place_kind.as_deref() == Some(kind)
                && g.place_id.is_some_and(|at| {
                    if g.below {
                        all.places.within(kind, at).contains(&id)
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

/// Refuses a role that would do nothing in that place, for none of its permissions can be held there.
async fn does_something(tx: &Tx, asked: &Asked<'_>) -> Result<()> {
    let Some((kind, _)) = asked.place else {
        return Ok(());
    };
    let all: Arc<Permissions> = tx.shared()?;
    let role: InRole = tx
        .one(
            "SELECT everything, permissions FROM roka_permissions.role WHERE name = $1",
            &[&asked.role],
        )
        .await?;
    check(
        role.everything || role.permissions.is_empty() || all.any_held_in(&role.permissions, kind),
        "role_not_for_place",
    )
}

pub(crate) async fn give(tx: Tx, Json(input): Json<Give>) -> Result<Created<GrantRow>> {
    let given = Given {
        role: input.role,
        scope: input.scope,
        place_kind: input.place_kind,
        place_id: input.place_id,
        below: input.below,
        until: input.until,
    };
    let grant = given_to(&tx, input.account_id, &given).await?;
    tx.about("account", input.account_id);
    Ok(Created(grant))
}

/// Gives a role as the caller would through `POST /api/grants`, as part of something else he does (a person joins with it): refused
/// where he may not give it, or has not shown lately that it is he.
pub async fn give_as_caller(tx: &Tx, account: Id<Account>, given: &Given) -> Result<()> {
    tx.confirmed()?;
    given_to(tx, account, given).await.map(drop)
}

async fn given_to(tx: &Tx, account: Id<Account>, input: &Given) -> Result<GrantRow> {
    let place = input.place_kind.as_deref().zip(input.place_id);
    let below = input.below.unwrap_or(true);
    check(below || input.scope == Over::Place, "place_missing")?;
    let asked = Asked {
        role: &input.role,
        scope: input.scope,
        place,
        below,
    };
    let needed = may_give(tx, &asked).await?;
    does_something(tx, &asked).await?;
    check(
        input.until.is_none_or(|until| until > tx.now()),
        "until_has_passed",
    )?;
    // Nobody makes more of what he holds himself: not for longer, nor anything more.
    if tx.caller().account == Some(account) {
        return Err(Refusal::not_allowed("not_to_oneself", MANAGE_GRANTS.name).into());
    }
    let longer = match lasts(tx, &asked, &needed).await? {
        None => true,
        Some(None) => false,
        Some(Some(his)) => input.until.is_none_or(|until| until > his),
    };
    if longer {
        return Err(Refusal::not_allowed("longer_than_his", MANAGE_GRANTS.name).into());
    }
    let grant: GrantRow = tx
        .one(
            "INSERT INTO roka_permissions.grant (id, account_id, role, scope, place_kind, place_id, until, given_by, given_at, below) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) ON CONFLICT (account_id, role, scope, place_kind, place_id) DO UPDATE SET until = excluded.until, given_by = excluded.given_by, given_at = excluded.given_at, below = excluded.below RETURNING *",
            &[
                &tx.new_id::<GrantRow>(),
                &account,
                &input.role,
                &input.scope,
                &input.place_kind,
                &input.place_id,
                &input.until,
                &tx.caller().account,
                &tx.now(),
                &below,
            ],
        )
        .await?;
    tx.note("grant", serde_json::to_value(&grant)?);
    Ok(grant)
}

pub(crate) async fn take_back(tx: Tx, Path(id): Path<Id<GrantRow>>) -> Result<()> {
    let found = tx
        .maybe::<GrantRow>(
            "SELECT * FROM roka_permissions.grant WHERE id = $1 FOR UPDATE",
            &[&id],
        )
        .await?;
    // He is not told that there is one he has nothing to do with.
    let hidden = || Refusal::not_found();
    let grant = found.ok_or_else(hidden)?;
    let place = grant.place_kind.as_deref().zip(grant.place_id);
    let asked = Asked {
        role: &grant.role,
        scope: grant.scope,
        place,
        below: grant.below,
    };
    may_give(&tx, &asked)
        .await
        .map_err(|error| match error.refusal() {
            Some(no) if no.reason != "not_yours_to_give" => hidden().into(),
            Some(_) | None => error,
        })?;
    if grant.role == ADMINISTRATOR.name {
        keep_one_administrator(&tx, grant.account_id).await?;
    }
    tx.execute("DELETE FROM roka_permissions.grant WHERE id = $1", &[&id])
        .await?;
    tx.about("account", grant.account_id);
    tx.note("grant", serde_json::to_value(&grant)?);
    Ok(())
}

/// Refuses where nobody else could still do everything.
pub(crate) async fn keep_one_administrator(tx: &Tx, but: Id<Account>) -> Result<()> {
    // One after the other: two who take each other's away at once would leave none.
    tx.execute(
        "SELECT FROM roka_permissions.role WHERE name = $1 FOR UPDATE",
        &[&ADMINISTRATOR.name],
    )
    .await?;
    let another: bool = tx
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_permissions.grant g JOIN roka_accounts.account a ON a.id = g.account_id WHERE g.role = $1 AND g.scope = 'everything' AND g.until IS NULL AND g.account_id <> $2 AND a.state = 'active')",
            &[&ADMINISTRATOR.name, &but],
        )
        .await?;
    check(another, "last_administrator")
}

impl Permissions {
    /// Refuses to let the last administrator go: for who closes or disables an account, or takes back all it holds.
    pub async fn may_go(tx: &Tx, account: Id<Account>) -> Result<()> {
        let is: bool = tx
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_permissions.grant WHERE account_id = $1 AND role = $2)",
                &[&account, &ADMINISTRATOR.name],
            )
            .await?;
        if is {
            keep_one_administrator(tx, account).await
        } else {
            Ok(())
        }
    }
}
