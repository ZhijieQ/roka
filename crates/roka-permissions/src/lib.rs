//! Who holds which role over what. Roles are data: the system comes with some, and whoever may manage them changes them while it
//! runs. What somebody holds is read at every request, so a change counts from the next one on.

extern crate roka_core as roka;

mod grants;
mod roles;
mod shares;
mod store;

pub use grants::{Given, Over, Permit, give_as_caller};
pub use shares::GO_ALONG;
pub use store::Permissions;

use std::{sync::Arc, time::Duration};

use roka_core::{
    Account, Caller, Id, Leaves, Permission, Reader, Record, Resource, Result, Role, Round, Rule,
    Tx,
};

/// One whom a rule might let, with what he holds: [`Permissions::columns`] read in the caller's transaction.
#[derive(Record)]
struct Holder {
    account_id: Id<Account>,
    language: Option<String>,
    shut: bool,
    grants: serde_json::Value,
    shared: Vec<String>,
}

/// Who may do what `rule` guards to this record now (those who may approve a request that waits, to tell them so):
/// every person whose account is active that holds one of the rule's permissions through a role in use, or has the record shared
/// with him, each judged by the rule as he is, with his scopes, places and shares; no program, which reads nothing it is told. The
/// rule has to name a permission: one without names nobody in particular. It says nothing to the caller of itself; what is shown
/// of it, the code decides. Judged in the caller's own transaction (`&tx` for one that changes things), so a record it made or
/// changed is judged as it is there: one statement for whom it might be and what each holds, and one for every 64 of them.
pub async fn who_may<T: Resource>(
    db: &Reader,
    id: Id<T>,
    rule: Rule<T>,
) -> Result<Vec<Id<Account>>> {
    // whom it might let: who holds a permission over it, or over what lets him see it (through)
    let needs: Vec<&str> = rule
        .permissions()
        .iter()
        .chain(rule.via())
        .map(|p| p.name)
        .collect();
    if needs.is_empty() {
        return Err(anyhow::anyhow!(
            "who_may of a rule that names no permission: whom it lets is nobody in particular"
        )
        .into());
    }
    let holds = Permissions::columns("a.id", "$2");
    let might: Vec<Holder> = db
        .all(
            &format!(
                "SELECT a.id AS account_id, a.language, false AS shut, {holds} FROM roka_accounts.account a
                 WHERE a.state = 'active' AND a.kind = 'person' AND (
                   EXISTS (SELECT FROM roka_permissions.grant g JOIN roka_permissions.role r ON r.name = g.role
                           WHERE g.account_id = a.id AND (r.everything OR r.permissions && $1) AND r.disabled_at IS NULL
                           AND (g.until IS NULL OR g.until > $2))
                   OR EXISTS (SELECT FROM roka.share s WHERE s.account_id = a.id AND s.kind = $3 AND s.record_id = $4
                              AND (s.until IS NULL OR s.until > $2)))
                 ORDER BY a.id"
            ),
            &[&needs, &db.now(), &T::NAME, &id],
        )
        .await?;
    let all: Arc<Permissions> = db.shared()?;
    let callers = all.as_callers(db, might).await?;
    let lets = db.lets_each(&rule, id, &callers).await?;
    Ok(callers
        .into_iter()
        .zip(lets)
        .filter_map(|(caller, lets)| caller.account.filter(|_| lets))
        .collect())
}

impl Permissions {
    /// Who these are, each with what he holds, in their order ([`roka_core::Callers::callers`]).
    pub async fn callers(&self, db: &Reader, accounts: &[Id<Account>]) -> Result<Vec<Caller>> {
        let sql = format!(
            "SELECT o.id AS account_id, a.language, a.state IS DISTINCT FROM 'active' AS shut, {} FROM unnest($1::uuid[]) WITH ORDINALITY AS o (id, n) LEFT JOIN roka_accounts.account a USING (id) ORDER BY o.n",
            Self::columns("o.id", "$2")
        );
        let all = db.all(&sql, &[&accounts, &db.now()]).await?;
        self.as_callers(db, all).await
    }

    /// With the roles and the places as this transaction has them: what it gave, took or moved before counts.
    async fn as_callers(&self, db: &Reader, holders: Vec<Holder>) -> Result<Vec<Caller>> {
        let roles = self.roles_in(db).await?;
        let places = Arc::new(self.places.read_in(db).await?);
        let one = |one: Holder| {
            let holds = store::Holds {
                grants: one.grants,
                shared: one.shared,
            };
            Ok(Caller {
                account: Some(one.account_id),
                held: holds.with(&roles, places.clone())?,
                language: one.language,
                shut: one.shut,
                ..Caller::default()
            })
        };
        holders.into_iter().map(one).collect()
    }
}

