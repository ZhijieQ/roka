use std::sync::Arc;

use futures_util::future::BoxFuture;
use roka_accounts::{Accounts, digest};
use roka_core::{Caller, Context, Origin, Result, Way};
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
    ) -> BoxFuture<'a, Result<Caller>> {
        Box::pin(async move {
            let now = cx.now();
            let mut batch = Batch::default();
            let (secret, bearer) = match proof {
                Proof::Cookie(secret) => (secret, false),
                Proof::Bearer(secret) => (secret, true),
            };
            // Who he is and what he holds, in one statement: the session is looked up once.
            let holds = Permissions::columns("s.account_id", "$3");
            self.accounts.ask(&mut batch, secret, bearer, now, &holds);
            // Not a copy that follows the database: a session that was just begun is not there yet.
            let got = {
                let db = cx.write.get().await.map_err(roka_database::Error::from)?;
                batch.alone(&db).await?
            };
            let rows = got
                .into_iter()
                .next()
                .map(roka_database::Got::rows)
                .unwrap_or_default();
            let session = self.accounts.found(rows.first())?;
            let mut held = self.permissions.held_in(&cx.write, &rows[0], 9).await?;
            if let Some(only) = &session.only {
                held = held.only(only.iter().cloned().collect());
            }
            if seen {
                self.accounts.seen(cx, &session, secret).await?;
            }
            let is_key = session.key.is_some();
            let assistant = session.tools.is_some();
            Ok(Caller {
                account: Some(session.account),
                way: match (is_key, assistant) {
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
                acting: None,
                language: session.language,
                tools: session.tools,
                shut: false,
            })
        })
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
            // Whether his account is shut, the language he chose, and what he holds, in one statement.
            batch.read(
                "holder",
                format!(
                    "SELECT NOT EXISTS (SELECT FROM roka_accounts.account WHERE id = $1 AND state = 'active'), (SELECT language FROM roka_accounts.account WHERE id = $1), {}",
                    Permissions::columns("$1", "$2")
                ),
                vec![Box::new(account), Box::new(cx.now())],
            );
            let got = {
                let db = cx.write.get().await.map_err(roka_database::Error::from)?;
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
                    self.0.held_in(&cx.write, row, 2).await?,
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

    fn held<'a>(
        &'a self,
        db: &'a roka_core::Reader,
        account: roka_core::Id<roka_core::Account>,
    ) -> BoxFuture<'a, Result<roka_core::Held>> {
        Box::pin(self.0.held(db, account))
    }

    fn knows(&self, permission: &str) -> bool {
        self.0.find(permission).is_some()
    }
}
