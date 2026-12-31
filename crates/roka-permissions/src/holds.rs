use roka_core::{
    Account, Asked, Grant, Id, NotHe, OwnerColumn, Permission, ReachedBy, Reader, Resource, Result,
    Role, Rule, Scope, Sits,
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
/// Where there is a record, [`crate::who_may`] judges it; that a rule goes by it, [`nobody_holds`]. Judged in the caller's own transaction,
/// as they are.
pub async fn who_holds(
    db: &Reader,
    what: impl Into<Holds>,
    over: impl Into<Scope>,
) -> Result<Vec<Id<Account>>> {
    let (what, over) = (what.into(), over.into());
    let around = match &over {
        Scope::Everything | Scope::Own => Vec::new(),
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
            db.trees().await?.above(place.at(*id))
        }
    };
    let rights = db.rights().await?;
    let gives = |grant: &Grant| match what {
        Holds::Permission(one) => grant.role.all || grant.role.permissions.contains(one.name),
        Holds::Role(name) => grant.role.name == name,
    };
    Ok(rights.who_holds(gives, &over, &around))
}

/// Nobody is there who holds this permission over the record, so that another may do what is his: `may(APPROVE)
/// .or(may(APPROVE_INSTEAD).and(nobody_holds(APPROVE, [])))` lets a deputy approve where no store manager is, and only there. Whoever
/// asks, the system too, hears the same.
/// Counted is every person whose account is active and who holds it by a role in use, over everything, over what is his own, in one of
/// the record's places or around it, or because it was shared with him, and for whom it is not paused. Not counted are those named in
/// `but`, columns of the record (`[Order::made_by.into()]`: who made it may not approve it, so he alone is as good as nobody); the
/// administrator, who holds all and always is there; and who only stands in for one who holds it, for that one counts himself.
/// It is a condition as others are, for `visible()`, operations, lists and `who_may`. Who holds it where is worked out in memory, once for
/// all that ask until somebody is given or loses something; the database is told the places it comes to. As somebody is given it or
/// loses it, nothing is told of the records it was asked of.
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

/// The same in SQL: of the record that stands there, or (`over`: none) of anything at all.
#[doc(hidden)]
pub fn nobody(
    permission: Permission,
    over: Option<&ReachedBy>,
    but: &[(String, NotHe)],
    asked: &mut Asked<'_>,
) -> String {
    let over = over.map(|over| {
        let places = over.places.iter();
        let places = places.filter(|(place, _)| permission.held_in(place.name));
        (over, places.collect::<Vec<_>>())
    });
    let is_step = |(_, one): &(String, NotHe)| matches!(one, NotHe::Steps(..));
    let enough = (!but.iter().any(is_step)).then_some(but.len() + 1);
    let left_out = left_out(but, asked);
    let is_left = |all: &str| format!("({all}) - {left_out} <> '[]'");
    let Some((over, places)) = over else {
        let all = asked.told_who(permission, Sits::Anywhere(enough));
        return format!("({}) IS NOT TRUE", is_left(&format!("{all}::jsonb")));
    };
    let prefix = asked.prefix;
    let everywhere = asked.told_who(permission, Sits::Everywhere(enough));
    let mut somebody = vec![is_left(&format!("{everywhere}::jsonb"))];
    if let Some(owner) = over.owner {
        let own = asked.told_who(permission, Sits::Own);
        somebody.push(format!(
            "{prefix}{owner} = ANY ({own}::uuid[]) AND {prefix}{owner}::text <> ALL (array_remove({left_out}, NULL))"
        ));
    }
    for (place, column) in places {
        if let Some(enough) = enough {
            let there = asked.told_who(permission, Sits::Places(place.name, enough));
            somebody.push(format!("{prefix}{column} = ANY ({there}::uuid[])"));
        }
        if !but.is_empty() {
            let few = asked.told_who(permission, Sits::Few(place.name, enough));
            let which = asked.told_who(permission, Sits::WhichFew(place.name, enough));
            somebody.push(is_left(&format!(
                "{few}::jsonb -> ({which}::jsonb ->> {prefix}{column}::text)::int"
            )));
        }
    }
    if over.shareable {
        let (now, name) = (
            asked.params.add(asked.now),
            asked.params.add(permission.name),
        );
        let kind = asked.params.add(over.kind);
        let is_stopped = is_stopped("s.account_id", &now);
        somebody.push(format!(
            "EXISTS (SELECT FROM roka.share s JOIN roka_accounts.account a ON a.id = s.account_id WHERE s.kind = {kind} AND s.record_id = {prefix}id AND {name} = ANY (s.permissions) AND (s.until IS NULL OR s.until > {now}) AND a.state = 'active' AND a.kind = 'person' AND NOT {is_stopped} AND s.account_id::text <> ALL (array_remove({left_out}, NULL)))"
        ));
    }
    format!("({}) IS NOT TRUE", somebody.join(" OR "))
}

fn left_out(but: &[(String, NotHe)], asked: &mut Asked<'_>) -> String {
    let each = but.iter().map(|(prefix, one)| match one {
        NotHe::Column(name) => format!("ARRAY[{prefix}{name}::text]"),
        NotHe::Steps(kind, steps) => {
            let (kind, steps) = (asked.params.add(*kind), asked.params.add(steps.clone()));
            format!("ARRAY(SELECT account_id::text FROM roka.step WHERE kind = {kind} AND record_id = {prefix}id AND step = ANY ({steps}))")
        }
    });
    let each: Vec<_> = each.collect();
    match each.is_empty() {
        true => "'{}'::text[]".to_owned(),
        false => format!("({})", each.join(" || ")),
    }
}

/// In SQL that all that this account holds is paused at that moment.
#[doc(hidden)]
pub fn is_stopped(account: &str, now: &str) -> String {
    format!(
        "EXISTS (SELECT FROM roka_permissions.pause p WHERE p.account_id = {account} AND p.role IS NULL AND p.ended_at IS NULL AND (p.until IS NULL OR p.until > {now}))"
    )
}

/// In SQL that whom this column names is there: a person whose account is active, and none of those who are left out.
#[doc(hidden)]
pub fn is_there(column: &str, but: &[(String, NotHe)], asked: &mut Asked<'_>) -> String {
    let left_out = left_out(but, asked);
    format!(
        "EXISTS (SELECT FROM roka_accounts.account a WHERE a.id = {column} AND a.state = 'active' AND a.kind = 'person' AND a.id::text <> ALL (array_remove({left_out}, NULL)))"
    )
}
