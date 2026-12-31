use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{
    Account, Event, Id, Outcome, Over, Permission, Record, Result, Role, Scope, Tx, check, refuse,
    rights_of,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    ADMINISTRATOR, Permissions,
    grants::{Given, end_grant, keep_one_administrator, put},
    pauses::{Of, Pause, begin, end, end_with},
    stand_ins::{StandIn, all_over, over, rights_changed, stands},
    told::{self, Because, counts, scope_of},
};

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
    /// Has one account stand in for another, in these of his roles, from then till then: as part of what the system does, which has its
    /// own rules for who may (a leave that was approved). While he has them he may do by them what the other may, and it is done as
    /// the other ([`Tx::by_right`]). Refused as [`crate::STANDING`] says. In the audit.
    fn stand_in(
        &self,
        who: InPlaceOf,
        roles: &[&Role],
        from: Timestamp,
        until: Timestamp,
    ) -> impl Future<Output = Result<StandIn>> + Send;
    /// He stands in no more, from now on; one that is over already changes nothing. In the audit.
    fn stand_in_over(&self, id: Id<StandIn>) -> impl Future<Output = Result<()>> + Send;
    /// Nothing he holds counts, till then or till it is said to ([`Permit::go_on`]): what he was given, what was shared with him, and what
    /// he has by standing in. He is not shut out: he signs in and sees what is his own. Refused of the last administrator. In the
    /// audit.
    fn pause(
        &self,
        account: Id<Account>,
        until: Option<Timestamp>,
        why: &str,
    ) -> impl Future<Output = Result<Pause>> + Send;
    /// The same of one role in one scope, whether he has it now or is given it before this is over.
    fn pause_role(
        &self,
        account: Id<Account>,
        what: (&Role, Scope),
        until: Option<Timestamp>,
        why: &str,
    ) -> impl Future<Output = Result<Pause>> + Send;
    /// It counts again, but for what another pause holds back; one that is over already changes nothing. In the audit.
    fn go_on(&self, id: Id<Pause>) -> impl Future<Output = Result<()>> + Send;
}

