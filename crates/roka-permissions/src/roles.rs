use std::{collections::BTreeMap, sync::Arc};

use jiff::Timestamp;
use roka_core::{
    Permission, RIGHTS_CHANGED, Reach, Reader, Record, Refusal, Result, ResultExt, Schema, Topic,
    Tx, changed, check, refuse,
};
use roka_web::{Created, Json, Path};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ADMINISTRATOR, MANAGE_GRANTS, MANAGE_ROLES, Permissions, grants::held_for_good,
    store::changed_roles, vouching::weigh_role,
};

#[derive(Serialize, Schema)]
#[schema(name = "MyPermissions")]
pub(crate) struct Mine {
    /// What he may do at all, for a page to draw its menu by. Whether he may do it with one record is said with the record.
    permissions: Vec<Reaches>,
    /// Places, by their kind: each once, however many permissions reach just these.
    places: Vec<BTreeMap<String, Vec<Uuid>>>,
    /// Another than before: what the caller may see has become another, by what was shared with him by itself too, and whatever he
    /// keeps of what he fetched is to be fetched anew. The same as in `GET /api/me`.
    sight: String,
    /// The system as a whole may only be looked at now: whatever would alter something is refused.
    only_looked_at: bool,
    /// The modules that are closed, to look at too.
    closed: Vec<String>,
}

#[derive(Serialize, Schema)]
#[schema(name = "PermissionReaches")]
struct Reaches {
    name: String,
    /// Over everything there is.
    everything: bool,
    /// Over what is his own.
    own: bool,
    /// In places: which of `places`, counted from 0.
    places: Option<usize>,
}

pub(crate) async fn mine(db: Reader) -> Result<Json<Mine>> {
    let all: Arc<Permissions> = db.shared()?;
    let held = &db.caller().held;
    let names = held.permissions(all.known.keys().copied());
    let reaches = held.reaches(&names);
    let mut places: Vec<Arc<Reach>> = Vec::new();
    let one = |(name, reach): (&str, Arc<Reach>)| Reaches {
        name: name.to_owned(),
        everything: reach.everything,
        own: reach.own,
        places: (!reach.places.is_empty()).then(|| {
            let there = places.iter().position(|p| p.places == reach.places);
            there.unwrap_or_else(|| {
                places.push(reach);
                places.len() - 1
            })
        }),
    };
    let permissions = names.into_iter().zip(reaches).map(one).collect();
    let by_kind = |reach: Arc<Reach>| {
        let each = reach.places.iter();
        each.map(|(kind, ids)| (kind.clone(), ids.clone()))
            .collect()
    };
    let within = db.within().await?;
    Ok(Json(Mine {
        permissions,
        places: places.into_iter().map(by_kind).collect(),
        sight: db.caller().sight(db.context()),
        only_looked_at: within.only_looked_at,
        closed: within.closed.iter().cloned().collect(),
    }))
}

#[derive(Serialize, Schema)]
#[schema(name = "PermissionSeen")]
pub(crate) struct Known {
    name: String,
    title: String,
    /// The kinds of places it can be held in, beside over everything.
    places: Vec<String>,
}

/// All there are, to who looks after roles; to anybody else those he holds, which are all he could hand on.
pub(crate) async fn permissions(db: Reader) -> Result<Json<Vec<Known>>> {
    let all: Arc<Permissions> = db.shared()?;
    let every = looks_after_roles(&db).is_ok();
    let held = &db.caller().held;
    let one = |p: &roka_core::Permission| Known {
        name: p.name.to_owned(),
        title: p.title.to_owned(),
        places: all
            .places
            .kinds()
            .filter(|kind| p.held_in(kind))
            .map(str::to_owned)
            .collect(),
    };
    let seen = all.known.values().filter(|p| every || held.has(p.name));
    Ok(Json(seen.map(one).collect()))
}

fn looks_after_roles(db: &Reader) -> Result<()> {
    db.require_anywhere(MANAGE_GRANTS)
        .or_else(|_| db.require_anywhere(MANAGE_ROLES))
}

