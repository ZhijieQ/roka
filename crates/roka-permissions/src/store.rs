use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use jiff::Timestamp;
use roka_core::{
    Account, Action, Caller, Context, Grant, Held, Id, InMemory, Marks, Memory, Permission, Places,
    Record, Result, Rights, Role, RoleNow, Scope, StandsFor, Trees, Tx,
};
use roka_database::Pool;
use roka_tasks::Enqueue as _;
use serde::{Deserialize, Serialize};
use tokio_postgres::types::Json;
use uuid::Uuid;

use crate::{ADMINISTRATOR, told::Brought};

pub(crate) type Roles = HashMap<String, InUse>;

#[derive(Clone)]
pub(crate) struct InUse {
    role: Arc<RoleNow>,
    placed: BTreeMap<&'static str, Arc<RoleNow>>,
}

impl InUse {
    pub(crate) fn permissions(&self) -> impl Iterator<Item = &String> {
        self.role.permissions.iter()
    }
}

#[derive(Record)]
struct WasThere {
    was_there: bool,
}

/// A role the program comes with: as one module brings it, with what others put into it.
#[derive(Clone, Debug)]
pub struct Offered {
    pub name: &'static str,
    pub title: &'static str,
    pub permissions: Vec<Permission>,
    pub for_programs: bool,
}
impl From<Role> for Offered {
    fn from(role: Role) -> Self {
        Self {
            name: role.name,
            title: role.title,
            permissions: role.permissions.to_vec(),
            for_programs: role.for_programs,
        }
    }
}

/// What this system has of permissions, roles and places, and the roles as they are now.
pub struct Permissions {
    pub(crate) known: BTreeMap<&'static str, Permission>,
    pub(crate) roles: Vec<Offered>,
    pub(crate) places: Arc<Places>,
    pub(crate) shareable: Vec<roka_web::Shareable>,
    now: InMemory<Roles>,
}

pub(crate) type Shared = BTreeMap<String, String>;