/// Who stands in for whom.
#[derive(Clone, Copy, Debug)]
pub struct InPlaceOf {
    pub by: Id<Account>,
    pub whom: Id<Account>,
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
        let role = role.name;
        let detail = json!({"role": role, "scope": scope, "place_kind": kind, "place_id": id, "below": below});
        let sql = "SELECT EXISTS (SELECT FROM roka_permissions.grant WHERE account_id = $1 AND role = $2 AND scope = $3 AND place_kind IS NOT DISTINCT FROM $4 AND place_id IS NOT DISTINCT FROM $5 AND below = $6 AND (begins_at IS NULL OR begins_at <= $7) AND until IS NULL AND ended_at IS NULL)";
        let with: [&(dyn roka_core::__private::ToSql + Sync); 7] =
            [&account, &role, &scope, &kind, &id, &below, &self.now()];
        let mut new = None;
        if !self.scalar::<bool>(sql, &with).await? {
            let given = Given {
                role: role.to_owned(),
                scope,
                place_kind: kind,
                place_id: id,
                below: Some(below),
                begins_at: None,
                until: None,
            };
            new = Some(put(self, account, &given).await?);
        }
        audited(self, "permissions.grant", account, detail).await?;
        rights_changed(self, account).await?;
        match new {
            Some(new) => told::grant(self, &new, Because::GrantBegan).await,
            None => Ok(()),
        }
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
        if role == ADMINISTRATOR.name && scope == Over::Everything {
            keep_one_administrator(self, account).await?;
        }
        let of = Of {
            role: role.to_owned(),
            scope,
            place: kind.clone().zip(id),
        };
        if let Some(gone) = end_grant(self, account, &of).await? {
            end_with(self, account, Some(&of)).await?;
            let detail = json!({"role": role, "scope": scope, "place_kind": kind, "place_id": id});
            audited(self, "permissions.take_role", account, detail).await?;
            rights_changed(self, account).await?;
            if counts(gone.begins_at, gone.until, self.now()) {
                told::grant(self, &gone, Because::GrantEnded).await?;
            }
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
        check(!permissions.is_empty(), "permissions_missing")?;
        let there: bool = self
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND kind <> 'guest')",
                &[&account],
            )
            .await?;
        check(there, "account_unknown")?;
        let names: Vec<String> = permissions.iter().map(|p| p.name.to_owned()).collect();
        let (by, now) = (self.caller().account, self.now());
        let detail =
            json!({"kind": T::NAME, "record_id": id.uuid(), "permissions": names, "until": until});
        self.execute(
            "INSERT INTO roka.share (account_id, kind, record_id, permissions, until, given_by, given_at, source) VALUES ($1, $2, $3, $4, $5, $6, $7, 'system') ON CONFLICT (account_id, kind, record_id, source) DO UPDATE SET permissions = excluded.permissions, until = excluded.until, given_by = excluded.given_by, given_at = excluded.given_at",
            &[&account, &T::NAME, &id.uuid(), &names, &until, &by, &now],
        )
        .await?;
        audited(self, "permissions.share", account, detail).await?;
        self.changed(rights_of(account));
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
            audited(self, "permissions.unshare", one.account_id, detail).await?;
            self.changed(rights_of(one.account_id));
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
            audited(self, "permissions.unshare", account, detail).await?;
            self.changed(rights_of(account));
            self.changed(roka_core::Topic::of(T::NAME, id.uuid()));
        }
        Ok(())
    }

    async fn take_all(&self, account: Id<Account>) -> Result<Vec<Given>> {
        Permissions::may_go(self, account).await?;
        let held: Vec<Given> = self
            .all(
                "UPDATE roka_permissions.grant SET ended_at = $2, ended_by = $3 WHERE account_id = $1 AND ended_at IS NULL RETURNING role, scope, place_kind, place_id, below, begins_at, until",
                &[&account, &self.now(), &self.caller().account],
            )
            .await?;
        self.execute(
            "UPDATE roka_permissions.pause SET ended_at = $2, ended_by = $3 WHERE account_id = $1 AND ended_at IS NULL AND role IS NOT NULL",
            &[&account, &self.now(), &self.caller().account],
        )
        .await?;
        audited(self, "permissions.take_all", account, json!({})).await?;
        all_over(self, account).await?;
        rights_changed(self, account).await?;
        let now = self.now();
        let gone = held
            .iter()
            .filter(|one| counts(one.begins_at, one.until, now));
        let gone = gone.map(|one| {
            let place = one.place_kind.clone().zip(one.place_id);
            let over = scope_of(one.scope, place, one.below.unwrap_or(true));
            (one.role.clone(), over)
        });
        let why = (Because::GrantEnded, account.uuid());
        told::grants(self, account, gone.collect(), why).await?;
        Ok(held)
    }

    async fn stand_in(
        &self,
        who: InPlaceOf,
        roles: &[&Role],
        from: Timestamp,
        until: Timestamp,
    ) -> Result<StandIn> {
        let roles = roles.iter().map(|role| role.name.to_owned()).collect();
        let stand_in = stands(self, who, roles, from, until).await?;
        let detail = serde_json::to_value(&stand_in)?;
        for account in [who.whom, who.by] {
            audited(self, "permissions.stand_in", account, detail.clone()).await?;
        }
        Ok(stand_in)
    }

    async fn stand_in_over(&self, id: Id<StandIn>) -> Result<()> {
        if let Some(gone) = over(self, id).await? {
            let detail = serde_json::to_value(&gone)?;
            for account in [gone.for_id, gone.by_id] {
                audited(self, "permissions.stand_in_over", account, detail.clone()).await?;
            }
        }
        Ok(())
    }

    async fn pause(
        &self,
        account: Id<Account>,
        until: Option<Timestamp>,
        why: &str,
    ) -> Result<Pause> {
        let pause = begin(self, account, None, until, why.to_owned()).await?;
        let detail = serde_json::to_value(&pause)?;
        audited(self, "permissions.pause", account, detail).await?;
        Ok(pause)
    }

    async fn pause_role(
        &self,
        account: Id<Account>,
        (role, scope): (&Role, Scope),
        until: Option<Timestamp>,
        why: &str,
    ) -> Result<Pause> {
        let (scope, kind, id, _) = parts(&scope);
        let of = Of {
            role: role.name.to_owned(),
            scope,
            place: kind.zip(id),
        };
        let pause = begin(self, account, Some(of), until, why.to_owned()).await?;
        let detail = serde_json::to_value(&pause)?;
        audited(self, "permissions.pause", account, detail).await?;
        Ok(pause)
    }

    async fn go_on(&self, id: Id<Pause>) -> Result<()> {
        if let Some(ended) = end(self, id).await? {
            let detail = serde_json::to_value(&ended)?;
            audited(self, "permissions.go_on", ended.account_id, detail).await?;
        }
        Ok(())
    }
}

async fn audited(
    tx: &Tx,
    action: &'static str,
    account: Id<Account>,
    detail: serde_json::Value,
) -> Result<()> {
    let proves = tx.proves().await?;
    let (caller, now) = (tx.who_did_it(), tx.now());
    let grants = tx.by_first_right().grants;
    tx.with_commit(|last| {
        let mut event = Event::new(action, Outcome::Done);
        event.record = Some(("account", account.uuid()));
        event.detail = Some(detail);
        event.grants = grants;
        event.write(last, &caller, now, &proves);
    });
    Ok(())
}

fn parts(scope: &Scope) -> (Over, Option<String>, Option<Uuid>, bool) {
    match scope {
        Scope::Everything => (Over::Everything, None, None, true),
        Scope::Own => (Over::Own, None, None, true),
        Scope::Place { kind, id, below } => (Over::Place, Some(kind.clone()), Some(*id), *below),
    }
}
