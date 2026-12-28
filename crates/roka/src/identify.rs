use std::sync::Arc;

use futures_util::future::BoxFuture;
use roka_accounts::{Accounts, BEHIND, Session, digest};
use roka_core::{Caller, Context, Held, Marks, Origin, Refusal, Result, Seen, Way};
use roka_database::Batch;
use roka_permissions::Permissions;
use roka_web::{Identify, Proof};

/// Who is calling, and what he holds, in one trip to the database.
pub(crate) struct Identifier {
    pub accounts: Arc<Accounts>,
    pub permissions: Arc<Permissions>,
}

impl Identify for Identifier {
    fn identify<'a>(
        &'a self,
        cx: &'a Context,
        proof: Proof<'a>,
        origin: Origin,
        seen: bool,
        himself: bool,
    ) -> BoxFuture<'a, Result<Caller>> {
        Box::pin(async move {
            let (secret, bearer) = match proof {
                Proof::Cookie(secret) => (secret, false),
                Proof::Bearer(secret) => (secret, true),
            };
            // Nobody sits in the seat of another in the real system, whatever a session says.
            let himself = himself || !cx.system.is_develop();
            let shown = (secret, bearer);
            let mut former = false;
            let mut row = self.row(cx, shown, (former, himself)).await?;
            if row.is_none() {
                former = true;
                row = self.row(cx, shown, (former, himself)).await?;
            }
            let (mut session, (mut held, mut marks)) = self.read(cx, row).await?;
            if session.seat.is_some() {
                // Whether he may is asked of him, and not of whom he sits as: he is himself again at once where he may not any more.
                let own = if himself {
                    None
                } else {
                    let row = self.row(cx, shown, (former, true)).await?;
                    Some(self.read(cx, row).await?)
                };
                let his = own.as_ref().map_or(&held, |(_, (held, _))| held);
                if !cx.system.is_develop() || !his.reach(crate::seats::TRY_OUT.name).everything {
                    if let Some(own) = own {
                        (session, (held, marks)) = own;
                    }
                    session.seat = None;
                }
            }
            // Whatever stands there for him, a guest holds nothing.
            if session.guest {
                held = roka_core::Held::default();
            }
            if let Some(only) = &session.only {
                held = held.only(only.iter().cloned().collect());
            }
            if seen && !former {
                self.accounts.seen(cx, &session, secret).await?;
            }
            let (is_key, program) = (session.key.is_some(), session.program);
            let assistant = session.tools.is_some();
            // What is done for him in turn is not done for another as well: of three nobody could say who let it be done, and no
            // more than two are written down.
            if program || is_key || assistant || session.looker.is_some() {
                held = held.by_himself();
            }
            Ok(Caller {
                account: Some(session.account),
                way: match (program, assistant) {
                    (true, _) => Way::Program,
                    (false, true) => Way::Assistant,
                    (false, false) => Way::Person,
                },
                // Which assistant it is, as the key of a program is.
                key: session.key.or(assistant.then_some(session.id)),
                held,
                origin,
                session: (!is_key && !assistant).then(|| digest(secret)),
                bearer,
                confirmed: session.confirmed,
                cause: String::new(),
                second_factor_missing: session.wants_second,
                acting: session.looker,
                seat: session.seat,
                language: session.language,
                tools: session.tools,
                former,
                shut: false,
                guest: session.guest,
                until: Some(session.until),
                seen: Some(Seen::now(marks)),
            })
        })
    }
}

impl Identifier {
    async fn read(
        &self,
        cx: &Context,
        row: Option<tokio_postgres::Row>,
    ) -> Result<(Session, (Held, Marks))> {
        let session = self.accounts.found(row.as_ref())?;
        let row = row.ok_or_else(Refusal::not_signed_in)?;
        let held = self.permissions.held_in(&cx.write, &row, BEHIND).await?;
        Ok((session, held))
    }