fn shared(those: &str) -> String {
    format!(
        "(SELECT coalesce(json_object_agg(p, which), '{{}}') FROM (SELECT p, sum(hashtextextended(kind || record_id, 0))::text AS which FROM roka.share, unnest(permissions) p WHERE {those} GROUP BY p) its)"
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Row {
    pub(crate) grant: Id<Grant>,
    pub(crate) as_id: Option<Uuid>,
    pub(crate) role: String,
    pub(crate) scope: String,
    pub(crate) place_kind: Option<String>,
    pub(crate) place_id: Option<Uuid>,
    pub(crate) below: bool,
    pub(crate) until: Option<Timestamp>,
    pub(crate) given_by: Option<Id<Account>>,
}

pub(crate) const ROWS: &str = "json_agg(json_build_array(grant_id, as_id, role, scope, place_kind, place_id, below, until, given_by))";

impl Permissions {
    /// Of all there are.
    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.known.keys().copied()
    }

    pub fn new(
        known: impl IntoIterator<Item = Permission>,
        mut roles: Vec<Offered>,
        places: Arc<Places>,
        shareable: Vec<roka_web::Shareable>,
    ) -> Self {
        let mut all: BTreeMap<_, _> = known.into_iter().map(|p| (p.name, p)).collect();
        for role in &roles {
            all.extend(role.permissions.iter().map(|p| (p.name, *p)));
        }
        roles.push(ADMINISTRATOR.into());
        Self {
            known: all,
            roles,
            places,
            shareable,
            now: InMemory::default(),
        }
    }

    /// The names of all there are.
    pub fn known(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.known.keys().copied()
    }
    /// The roles the program comes with, [`ADMINISTRATOR`] last: he may do everything, so nothing is listed with him.
    pub fn offered(&self) -> impl Iterator<Item = &Offered> {
        self.roles.iter()
    }
    /// Whether a role is called otherwise than the program calls it: it was made here, or given another title.
    pub fn renamed(&self, role: &str, title: &str) -> bool {
        !self
            .offered()
            .any(|one| one.name == role && one.title == title)
    }
    /// The permission of this name.
    pub fn find(&self, name: &str) -> Option<Permission> {
        self.known.get(name).copied()
    }

    pub(crate) fn any_held_in(&self, permissions: &[String], kind: &str) -> bool {
        permissions
            .iter()
            .filter_map(|name| self.find(name))
            .any(|p| p.held_in(kind))
    }

    /// Brings the roles the program comes with into the database: one nobody has changed is as the program has it; what is new in one
    /// that was changed is left for a person to take in.
    pub async fn bring_up_to_date(&self, cx: &Context) -> Result<()> {
        let caller = Caller::system("permissions.roles_brought");
        let action = Action::new("permissions.roles_brought");
        cx.transaction(
            &caller,
            &action,
            |tx| async move { self.brought(&tx).await },
        )
        .await
    }
    async fn brought(&self, tx: &Tx) -> Result<()> {
        for role in self.offered() {
            let permissions: Vec<&str> = role.permissions.iter().map(|p| p.name).collect();
            let everything = role.name == ADMINISTRATOR.name;
            let was_there: Option<WasThere> = tx
                .maybe(
                    "INSERT INTO roka_permissions.role AS r (name, title, everything, permissions, offered) VALUES ($1, $2, $3, $4, $4) ON CONFLICT (name) DO UPDATE SET title = excluded.title, permissions = excluded.permissions, offered = excluded.offered WHERE NOT r.edited AND (r.title, r.permissions) IS DISTINCT FROM (excluded.title, excluded.permissions) RETURNING xmax <> 0 AS was_there",
                    &[&role.name, &role.title, &everything, &permissions],
                )
                .await?;
            let Some(WasThere { was_there }) = was_there else {
                continue;
            };
            if was_there {
                let role = role.name.to_owned();
                tx.enqueue(Brought { role })?;
            }
        }
        tx.execute(
            "INSERT INTO roka_permissions.role_was (name, since, everything, permissions, disabled)
             SELECT r.name, now(), r.everything, r.permissions, r.disabled_at IS NOT NULL FROM roka_permissions.role r
             LEFT JOIN LATERAL (SELECT * FROM roka_permissions.role_was w WHERE w.name = r.name ORDER BY w.since DESC LIMIT 1) last ON true
             WHERE (r.everything, r.permissions, r.disabled_at IS NOT NULL) IS DISTINCT FROM (last.everything, last.permissions, last.disabled)
             ON CONFLICT (name, since) DO NOTHING",
            &[],
        )
        .await?;
        Ok(())
    }

    /// What somebody holds, as three columns to stand in another's statement: `account` and `now` are SQL that give his id and
    /// the moment. [`Permissions::held_in`] reads them.
    pub fn columns(account: &str, now: &str) -> String {
        let is_stopped = crate::is_stopped(account, now);
        let shared = shared(&format!(
            "account_id = {account} AND (until IS NULL OR until > {now}) AND NOT {is_stopped}"
        ));
        Self::those(account, now, "", &shared)
    }
    pub(crate) fn columns_of(role: &str, account: &str, now: &str) -> String {
        Self::those(account, now, &format!(" AND role = {role}"), "'{}'::json")
    }
    fn those(account: &str, now: &str, only: &str, shared: &str) -> String {
        format!(
            "{} AS marks,
 (SELECT coalesce({ROWS}, '[]') FROM roka_permissions.held({now}) WHERE account_id = {account}{only}) AS grants,
 {shared} AS shared",
            Marks::COLUMN
        )
    }

    /// Whoever gives him a role, or changes what is in one of his, waits until this is done.
    pub async fn holds_no_more_meanwhile(tx: &Tx, account: Id<Account>) -> Result<()> {
        let sql = "SELECT FROM roka_accounts.account WHERE id = $1 FOR NO KEY UPDATE";
        tx.execute(sql, &[&account]).await?;
        let sql = "SELECT FROM roka_permissions.role WHERE name IN (SELECT role FROM roka_permissions.grant WHERE account_id = $1 AND ended_at IS NULL) ORDER BY name FOR KEY SHARE";
        tx.execute(sql, &[&account]).await?;
        Ok(())
    }

    /// What he holds and will hold unless somebody takes it from him: whatever of it is paused, to begin, or in a role out of use.
    /// Without what he has by the roles named in `but`.
    pub async fn sooner_or_later(
        &self,
        db: &roka_core::Reader,
        account: Id<Account>,
        but: &[String],
    ) -> Result<Held> {
        let parts = Self::parts_to_come(db, account, but).await?;
        let rows = parts.into_iter().flat_map(|part| part.grants.0);
        let places = Arc::new(self.places.read_in(db).await?);
        let roles = self.all_roles_in(db, true).await?;
        Ok(held_with(&roles, places, rows.collect(), Shared::new()))
    }

    /// Whether all that `one` holds or will, the `other` holds now by grants of his own that end no earlier.
    pub async fn lasts_as_long(
        &self,
        db: &roka_core::Reader,
        other: Id<Account>,
        one: Id<Account>,
        but: &[String],
    ) -> Result<bool> {
        let sql = format!(
            "SELECT until, {ROWS} AS grants FROM roka_permissions.held($2) WHERE account_id = $1 AND as_id IS NULL GROUP BY until"
        );
        let own: Vec<Part> = db.all(&sql, &[&other, &db.now()]).await?;
        if own.iter().all(|part| part.until.is_none()) {
            return Ok(true);
        }
        let places = Arc::new(self.places.read_in(db).await?);
        let (in_use, all) = (self.roles_in(db).await?, self.all_roles_in(db, true).await?);
        let parts = Self::parts_to_come(db, one, but).await?;
        Ok(parts.into_iter().all(|part| {
            let own = own.iter().filter(|own| own.lasts(part.until));
            let own = own.flat_map(|part| part.grants.0.iter().cloned()).collect();
            let own = held_with(&in_use, places.clone(), own, Shared::new());
            own.outranks(&held_with(
                &all,
                places.clone(),
                part.grants.0,
                Shared::new(),
            ))
        }))
    }

    pub(crate) async fn till_then(
        &self,
        db: &roka_core::Reader,
        account: Id<Account>,
        (kind, record): (&str, Uuid),
        until: Option<Timestamp>,
    ) -> Result<Caller> {
        let sql = format!(
            "SELECT (SELECT coalesce({ROWS}, '[]')
               FROM roka_permissions.held($2) WHERE account_id = $1 AND as_id IS NULL AND (until IS NULL OR until >= $5)) AS grants,
             {} AS shared",
            shared("account_id = $1 AND kind = $3 AND record_id = $4 AND (until IS NULL OR until >= $5)")
        );
        let holds: Holds = db
            .one(&sql, &[&account, &db.now(), &kind, &record, &until])
            .await?;
        let places = Arc::new(self.places.read_in(db).await?);
        Ok(Caller {
            account: Some(account),
            held: holds.with(&self.roles_in(db).await?, places)?,
            ..Caller::default()
        })
    }

    pub(crate) async fn parts_to_come(
        db: &roka_core::Reader,
        account: Id<Account>,
        but: &[String],
    ) -> Result<Vec<Part>> {
        let sql = "SELECT least(g.until, whose.until) AS until, json_agg(json_build_array(g.id, whose.as_id, g.role, g.scope, g.place_kind, g.place_id, g.below, least(g.until, whose.until), g.given_by)) AS grants
             FROM (SELECT $1::uuid AS account_id, NULL::uuid AS as_id, NULL::text[] AS roles, NULL::timestamptz AS until
               UNION ALL SELECT for_id, for_id, roles, until FROM roka_permissions.stand_in WHERE by_id = $1 AND ended_at IS NULL AND until > $2) whose
             JOIN roka_permissions.grant g ON g.account_id = whose.account_id AND (whose.roles IS NULL OR g.role = ANY (whose.roles))
             WHERE g.ended_at IS NULL AND (g.until IS NULL OR g.until > $2) AND g.role <> ALL ($3) GROUP BY 1";
        db.all(sql, &[&account, &db.now(), &but]).await
    }

    /// What he holds, out of the [`Permissions::columns`] of a row from `at` on, with the marks that stood in the database then. What
    /// roles let one do and which place is within which is in memory, and counts only as it stood in the database with that row.
    pub async fn held_in(
        &self,
        pool: &Pool,
        row: &tokio_postgres::Row,
        at: usize,
    ) -> Result<(Held, Marks)> {
        let marks = Marks::read(row, at)?;
        let (Json(grants), Json(shared)): (Json<Vec<Row>>, Json<Shared>) =
            (row.try_get(at + 1)?, row.try_get(at + 2)?);
        if grants.is_empty() && shared.is_empty() {
            return Ok((Held::default(), marks));
        }
        let roles = self.as_marked(marks.of(Memory::Roles), pool).await?;
        let trees = self.places.as_marked(marks.of(Memory::Places), pool);
        Ok((held_with(&roles, trees.await?, grants, shared), marks))
    }

    /// What every person whose account is active holds now, and those he stands in for, as this transaction sees it: without what was
    /// shared with him, which is of a record and not of a place.
    pub async fn rights(&self, db: &roka_core::Reader) -> Result<Rights> {
        let sql = format!(
            "WITH its (at) AS (
               SELECT unnest(ARRAY[begins_at, until]) FROM roka_permissions.grant WHERE ended_at IS NULL
               UNION ALL SELECT until FROM roka_permissions.pause WHERE ended_at IS NULL
               UNION ALL SELECT unnest(ARRAY[begins_at, until]) FROM roka_permissions.stand_in WHERE ended_at IS NULL)
             SELECT (SELECT max(at) FROM its WHERE at <= $1) AS since, (SELECT min(at) FROM its WHERE at > $1) AS until,
               (SELECT coalesce(json_agg(json_build_array(account_id, grants) ORDER BY account_id), '[]') FROM (
                  SELECT h.account_id, {ROWS} AS grants FROM (SELECT * FROM roka_permissions.held($1)) h
                  JOIN roka_accounts.account a ON a.id = h.account_id WHERE a.state = 'active' AND a.kind = 'person'
                  GROUP BY 1) his) AS people"
        );
        let all: Vec<AllHeld> = db.all_beneath(&sql, &[&db.now()]).await?;
        let AllHeld {
            since,
            until,
            people,
        } = all
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("nothing said of who holds what"))?;
        let (roles, trees) = (self.roles_in(db).await?, db.trees().await?);
        let held = |grants| held_with(&roles, trees.clone(), grants, Shared::new());
        let people = people.0.into_iter();
        let people = people.map(|(who, grants)| (who, held(grants)));
        Ok(Rights::new(people.collect(), (since, until)))
    }

    pub(crate) fn in_use(&self, role: RoleNow) -> InUse {
        let at = |kind: &'static str| {
            let here = self
                .known
                .values()
                .filter(|p| p.held_in(kind) && (role.all || role.permissions.contains(p.name)));
            let role = RoleNow {
                name: role.name.clone(),
                title: role.title.clone(),
                all: false,
                permissions: here.map(|p| p.name.to_owned()).collect(),
            };
            (kind, Arc::new(role))
        };
        InUse {
            placed: self.places.kinds().map(at).collect(),
            role: Arc::new(role),
        }
    }

    pub(crate) async fn roles_in(&self, db: &roka_core::Reader) -> Result<Roles> {
        self.all_roles_in(db, false).await
    }
    pub(crate) async fn all_roles_in(
        &self,
        db: &roka_core::Reader,
        out_of_use: bool,
    ) -> Result<Roles> {
        let all: Vec<RoleRow> = db
            .all_beneath(
                "SELECT name, title, everything, permissions FROM roka_permissions.role WHERE $1 OR disabled_at IS NULL",
                &[&out_of_use],
            )
            .await?;
        Ok(all
            .into_iter()
            .map(|r| {
                let role = RoleNow {
                    name: r.name,
                    title: r.title,
                    all: r.everything,
                    permissions: r.permissions.into_iter().collect(),
                };
                (role.name.clone(), self.in_use(role))
            })
            .collect())
    }
}

