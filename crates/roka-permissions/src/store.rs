use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, PoisonError, RwLock},
};

use roka_core::{
    Account, Grant, Held, Id, Permission, Places, Record, Result, Role, RoleNow, Scope,
};
use roka_database::{Batch, Got, Param, Pool};
use tokio_postgres::types::Json;
use uuid::Uuid;

use crate::ADMINISTRATOR;

pub(crate) type Roles = HashMap<String, InUse>;

/// A role in use: what it lets one do over everything or what is his own, and what in each kind of place, where only those of its
/// permissions count that can be held there.
#[derive(Clone)]
pub(crate) struct InUse {
    role: Arc<RoleNow>,
    placed: BTreeMap<&'static str, Arc<RoleNow>>,
}

/// What this system has of permissions, roles and places, and the roles as they are now.
pub struct Permissions {
    pub(crate) known: BTreeMap<&'static str, Permission>,
    pub(crate) roles: Vec<Role>,
    pub(crate) places: Arc<Places>,
    pub(crate) shareable: Vec<roka_web::Shareable>,
    now: RwLock<(i64, Arc<Roles>)>,
}

/// What a grant is in the database: role, scope, kind of place and place.
pub(crate) type Row = (String, String, Option<String>, Option<Uuid>, bool);

impl Permissions {
    pub fn new(
        known: impl IntoIterator<Item = Permission>,
        roles: Vec<Role>,
        places: Arc<Places>,
        shareable: Vec<roka_web::Shareable>,
    ) -> Self {
        let mut all: BTreeMap<_, _> = known.into_iter().map(|p| (p.name, p)).collect();
        for role in &roles {
            all.extend(role.permissions.iter().map(|p| (p.name, *p)));
        }
        Self {
            known: all,
            roles,
            places,
            shareable,
            now: RwLock::default(),
        }
    }

    /// The names of all there are.
    pub fn known(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.known.keys().copied()
    }
    /// The roles the program comes with, [`ADMINISTRATOR`] last: he may do everything, so nothing is listed with him.
    pub fn offered(&self) -> impl Iterator<Item = &Role> {
        self.roles.iter().chain([&ADMINISTRATOR])
    }
    /// The permission of this name.
    pub fn find(&self, name: &str) -> Option<Permission> {
        self.known.get(name).copied()
    }

    /// Whether one of these can be held in places of this kind.
    pub(crate) fn any_held_in(&self, permissions: &[String], kind: &str) -> bool {
        permissions
            .iter()
            .filter_map(|name| self.find(name))
            .any(|p| p.held_in(kind))
    }

    /// Brings the roles the program comes with into the database: one nobody has changed is as the program has it; what is new in one
    /// that was changed is left for a person to take in.
    pub async fn bring_up_to_date(&self, pool: &Pool) -> Result<()> {
        let db = pool.get().await.map_err(roka_database::Error::from)?;
        let mut batch = Batch::default();
        for role in self.offered() {
            let permissions: Vec<&str> = role.permissions.iter().map(|p| p.name).collect();
            let with: Vec<Param> = vec![
                Box::new(role.name),
                Box::new(role.title),
                Box::new(role.name == ADMINISTRATOR.name),
                Box::new(permissions),
            ];
            batch.change(
                "roles",
                None,
                "INSERT INTO roka_permissions.role AS r (name, title, everything, permissions, offered) VALUES ($1, $2, $3, $4, $4) ON CONFLICT (name) DO UPDATE SET title = excluded.title, permissions = excluded.permissions, offered = excluded.offered WHERE NOT r.edited AND (r.title, r.permissions) IS DISTINCT FROM (excluded.title, excluded.permissions)",
                with,
            );
        }
        let changed = batch.alone(&db).await?;
        if changed
            .iter()
            .any(|got| matches!(got, Got::Changed(n) if *n > 0))
        {
            let mut bump = Batch::default();
            changed_roles(&mut bump);
            bump.alone(&db).await?;
        }
        Ok(())
    }

    /// What somebody holds, as three columns to stand in another's statement: `account` and `now` are SQL that give his id and
    /// the moment. [`Permissions::held_in`] reads them.
    pub fn columns(account: &str, now: &str) -> String {
        format!(
            "(SELECT n FROM roka_permissions.version) AS version,
 (SELECT coalesce(json_agg(json_build_array(role, scope, place_kind, place_id, below)), '[]') FROM roka_permissions.grant WHERE account_id = {account} AND (until IS NULL OR until > {now})) AS grants,
 ARRAY(SELECT DISTINCT unnest(permissions) FROM roka.share WHERE account_id = {account} AND (until IS NULL OR until > {now})) AS shared"
        )
    }