    /// Who he is and what he holds, in one statement: the session is looked up once.
    async fn row(
        &self,
        cx: &Context,
        shown: (&str, bool),
        how: (bool, bool),
    ) -> Result<Option<tokio_postgres::Row>> {
        let mut batch = Batch::default();
        let holds = Permissions::columns("s.account_id", "$3");
        self.accounts.ask(&mut batch, shown, how, cx.now(), &holds);
        // Not a copy that follows the database: a session that was just begun is not there yet.
        let db = cx.write.get().await?;
        let got = batch.alone(&db).await?.into_iter().next();
        Ok(got.and_then(|got| got.rows().into_iter().next()))
    }
}

/// Who somebody is and what he holds, looked up without his asking: to look whether he sees what he is told of.
pub(crate) struct Holders(pub Arc<Permissions>);

impl roka_core::Callers for Holders {
    fn caller<'a>(
        &'a self,
        cx: &'a Context,
        account: roka_core::Id<roka_core::Account>,
    ) -> BoxFuture<'a, Result<Caller>> {
        Box::pin(async move {
            let mut batch = Batch::default();
            // Whether his account is shut (nothing is done in the name of a guest but what he asks for himself), the language he chose, and what he holds, in one statement.
            batch.read(
                "holder",
                format!(
                    "SELECT NOT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active' AND kind <> 'guest'), (SELECT language FROM roka_accounts.account WHERE id = $1), {}",
                    Permissions::columns("$1", "$2")
                ),
                vec![Box::new(account), Box::new(cx.now())],
            );
            let got = {
                let db = cx.write.get().await?;
                batch.alone(&db).await?
            };
            let rows = got
                .into_iter()
                .next()
                .map(roka_database::Got::rows)
                .unwrap_or_default();
            let (shut, language, held) = match rows.first() {
                Some(row) => (
                    row.try_get(0)?,
                    row.try_get(1)?,
                    self.0.held_in(&cx.write, row, 2).await?.0,
                ),
                None => (true, None, roka_core::Held::default()),
            };
            Ok(Caller {
                account: Some(account),
                held,
                language,
                shut,
                ..Caller::default()
            })
        })
    }

    fn callers<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        accounts: &'a [roka_core::Id<roka_core::Account>],
    ) -> BoxFuture<'a, Result<Vec<Caller>>> {
        Box::pin(self.0.callers(db, accounts))
    }

    fn who_might<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        permissions: &'a [&'a str],
        kind: &'a str,
        records: &'a [uuid::Uuid],
    ) -> BoxFuture<'a, Result<Vec<Caller>>> {
        Box::pin(self.0.who_might(db, permissions, kind, records))
    }

    fn nobody_holds(
        &self,
        permission: roka_core::Permission,
        over: Option<&roka_core::ReachedBy>,
        but: &[(String, roka_core::NotHe)],
        asked: &mut roka_core::Asked<'_>,
    ) -> String {
        roka_permissions::nobody(permission, over, but, asked)
    }

    fn sooner_or_later<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        account: roka_core::Id<roka_core::Account>,
        but: &'a [String],
    ) -> BoxFuture<'a, Result<roka_core::Held>> {
        Box::pin(self.0.sooner_or_later(db, account, but))
    }

    fn lasts_as_long<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        other: roka_core::Id<roka_core::Account>,
        one: roka_core::Id<roka_core::Account>,
        but: &'a [String],
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(self.0.lasts_as_long(db, other, one, but))
    }

    fn holds_no_more_meanwhile<'a>(
        &'a self,
        tx: &'a roka_core::Tx,
        account: roka_core::Id<roka_core::Account>,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(Permissions::holds_no_more_meanwhile(tx, account))
    }

    fn holders<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        role: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Caller>>> {
        Box::pin(self.0.holders(db, role))
    }

    fn changes_at<'a>(
        &'a self,
        cx: &'a Context,
        account: roka_core::Id<roka_core::Account>,
        since: jiff::Timestamp,
    ) -> BoxFuture<'a, Result<Option<jiff::Timestamp>>> {
        Box::pin(Permissions::changes_at(cx, account, since))
    }

    fn knows(&self, permission: &str) -> bool {
        self.0.find(permission).is_some()
    }
}
