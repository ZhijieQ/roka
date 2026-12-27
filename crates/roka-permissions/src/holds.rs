//! Who holds something over a place, and that nobody does.

use roka_core::{
    Account, Asked, Id, NotHe, OwnerColumn, Permission, ReachedBy, Reader, Resource, Result, Role,
    Rule, Scope,
};

/// What is held: a permission, by whichever role, or one role.
#[derive(Clone, Copy, Debug)]
pub enum Holds {
    Permission(Permission),
    Role(&'static str),
}
impl From<Permission> for Holds {
    fn from(permission: Permission) -> Self {
        Self::Permission(permission)
    }
}
impl From<&Role> for Holds {
    fn from(role: &Role) -> Self {
        Self::Role(role.name)
    }
}

/// Who holds a permission (`REFUND`) or a role (`&MANAGER`) as far as this now: over everything, or in a place (`STORE.at(store)`), there,
/// around it or over everything. For what is about no record: something that came from another system, or what is to be told to whoever
/// runs a store. Every person whose account is active and who holds it by a role in use, or stands in for one who does; no program, which
/// reads nothing it is told. By a permission the administrator is among them, who holds all; by a role, those who were given that role.
/// Those who hold it over what is their own are only asked for by `Scope::Own`: without a record nobody can say what is theirs.
///
/// Where there is a record, [`crate::who_may`] judges it; that a rule goes by it, [`nobody_holds`]. Judged in the caller's own transaction,
/// as they are.
pub async fn who_holds(
    db: &Reader,
    what: impl Into<Holds>,
    over: impl Into<Scope>,
) -> Result<Vec<Id<Account>>> {
    let (what, over) = (what.into(), over.into());
    let (scope, kind, at, around) = match &over {
        Scope::Everything => (None, None, None, Vec::new()),
        Scope::Own => (Some("own"), None, None, Vec::new()),
        Scope::Place { kind, id, .. } => {
            let places = &db.context().places;
            let place = places.named(kind).ok_or_else(|| {
                anyhow::anyhow!("no module has places called {kind}: Module::place")
            })?;
            if let Holds::Permission(permission) = what
                && !permission.held_in(kind)
            {
                return Err(anyhow::anyhow!(
                    "who holds {} is asked of a {kind}, where it cannot be held: Permission::in_places",
                    permission.name
                )
                .into());
            }
            // As this transaction sees them: one that was made or moved in it is where it put it.
            let around = places
                .read_in(db)
                .await?
                .above_in(db, place.at(*id))
                .await?;
            (None, Some(kind), Some(*id), around)
        }
    };
    let (permission, role) = match what {
        Holds::Permission(permission) => (Some(permission.name), None),
        Holds::Role(role) => (None, Some(role)),
    };
    db.scalar(
        "SELECT ARRAY(SELECT a.id FROM roka_accounts.account a
         WHERE a.state = 'active' AND a.kind = 'person' AND a.id IN (
           SELECT h.account_id FROM roka_permissions.held($1) h JOIN roka_permissions.role r ON r.name = h.role
           WHERE r.disabled_at IS NULL AND (r.name = $2 OR r.everything AND $3::text IS NOT NULL OR $3 = ANY (r.permissions))
             AND (h.scope = 'everything' OR h.scope = $4
               OR h.place_kind = $5 AND (h.place_id = $6 OR h.below AND h.place_id = ANY ($7))))
         ORDER BY a.id)",
        &[&db.now(), &role, &permission, &scope, &kind, &at, &around],
    )
    .await
}

/// Nobody is there who holds this permission over the record, so that another may do what is his: `may(APPROVE)
/// .or(may(APPROVE_INSTEAD).and(nobody_holds(APPROVE, [])))` lets a deputy approve where no store manager is, and only there. Whoever
/// asks, the system too, hears the same.
///
/// Counted is every person whose account is active and who holds it by a role in use, over everything, over what is his own, in one of
/// the record's places or around it, or because it was shared with him, and for whom it is not paused. Not counted are those named in
/// `but`, columns of the record (`[Order::made_by.into()]`: who made it may not approve it, so he alone is as good as nobody); the
/// administrator, who holds all and always is there; and who only stands in for one who holds it, for that one counts himself.
///
/// It is a condition as others are, for `visible()`, operations, lists and `who_may`. What it needs of the grants the database reads once
/// for a statement, however many records there are. As somebody is given it or loses it, nothing is told of the records it was asked of.
pub fn nobody_holds<T: Resource>(
    permission: Permission,
    but: impl IntoIterator<Item = OwnerColumn<T>>,
) -> Rule<T> {
    let but: Vec<_> = but.into_iter().map(|column| column.name).collect();
    let over = ReachedBy::of::<T>();
    let mut looks_at = but.clone();
    looks_at.extend(over.owner);
    let places = over.places.iter();
    looks_at
        .extend(places.filter_map(|(place, name)| permission.held_in(place.name).then_some(*name)));
    let says = move |asked: &mut Asked<'_>| {
        let but = but.iter().copied().map(NotHe::Column);
        let but: Vec<_> = but.map(|one| (asked.prefix.to_owned(), one)).collect();
        nobody(permission, Some(&over), &but, asked)
    };
    Rule::new(Vec::new(), says).looks_at(looks_at)
}