    /// What he holds as a transaction sees it, with the roles and places it changed itself.
    pub async fn held(&self, db: &roka_core::Reader, account: Id<Account>) -> Result<Held> {
        let sql = format!("SELECT {}", Self::columns("$1", "$2"));
        let his: Holds = db.one(&sql, &[&account, &db.now()]).await?;
        let places = Arc::new(self.places.read_in(db).await?);
        his.with(&self.roles_in(db).await?, places)
    }

    /// What he holds, out of the [`Permissions::columns`] of a row from `at` on.
    pub async fn held_in(&self, pool: &Pool, row: &tokio_postgres::Row, at: usize) -> Result<Held> {
        let (version, Json(grants), shared): (i64, Json<Vec<Row>>, Vec<String>) =
            (row.try_get(at)?, row.try_get(at + 1)?, row.try_get(at + 2)?);
        if grants.is_empty() && shared.is_empty() {
            return Ok(Held::default());
        }
        let roles = self.at(version, pool).await?;
        self.places.fresh(pool).await?;
        Ok(held_with(&roles, self.places.clone(), grants, shared))
    }

    fn in_use(&self, role: RoleNow) -> InUse {
        let at = |kind: &'static str| {
            let here = self
                .known
                .values()
                .filter(|p| p.held_in(kind) && (role.all || role.permissions.contains(p.name)));
            let role = RoleNow {
                name: role.name.clone(),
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

    /// The roles in use as one transaction sees them, the roles it changed itself too.
    pub(crate) async fn roles_in(&self, db: &roka_core::Reader) -> Result<Roles> {
        let all: Vec<RoleRow> = db
            .all(
                "SELECT name, everything, permissions FROM roka_permissions.role WHERE disabled_at IS NULL",
                &[],
            )
            .await?;
        Ok(all
            .into_iter()
            .map(|r| {
                let role = RoleNow {
                    name: r.name,
                    all: r.everything,
                    permissions: r.permissions.into_iter().collect(),
                };
                (role.name.clone(), self.in_use(role))
            })
            .collect())
    }
}

#[derive(Record)]
struct RoleRow {
    name: String,
    everything: bool,
    permissions: Vec<String>,
}

/// The grants and shares of somebody, out of the [`Permissions::columns`].
#[derive(Record)]
pub(crate) struct Holds {
    pub(crate) grants: serde_json::Value,
    pub(crate) shared: Vec<String>,
}

impl Holds {
    pub(crate) fn with(self, roles: &Roles, places: Arc<Places>) -> Result<Held> {
        let grants = serde_json::from_value(self.grants)?;
        Ok(held_with(roles, places, grants, self.shared))
    }
}

/// What he holds by these grants and shares, with these roles and places.
fn held_with(roles: &Roles, places: Arc<Places>, grants: Vec<Row>, shared: Vec<String>) -> Held {
    {
        let one = |(role, scope, kind, id, below): Row| {
            let InUse { role, placed } = roles.get(&role)?;
            let scope = match (scope.as_str(), kind, id) {
                ("everything", _, _) => Scope::Everything,
                ("own", _, _) => Scope::Own,
                (_, Some(kind), Some(id)) => Scope::Place { kind, id, below },
                // Something this program does not know gives nothing.
                (_, _, _) => return None,
            };
            let role = match &scope {
                Scope::Place { kind, .. } => placed.get(kind.as_str())?,
                Scope::Everything | Scope::Own => role,
            };
            Some(Grant {
                role: role.clone(),
                scope,
            })
        };
        let grants = grants.into_iter().filter_map(one).collect();
        Held::new(grants, places).with_shared(shared)
    }
}

impl Permissions {
    async fn at(&self, version: i64, pool: &Pool) -> Result<Arc<Roles>> {
        {
            let now = self.now.read().unwrap_or_else(PoisonError::into_inner);
            if now.0 == version {
                return Ok(now.1.clone());
            }
        }
        let db = pool.get().await.map_err(roka_database::Error::from)?;
        // The version first: a role that changes in between is read again at the next request.
        let sql = "SELECT (SELECT n FROM roka_permissions.version), name, everything, permissions FROM roka_permissions.role WHERE disabled_at IS NULL";
        let (mut read, mut roles) = (version, Roles::new());
        for row in roka_database::rows(&db, sql, &[]).await? {
            read = row.try_get(0)?;
            let role = RoleNow {
                name: row.try_get(1)?,
                all: row.try_get(2)?,
                permissions: row.try_get::<_, Vec<String>>(3)?.into_iter().collect(),
            };
            roles.insert(role.name.clone(), self.in_use(role));
        }
        let roles = Arc::new(roles);
        *self.now.write().unwrap_or_else(PoisonError::into_inner) = (read, roles.clone());
        Ok(roles)
    }
}

/// Has every instance read the roles again.
pub(crate) fn changed_roles(into: &mut Batch) {
    into.change(
        "roles",
        Some(1),
        "UPDATE roka_permissions.version SET n = n + 1",
        Vec::new(),
    );
}
