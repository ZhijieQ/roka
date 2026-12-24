//! Who holds which role over what, and who stands in for whom. Roles are data: the system comes with some, and whoever may manage them changes them while it
//! runs. What somebody holds is read at every request, so a change counts from the next one on.

extern crate roka_core as roka;

mod grants;
mod pauses;
mod permit;
mod roles;
mod shares;
mod stand_ins;
mod store;
mod then;
mod vouching;

pub use grants::{Given, give_as_caller};
pub use pauses::Pause;
pub use permit::{InPlaceOf, Permit};
pub use shares::GO_ALONG;
pub use stand_ins::StandIn;
pub use store::Permissions;

pub(crate) use grants::keep_one_administrator;

use std::{sync::Arc, time::Duration};

use jiff::Timestamp;
use roka_core::{
    Account, Caller, Context, Departure, Due, Id, Leaves, Passes, Permission, Reader, Record,
    Resource, Result, Returns, Role, Round, Rule, Tx, Vouched,
};

/// One whom a rule might let, with what he holds: [`Permissions::columns`] read in the caller's transaction.
#[derive(Record)]
struct Holder {
    account_id: Id<Account>,
    language: Option<String>,
    shut: bool,
    grants: serde_json::Value,
    shared: tokio_postgres::types::Json<store::Shared>,
}

/// Who may do what `rule` guards to this record now (those who may approve a request that waits, to tell them so):
/// every person whose account is active that holds one of the rule's permissions through a role in use, or has the record shared
/// with him, or stands in for one who holds it, each judged by the rule as he is, with his scopes, places and shares; no program, which reads nothing it is told. The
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
                   a.id IN (SELECT h.account_id FROM roka_permissions.held($2) h JOIN roka_permissions.role r ON r.name = h.role
                            WHERE (r.everything OR r.permissions && $1) AND r.disabled_at IS NULL)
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

    /// Every person who holds a role now, or stands in for one who does by it, each with what he holds by it alone
    /// ([`roka_core::Callers::holders`]).
    pub async fn holders(&self, db: &Reader, role: &str) -> Result<Vec<Caller>> {
        let sql = format!(
            "SELECT a.id AS account_id, a.language, false AS shut, {} FROM roka_accounts.account a
             WHERE a.state = 'active' AND a.kind = 'person' AND a.id IN (
               SELECT h.account_id FROM roka_permissions.held($2) h JOIN roka_permissions.role r ON r.name = h.role
               WHERE h.role = $1 AND r.disabled_at IS NULL)
             ORDER BY a.id",
            Self::columns_of("$1", "a.id", "$2")
        );
        let all = db.all(&sql, &[&role, &db.now()]).await?;
        self.as_callers(db, all).await
    }

    /// When next after `since` something begins or ends by the clock of what he holds ([`roka_core::Callers::changes_at`]).
    pub async fn changes_at(
        cx: &Context,
        account: Id<Account>,
        since: Timestamp,
    ) -> Result<Option<Timestamp>> {
        let sql = "SELECT min(at) FROM (
               SELECT unnest(ARRAY[begins_at, until]) AS at FROM roka_permissions.grant WHERE account_id = $1 AND ended_at IS NULL
               UNION ALL SELECT p.until FROM roka_permissions.pause p WHERE p.ended_at IS NULL AND (p.account_id = $1 OR p.account_id IN (SELECT for_id FROM roka_permissions.stand_in WHERE by_id = $1 AND ended_at IS NULL AND until > $2))
               UNION ALL SELECT until FROM roka.share WHERE account_id = $1
               UNION ALL SELECT unnest(ARRAY[s.begins_at, s.until, g.begins_at, g.until]) FROM roka_permissions.stand_in s LEFT JOIN roka_permissions.grant g ON g.account_id = s.for_id AND g.ended_at IS NULL AND g.role = ANY (s.roles) WHERE s.by_id = $1 AND s.ended_at IS NULL
             ) its WHERE at > $2";
        let rows = {
            let db = cx.write.get().await?;
            roka_database::rows(&db, sql, &[&account, &since]).await?
        };
        Ok(rows
            .first()
            .map(|row| row.try_get(0))
            .transpose()?
            .flatten())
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
/// taken in. Every person whose account is active and who holds it through a role in use, or stands in for one who does; no program, which reads nothing it is told.
/// Those it was given to in one place only, or over what is their own, are left out: without a record nobody can say whether it is
/// theirs. Where there is a record, [`who_may`] judges it. Judged in the caller's own transaction, as that is.
pub async fn who_holds(db: &Reader, permission: Permission) -> Result<Vec<Id<Account>>> {
    db.scalar(
        "SELECT ARRAY(SELECT a.id FROM roka_accounts.account a
         WHERE a.state = 'active' AND a.kind = 'person' AND a.id IN (
           SELECT h.account_id FROM roka_permissions.held($2) h JOIN roka_permissions.role r ON r.name = h.role
           WHERE h.scope = 'everything' AND (r.everything OR $1 = ANY (r.permissions)) AND r.disabled_at IS NULL)
         ORDER BY a.id)",
        &[&permission.name, &db.now()],
    )
    .await
}
use roka_web::{Module, SIGNED_IN, delete, get, post, put};