#[derive(Serialize, Schema)]
pub(crate) struct RoleSeen {
    name: String,
    title: String,
    /// It was made here, or given another title than the program has for it.
    renamed: bool,
    /// All permissions there are and will be.
    everything: bool,
    permissions: Vec<String>,
    /// The program has these in it since it was changed here: they count once somebody has put them in.
    new: Vec<String>,
    disabled: bool,
    /// The kinds of places it can be given in: at least one of its permissions can be held there.
    places: Vec<String>,
    /// Those of them that are within each other: only there it is asked whether it counts below too.
    nested: Vec<String>,
    /// For the accounts of programs, not for people.
    for_programs: bool,
}

#[derive(Record)]
struct RoleRow {
    name: String,
    title: String,
    everything: bool,
    permissions: Vec<String>,
    offered: Vec<String>,
    disabled_at: Option<Timestamp>,
}

const ROLES: &str =
    "SELECT name, title, everything, permissions, offered, disabled_at FROM roka_permissions.role";

impl RoleRow {
    fn seen(self, all: &Permissions) -> RoleSeen {
        let own = all.roles.iter().find(|r| r.name == self.name);
        let has = own
            .map(|r| r.permissions)
            .unwrap_or_default()
            .iter()
            .map(|p| p.name.to_owned());
        let places: Vec<&str> = all
            .places
            .kinds()
            .filter(|kind| self.everything || all.any_held_in(&self.permissions, kind))
            .collect();
        let named = |kinds: Vec<&str>| kinds.into_iter().map(str::to_owned).collect();
        RoleSeen {
            nested: named(
                places
                    .iter()
                    .copied()
                    .filter(|kind| all.places.nests(kind))
                    .collect(),
            ),
            places: named(places),
            for_programs: own.is_some_and(|r| r.for_programs),
            new: has
                .filter(|p| !self.offered.contains(p) && !self.permissions.contains(p))
                .collect(),
            renamed: all.renamed(&self.name, &self.title),
            name: self.name,
            title: self.title,
            everything: self.everything,
            permissions: self.permissions,
            disabled: self.disabled_at.is_some(),
        }
    }
}

pub(crate) async fn roles(db: Reader) -> Result<Json<Vec<RoleSeen>>> {
    looks_after_roles(&db)?;
    let all: Arc<Permissions> = db.shared()?;
    let rows: Vec<RoleRow> = db.all(&format!("{ROLES} ORDER BY name"), &[]).await?;
    Ok(Json(rows.into_iter().map(|r| r.seen(&all)).collect()))
}

#[derive(Deserialize, Schema)]
pub(crate) struct NewRole {
    /// Small letters, digits and `_`.
    #[check(length = 1..=63)]
    name: String,
    #[check(length = 1..=100)]
    title: String,
    #[check(items = ..=1000)]
    permissions: Vec<String>,
}

pub(crate) async fn add_role(tx: Tx, Json(input): Json<NewRole>) -> Result<Created<RoleSeen>> {
    let all: Arc<Permissions> = tx.shared()?;
    may_put_in(&tx, &all, &[], &input.permissions).await?;
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    let named =
        input.name.chars().all(plain) && input.name.starts_with(|c: char| c.is_ascii_lowercase());
    check(named, "role_name_invalid").at_field("name")?;
    tx.execute(
        "INSERT INTO roka_permissions.role (name, title, permissions, edited) VALUES ($1, $2, $3, true)",
        &[&input.name, &input.title, &input.permissions],
    )
    .await
    .if_exists("role_exists")
    .at_field("name")?;
    let role = RoleRow {
        name: input.name,
        title: input.title,
        everything: false,
        permissions: input.permissions,
        offered: Vec::new(),
        disabled_at: None,
    };
    tx.note("role", role.name.clone());
    tx.note(
        "changes",
        json!({"title": [null, role.title], "permissions": [null, role.permissions]}),
    );
    kept(&tx, &role.name).await?;
    tx.with_commit(changed_roles);
    tx.changed(Topic::new(RIGHTS_CHANGED));
    Ok(Created(role.seen(&all)))
}

/// What is in it from now on, for who asks later what was.
async fn kept(tx: &Tx, name: &str) -> Result<()> {
    let sql = "INSERT INTO roka_permissions.role_was (name, since, everything, permissions, disabled) SELECT name, $2, everything, permissions, disabled_at IS NOT NULL FROM roka_permissions.role WHERE name = $1 ON CONFLICT (name, since) DO UPDATE SET permissions = excluded.permissions, disabled = excluded.disabled";
    tx.execute(sql, &[&name, &tx.now()]).await?;
    Ok(())
}