/// Who holds a permission over everything now, for what is about no record yet: something that came from another system and was not
/// taken in. Every person whose account is active and who holds it through a role in use; no program, which reads nothing it is told.
/// Those it was given to in one place only, or over what is their own, are left out: without a record nobody can say whether it is
/// theirs. Where there is a record, [`who_may`] judges it. Judged in the caller's own transaction, as that is.
pub async fn who_holds(db: &Reader, permission: Permission) -> Result<Vec<Id<Account>>> {
    db.scalar(
        "SELECT ARRAY(SELECT a.id FROM roka_accounts.account a
         WHERE a.state = 'active' AND a.kind = 'person' AND EXISTS (
           SELECT FROM roka_permissions.grant g JOIN roka_permissions.role r ON r.name = g.role
           WHERE g.account_id = a.id AND g.scope = 'everything' AND (r.everything OR $1 = ANY (r.permissions))
             AND r.disabled_at IS NULL AND (g.until IS NULL OR g.until > $2))
         ORDER BY a.id)",
        &[&permission.name, &db.now()],
    )
    .await
}
use roka_web::{Module, SIGNED_IN, delete, get, post, put};

/// What sharing a record refuses with ([`Permit::share`]), for a route that does.
pub const SHARING: &[&str] = &[
    "account_unknown",
    "kind_not_shareable",
    "permissions_missing",
];
/// What giving a role refuses with ([`give_as_caller`], [`Permit::grant`]), for a route that does.
pub const GIVING: &[&str] = &[
    "account_unknown",
    "last_administrator",
    "place_missing",
    "place_not_wanted",
    "place_unknown",
    "role_not_for_place",
    "role_unknown",
    "until_has_passed",
];

/// To give roles and to take them back, where it is held, and none that holds more than the giver does there.
pub const MANAGE_GRANTS: Permission =
    Permission::new("permissions.manage_grants", "Give roles and take them back").in_any_place();
/// To change what is in a role.
pub const MANAGE_ROLES: Permission =
    Permission::new("permissions.manage_roles", "Change what is in a role");

/// Holds every permission there is and will be. It cannot be changed, and the last who holds it cannot lose it.
pub const ADMINISTRATOR: Role = Role::new("administrator", "Administrator", &[]);

/// The tables of this crate; they point to the accounts.
pub const MIGRATIONS: roka_core::Migrations = roka_core::migrations!("migrations", "permissions");

/// The routes to manage roles, grants and shares.
pub fn module() -> Module {
    Module::new("permissions")
        // The last who may do everything stays.
        .hears(
            |tx: Tx, left: Arc<Leaves>| async move { Permissions::may_go(&tx, left.account).await },
        )
        .permissions(&[MANAGE_GRANTS, MANAGE_ROLES])
        .routes([
            get("/api/me/permissions", SIGNED_IN, roles::mine),
            get("/api/permissions", SIGNED_IN, roles::permissions),
            get("/api/roles", SIGNED_IN, roles::roles),
            post("/api/roles", MANAGE_ROLES, roles::add_role)
                .refuses(&["permission_unknown", "role_exists", "role_name_invalid"])
                .confirmed(),
            put("/api/roles/{name}", MANAGE_ROLES, roles::change_role)
                .refuses(&["administrator_stays", "permission_unknown"])
                .confirmed(),
            get("/api/grants", MANAGE_GRANTS, grants::grants),
            post("/api/grants", MANAGE_GRANTS, grants::give)
                .refuses(GIVING)
                .confirmed(),
            delete("/api/grants/{id}", MANAGE_GRANTS, grants::take_back)
                .refuses(&["last_administrator"])
                .confirmed(),
            get("/api/shares", SIGNED_IN, shares::shares),
            post("/api/shares", SIGNED_IN, shares::share).refuses(&[
                "account_unknown",
                "kind_not_shareable",
                "permission_unknown",
                "until_has_passed",
            ]),
            delete("/api/shares", SIGNED_IN, shares::unshare).refuses(&["kind_not_shareable"]),
        ])
        .round(Round::every(
            Duration::from_hours(1),
            "permissions.shares_over",
            shares::let_over_go,
        ))
}