/// Shares whose time is over let nobody in any more: they go, some at a time.
async fn let_over_go(due: Due) -> Result<()> {
    let cx = due.context();
    let db = cx.write.get().await?;
    let sql = "DELETE FROM roka.share WHERE (account_id, kind, record_id, source) IN (SELECT account_id, kind, record_id, source FROM roka.share WHERE until <= $1 LIMIT 1000)";
    while db.execute(sql, &[&cx.now()]).await? > 0 {}
    Ok(())
}

/// What sharing a record refuses with ([`Permit::share`]), for a route that does.
pub const SHARING: &[&str] = &[
    "account_unknown",
    "kind_not_shareable",
    "permissions_missing",
];
/// What pausing refuses with ([`Permit::pause`]), for a route that does.
pub const PAUSING: &[&str] = &["account_unknown", "last_administrator", "until_has_passed"];
/// What having somebody stand in for another refuses with ([`Permit::stand_in`]), for a route that does.
pub const STANDING: &[&str] = &[
    "account_unknown",
    "role_not_held",
    "role_not_to_stand_in",
    "stands_in_for_himself",
    "until_has_passed",
];
/// What giving a role refuses with ([`give_as_caller`], [`Permit::grant`]), for a route that does.
pub const GIVING: &[&str] = &[
    "account_unknown",
    "held_already",
    "last_administrator",
    "passes_of_others",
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
        .tells::<Passes>()
        .tells::<Vouched>()
        .hears(|tx: Tx, left: Arc<Leaves>| async move {
            // The last who may do everything stays.
            Permissions::may_go(&tx, left.account).await?;
            // Nobody stands in for who is gone. While he is only shut out nobody does either, and does again once he is let in.
            if left.how == Departure::Closed {
                stand_ins::all_over(&tx, left.account).await?;
                pauses::end_with(&tx, left.account, None).await?;
            }
            stand_ins::rights_changed(&tx, left.account).await
        })
        .hears(|tx: Tx, back: Arc<Returns>| async move {
            stand_ins::rights_changed(&tx, back.account).await
        })
        .permissions(&[MANAGE_GRANTS, MANAGE_ROLES])
        .routes([
            get("/api/me/permissions", SIGNED_IN, roles::mine).live(),
            get("/api/permissions", SIGNED_IN, roles::permissions),
            get("/api/roles", SIGNED_IN, roles::roles),
            post("/api/roles", MANAGE_ROLES, roles::add_role)
                .refuses(&["permission_unknown", "role_exists", "role_name_invalid"])
                .confirmed(),
            put("/api/roles/{name}", MANAGE_ROLES, roles::change_role)
                .refuses(&[
                    "administrator_stays",
                    "passes_of_others",
                    "permission_unknown",
                ])
                .confirmed(),
            get("/api/grants", MANAGE_GRANTS, grants::grants),
            post("/api/grants", MANAGE_GRANTS, grants::give)
                .refuses(GIVING)
                .confirmed(),
            get("/api/grants/{id}", MANAGE_GRANTS, grants::grant),
            delete("/api/grants/{id}", MANAGE_GRANTS, grants::take_back)
                .refuses(&["last_administrator"])
                .confirmed(),
            get("/api/held", SIGNED_IN, then::then).refuses(&["at_is_to_come"]),
            get("/api/pauses", MANAGE_GRANTS, pauses::pauses),
            post("/api/pauses", MANAGE_GRANTS, pauses::pause)
                .refuses(PAUSING)
                .confirmed(),
            delete("/api/pauses/{id}", MANAGE_GRANTS, pauses::go_on).confirmed(),
            get("/api/shares", SIGNED_IN, shares::shares),
            post("/api/shares", SIGNED_IN, shares::share).refuses(&[
                "account_unknown",
                "kind_not_shareable",
                "permission_unknown",
                "until_has_passed",
            ]),
            delete("/api/shares", SIGNED_IN, shares::unshare).refuses(&["kind_not_shareable"]),
            get("/api/stand-ins", SIGNED_IN, stand_ins::stand_ins),
            post("/api/stand-ins", SIGNED_IN, stand_ins::stand_in)
                .refuses(STANDING)
                .confirmed(),
            delete("/api/stand-ins/{id}", SIGNED_IN, stand_ins::stand_in_over),
        ])
        .round(Round::every(
            Duration::from_hours(1),
            "permissions.shares_over",
            let_over_go,
        ))
}