#[derive(Deserialize, Schema)]
pub(crate) struct ChangedRole {
    #[check(length = 1..=100)]
    title: String,
    #[check(items = ..=1000)]
    permissions: Vec<String>,
    /// Nobody holds anything by it any more; who had it has it again when this is taken back.
    disabled: bool,
    /// Keys, webhooks and sources, by their ids, of accounts that have the role, which stay though who made them does not hold what is
    /// put in: whoever puts it in has seen them (`passes_of_others`), and stands for them from now on.
    #[check(items = ..=1000)]
    vouches_for: Option<Vec<Uuid>>,
}

pub(crate) async fn change_role(
    tx: Tx,
    Path(name): Path<String>,
    Json(input): Json<ChangedRole>,
) -> Result<Json<RoleSeen>> {
    let all: Arc<Permissions> = tx.shared()?;
    tx.require_everywhere(MANAGE_ROLES)?;
    let before: RoleRow = tx
        .one(&format!("{ROLES} WHERE name = $1 FOR UPDATE"), &[&name])
        .await?;
    check(name != ADMINISTRATOR.name, "administrator_stays")?;
    // One that was out of use gives nobody anything: who takes it in use again puts in all there is in it, but for what the program
    // has no more, which gives nothing.
    let comes_back = before.disabled_at.is_some() && !input.disabled;
    let had = before.permissions.iter();
    let had = had.filter(|name| !comes_back || all.find(name).is_none());
    let had: Vec<&String> = had.collect();
    may_put_in(&tx, &all, &had, &input.permissions).await?;
    let put_in = input.permissions.iter();
    let put_in = put_in.filter(|name| !before.permissions.contains(name));
    let put_in = put_in.cloned().collect();
    // Whoever saves it has seen what the program has in it by now.
    let own = all.roles.iter().find(|r| r.name == name);
    let offered: Vec<&str> = own
        .map(|r| r.permissions)
        .unwrap_or_default()
        .iter()
        .map(|p| p.name)
        .collect();
    let disabled_at = input
        .disabled
        .then(|| before.disabled_at.unwrap_or(tx.now()));
    let role: RoleRow = tx
        .one(
            "UPDATE roka_permissions.role SET title = $2, permissions = $3, offered = $4, edited = true, disabled_at = $5 WHERE name = $1 RETURNING name, title, everything, permissions, offered, disabled_at",
            &[&name, &input.title, &input.permissions, &offered, &disabled_at],
        )
        .await?;
    tx.note("role", name);
    tx.note(
        "changes",
        changed([
            ("title", before.title.into(), role.title.clone().into()),
            (
                "permissions",
                before.permissions.into(),
                role.permissions.clone().into(),
            ),
            (
                "disabled",
                before.disabled_at.is_some().into(),
                role.disabled_at.is_some().into(),
            ),
        ]),
    );
    weigh_role(
        &tx,
        &role.name,
        put_in,
        &input.vouches_for.unwrap_or_default(),
    )
    .await?;
    kept(&tx, &role.name).await?;
    tx.with_commit(changed_roles);
    tx.changed(Topic::new(RIGHTS_CHANGED));
    Ok(Json(role.seen(&all)))
}

/// Nobody puts into a role what he does not hold over everything himself, for good, nor what there is not. What he has by standing in
/// for another is not his to put anywhere: who holds the role has it when that is over, and he may hold it himself.
async fn may_put_in(tx: &Tx, all: &Permissions, before: &[&String], now: &[String]) -> Result<()> {
    tx.require_everywhere(MANAGE_ROLES)?;
    let new = now.iter().filter(|name| !before.contains(name));
    let put = new.map(|name| all.find(name).ok_or_else(|| refuse("permission_unknown")));
    let put = put.collect::<Result<Vec<Permission>, _>>()?;
    let his = |one: &&Permission| tx.caller().own_reach(**one).everything;
    if let Some(not) = [MANAGE_ROLES].iter().chain(&put).find(|one| !his(one)) {
        return Err(Refusal::not_allowed("not_yours_to_give", not.name).into());
    }
    held_for_good(tx, &put).await
}