#[doc(hidden)]
/// The same in SQL: of the record that stands there, or (`over`: none) of anything at all.
pub fn nobody(
    permission: Permission,
    over: Option<&ReachedBy>,
    but: &[(String, NotHe)],
    asked: &mut Asked<'_>,
) -> String {
    let (now, name) = (
        asked.params.add(asked.now),
        asked.params.add(permission.name),
    );
    let held = format!(
        "SELECT h.* FROM roka_permissions.held({now}) h JOIN roka_permissions.role r ON r.name = h.role JOIN roka_accounts.account a ON a.id = h.account_id WHERE h.as_id IS NULL AND NOT r.everything AND r.disabled_at IS NULL AND {name} = ANY (r.permissions) AND a.state = 'active' AND a.kind = 'person'"
    );
    // Of those who hold it over the same, one more than may be left out are enough to know whether anybody is left.
    let (mut left_out, mut enough) = (Vec::new(), format!("[1:{}]", but.len() + 1));
    for (prefix, one) in but {
        left_out.push(match one {
            NotHe::Column(name) => format!("ARRAY[{prefix}{name}::text]"),
            NotHe::Steps(kind, steps) => {
                enough.clear();
                let (kind, steps) = (asked.params.add(*kind), asked.params.add(steps.clone()));
                format!("ARRAY(SELECT account_id::text FROM roka.step WHERE kind = {kind} AND record_id = {prefix}id AND step = ANY ({steps}))")
            }
        });
    }
    let left_out = match left_out.is_empty() {
        true => "'{}'::text[]".to_owned(),
        false => format!("({})", left_out.join(" || ")),
    };
    let Some(over) = over else {
        // All who hold it are the same for every record, and are read once.
        return format!(
            "NOT EXISTS (SELECT FROM unnest(ARRAY(SELECT account_id::text FROM ({held}) h)) who WHERE who <> ALL (array_remove({left_out}, NULL)))"
        );
    };
    let prefix = asked.prefix;
    let all_of_it = format!(
        "NOT EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = s.account_id AND p.role IS NULL AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > {now}))"
    );
    // All who hold it anywhere, which hangs on no record: (who, over what, whose or where). Those in a place are in all within it.
    let mut with = vec![format!("held AS ({held})")];
    let mut each = vec![
        "SELECT account_id, CASE scope WHEN 'own' THEN 'own:' || account_id ELSE scope END AS over FROM held WHERE scope <> 'place'"
            .to_owned(),
        "SELECT account_id, 'place:' || place_kind || ':' || place_id FROM held WHERE scope = 'place'"
            .to_owned(),
    ];
    let mut there = vec!["'everything'".to_owned()];
    if let Some(owner) = over.owner {
        there.push(format!("'own:' || {prefix}{owner}"));
    }
    let mut kinds: Vec<&str> = Vec::new();
    let places = over.places.iter();
    for (place, column) in places.filter(|(place, _)| permission.held_in(place.name)) {
        let kind = place.name;
        there.push(format!("'place:{kind}:' || {prefix}{column}"));
        if kinds.contains(&kind) {
            continue;
        }
        kinds.push(kind);
        if let Some(parents) = asked.parents(*place) {
            let nth = kinds.len();
            with.push(format!("up{nth} (id, up) AS ({parents})"));
            with.push(format!(
                "within{nth} (account_id, id) AS (SELECT account_id, place_id FROM held WHERE scope = 'place' AND place_kind = '{kind}' AND below UNION SELECT w.account_id, u.id FROM within{nth} w JOIN up{nth} u ON u.up = w.id)"
            ));
            each.push(format!(
                "SELECT account_id, 'place:{kind}:' || id FROM within{nth}"
            ));
        }
    }
    // Looked up for each record by where it is, and not gone through: a list of what only he may do asks it of every record there is.
    let somebody: Vec<_> = there
        .iter()
        .map(|over| format!("COALESCE((h.by -> ({over})) - {left_out}, '[]') <> '[]'"))
        .collect();
    let mut none = format!(
        "NOT EXISTS (SELECT FROM (SELECT (WITH RECURSIVE {} SELECT jsonb_object_agg(over, who) FROM (SELECT over, to_jsonb((array_agg(DISTINCT account_id::text)){enough}) AS who FROM ({}) o GROUP BY over) o) AS by OFFSET 0) h WHERE {})",
        with.join(", "),
        each.join(" UNION ALL "),
        somebody.join(" OR "),
    );
    if over.shareable {
        let kind = asked.params.add(over.kind);
        none.push_str(&format!(
            " AND NOT EXISTS (SELECT FROM roka.share s JOIN roka_accounts.account a ON a.id = s.account_id WHERE s.kind = {kind} AND s.record_id = {prefix}id AND {name} = ANY (s.permissions) AND (s.until IS NULL OR s.until > {now}) AND a.state = 'active' AND a.kind = 'person' AND {all_of_it} AND s.account_id::text <> ALL (array_remove({left_out}, NULL)))"
        ));
    }
    none
}