#[derive(Record)]
struct AllHeld {
    since: Option<Timestamp>,
    until: Option<Timestamp>,
    people: Json<Vec<(Id<Account>, Vec<Row>)>>,
}

#[derive(Record)]
struct RoleRow {
    name: String,
    title: String,
    everything: bool,
    permissions: Vec<String>,
}

#[derive(Record)]
pub(crate) struct Part {
    pub(crate) until: Option<Timestamp>,
    pub(crate) grants: Json<Vec<Row>>,
}

impl Part {
    pub(crate) fn lasts(&self, until: Option<Timestamp>) -> bool {
        match (self.until, until) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(own), Some(until)) => own >= until,
        }
    }
}

#[derive(Record)]
pub(crate) struct Holds {
    pub(crate) grants: serde_json::Value,
    pub(crate) shared: Json<Shared>,
}

impl Holds {
    pub(crate) fn with(self, roles: &Roles, trees: Arc<Trees>) -> Result<Held> {
        let grants = serde_json::from_value(self.grants)?;
        Ok(held_with(roles, trees, grants, self.shared.0))
    }
}

pub(crate) fn held_with(roles: &Roles, trees: Arc<Trees>, all: Vec<Row>, shared: Shared) -> Held {
    let mut own = Vec::new();
    let mut others: BTreeMap<Uuid, Vec<Grant>> = BTreeMap::new();
    for one in all {
        let Some(InUse { role, placed }) = roles.get(&one.role) else {
            continue;
        };
        let below = one.below;
        let scope = match (one.scope.as_str(), one.place_kind, one.place_id) {
            ("everything", _, _) => Scope::Everything,
            ("own", _, _) => Scope::Own,
            (_, Some(kind), Some(id)) => Scope::Place { kind, id, below },
            (_, _, _) => continue,
        };
        let role = match &scope {
            Scope::Place { kind, .. } => match placed.get(kind.as_str()) {
                Some(role) => role,
                None => continue,
            },
            Scope::Everything | Scope::Own => role,
        };
        let grant = Grant {
            id: one.grant,
            role: role.clone(),
            scope,
            until: one.until,
            given_by: one.given_by,
        };
        match one.as_id {
            None => own.push(grant),
            Some(other) => others.entry(other).or_default().push(grant),
        }
    }
    let others = others.into_iter().map(|(account, grants)| StandsFor {
        account: account.into(),
        held: Held::new(grants, trees.clone()),
    });
    let others = others.collect();
    Held::new(own, trees)
        .with_shared(shared)
        .standing_for(others)
}

impl Permissions {
    async fn as_marked(&self, mark: Uuid, pool: &Pool) -> Result<Arc<Roles>> {
        let read = async || {
            let db = pool.get().await?;
            let sql = "SELECT name, title, everything, permissions FROM roka_permissions.role WHERE disabled_at IS NULL";
            let rows = roka_database::rows(&db, sql, &[]).await?;
            let each = rows.iter().map(|row| {
                let role = RoleNow {
                    name: row.try_get(0)?,
                    title: row.try_get(1)?,
                    all: row.try_get(2)?,
                    permissions: row.try_get::<_, Vec<String>>(3)?.into_iter().collect(),
                };
                Ok((role.name.clone(), self.in_use(role)))
            });
            each.collect()
        };
        self.now.as_marked(mark, read).await
    }
}
