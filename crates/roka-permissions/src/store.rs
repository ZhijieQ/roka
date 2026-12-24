use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, PoisonError, RwLock},
};

use jiff::Timestamp;
use roka_core::{
    Account, Caller, Grant, Held, Id, Permission, Places, Record, Result, Role, RoleNow, Scope,
    StandsFor,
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

impl InUse {
    pub(crate) fn permissions(&self) -> impl Iterator<Item = &String> {
        self.role.permissions.iter()
    }
}

/// What this system has of permissions, roles and places, and the roles as they are now.
pub struct Permissions {
    pub(crate) known: BTreeMap<&'static str, Permission>,
    pub(crate) roles: Vec<Role>,
    pub(crate) places: Arc<Places>,
    pub(crate) shareable: Vec<roka_web::Shareable>,
    now: RwLock<(i64, Arc<Roles>)>,
}

/// What is held, as the database gives it: by which grant; as whom, where it is by standing in for that one; role, scope, kind of place and place.
pub(crate) type Row = (
    Id<Grant>,
    Option<Uuid>,
    String,
    String,
    Option<String>,
    Option<Uuid>,
    bool,
);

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
        let db = pool.get().await?;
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
        db.execute(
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
        let shared = format!(
            "ARRAY(SELECT DISTINCT unnest(permissions) FROM roka.share WHERE account_id = {account} AND (until IS NULL OR until > {now}) AND NOT EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = {account} AND p.role IS NULL AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > {now})))"
        );
        Self::those(account, now, "", &shared)
    }
    /// The same of one role alone, whose name is given by SQL too: without what was shared with him.
    pub(crate) fn columns_of(role: &str, account: &str, now: &str) -> String {
        Self::those(account, now, &format!(" AND role = {role}"), "'{}'::text[]")
    }
    fn those(account: &str, now: &str, only: &str, shared: &str) -> String {
        format!(
            "(SELECT n FROM roka_permissions.version) AS version,
 (SELECT coalesce(json_agg(json_build_array(grant_id, as_id, role, scope, place_kind, place_id, below)), '[]') FROM roka_permissions.held({now}) WHERE account_id = {account}{only}) AS grants,
 {shared} AS shared"
        )
    }

    /// Whoever gives him a role, or changes what is in one of his, waits until this is done.
    pub async fn holds_no_more_meanwhile(tx: &roka_core::Tx, account: Id<Account>) -> Result<()> {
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
        Ok(held_with(&roles, places, rows.collect(), Vec::new()))
    }

    /// Whether all that `one` holds or will, the `other` holds now by grants of his own that end no earlier.
    pub async fn lasts_as_long(
        &self,
        db: &roka_core::Reader,
        other: Id<Account>,
        one: Id<Account>,
        but: &[String],
    ) -> Result<bool> {
        let sql = "SELECT until, json_agg(json_build_array(grant_id, as_id, role, scope, place_kind, place_id, below)) AS grants
             FROM roka_permissions.held($2) WHERE account_id = $1 AND as_id IS NULL GROUP BY until";
        let own: Vec<Part> = db.all(sql, &[&other, &db.now()]).await?;
        if own.iter().all(|part| part.until.is_none()) {
            return Ok(true);
        }
        let places = Arc::new(self.places.read_in(db).await?);
        let (in_use, all) = (self.roles_in(db).await?, self.all_roles_in(db, true).await?);
        let parts = Self::parts_to_come(db, one, but).await?;
        Ok(parts.into_iter().all(|part| {
            let own = own.iter().filter(|own| own.lasts(part.until));
            let own = own.flat_map(|part| part.grants.0.iter().cloned()).collect();
            let own = held_with(&in_use, places.clone(), own, Vec::new());
            own.outranks(&held_with(&all, places.clone(), part.grants.0, Vec::new()))
        }))
    }

    /// He with no more of what is his now than what ends no earlier than this moment, or never where there is none: of his own grants,
    /// and of what was shared with him of this one record.
    pub(crate) async fn till_then(
        &self,
        db: &roka_core::Reader,
        account: Id<Account>,
        (kind, record): (&str, Uuid),
        until: Option<Timestamp>,
    ) -> Result<Caller> {
        let sql = "SELECT (SELECT coalesce(json_agg(json_build_array(grant_id, as_id, role, scope, place_kind, place_id, below)), '[]')
               FROM roka_permissions.held($2) WHERE account_id = $1 AND as_id IS NULL AND (until IS NULL OR until >= $5)) AS grants,
             ARRAY(SELECT DISTINCT unnest(permissions) FROM roka.share WHERE account_id = $1 AND kind = $3 AND record_id = $4 AND (until IS NULL OR until >= $5)) AS shared";
        let holds: Holds = db
            .one(sql, &[&account, &db.now(), &kind, &record, &until])
            .await?;
        let places = Arc::new(self.places.read_in(db).await?);
        Ok(Caller {
            account: Some(account),
            held: holds.with(&self.roles_in(db).await?, places)?,
            ..Caller::default()
        })
    }

    /// What he holds and will, by when it ends: what he has by standing in for another with that, or with the other's own.
    pub(crate) async fn parts_to_come(
        db: &roka_core::Reader,
        account: Id<Account>,
        but: &[String],
    ) -> Result<Vec<Part>> {
        let sql = "SELECT least(g.until, whose.until) AS until, json_agg(json_build_array(g.id, whose.as_id, g.role, g.scope, g.place_kind, g.place_id, g.below)) AS grants
             FROM (SELECT $1::uuid AS account_id, NULL::uuid AS as_id, NULL::text[] AS roles, NULL::timestamptz AS until
               UNION ALL SELECT for_id, for_id, roles, until FROM roka_permissions.stand_in WHERE by_id = $1 AND ended_at IS NULL AND until > $2) whose
             JOIN roka_permissions.grant g ON g.account_id = whose.account_id AND (whose.roles IS NULL OR g.role = ANY (whose.roles))
             WHERE g.ended_at IS NULL AND (g.until IS NULL OR g.until > $2) AND g.role <> ALL ($3) GROUP BY 1";
        db.all(sql, &[&account, &db.now(), &but]).await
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

    pub(crate) fn in_use(&self, role: RoleNow) -> InUse {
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
        self.all_roles_in(db, false).await
    }
    pub(crate) async fn all_roles_in(
        &self,
        db: &roka_core::Reader,
        out_of_use: bool,
    ) -> Result<Roles> {
        let all: Vec<RoleRow> = db
            .all(
                "SELECT name, everything, permissions FROM roka_permissions.role WHERE $1 OR disabled_at IS NULL",
                &[&out_of_use],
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

/// Those grants of somebody that end at one moment, or never.
#[derive(Record)]
pub(crate) struct Part {
    pub(crate) until: Option<Timestamp>,
    pub(crate) grants: Json<Vec<Row>>,
}

impl Part {
    /// Whether it ends no earlier than what ends then (none: never).
    pub(crate) fn lasts(&self, until: Option<Timestamp>) -> bool {
        match (self.until, until) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(own), Some(until)) => own >= until,
        }
    }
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
pub(crate) fn held_with(
    roles: &Roles,
    places: Arc<Places>,
    all: Vec<Row>,
    shared: Vec<String>,
) -> Held {
    let mut own = Vec::new();
    // In no order that hangs on chance: of several he stands in for, the same one is asked first each time.
    let mut others: BTreeMap<Uuid, Vec<Grant>> = BTreeMap::new();
    for (grant, as_id, role, scope, kind, id, below) in all {
        let Some(InUse { role, placed }) = roles.get(&role) else {
            continue;
        };
        let scope = match (scope.as_str(), kind, id) {
            ("everything", _, _) => Scope::Everything,
            ("own", _, _) => Scope::Own,
            (_, Some(kind), Some(id)) => Scope::Place { kind, id, below },
            // Something this program does not know gives nothing.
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
            id: grant,
            role: role.clone(),
            scope,
        };
        match as_id {
            None => own.push(grant),
            Some(other) => others.entry(other).or_default().push(grant),
        }
    }
    let others = others.into_iter().map(|(account, grants)| StandsFor {
        account: account.into(),
        held: Held::new(grants, places.clone()),
    });
    let others = others.collect();
    Held::new(own, places)
        .with_shared(shared)
        .standing_for(others)
}

impl Permissions {
    async fn at(&self, version: i64, pool: &Pool) -> Result<Arc<Roles>> {
        {
            let now = self.now.read().unwrap_or_else(PoisonError::into_inner);
            if now.0 == version {
                return Ok(now.1.clone());
            }
        }
        let db = pool.get().await?;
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
