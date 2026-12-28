//! Signing in by a link that goes to one's address: for whoever comes now and then and keeps no password in mind. It is good once
//! and for a short while. It shows that he reads the mail of the address, as a link to set a password does, and no more: who has a
//! second factor shows that too, and what asks that it is he asks him for more.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{Account, Caller, Event, Id, Outcome, Refusal, Result, Schema, Tx, refuse};
use roka_database::{Batch, Got, Mode, Tx as Db};
use roka_web::{Json, Visit};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    Accounts,
    links::{self, Address, Purpose, VOID},
    message::What,
    sessions::{self, By, Opening, Showed, SignedIn, admit, digest},
    signing_in::{ACCOUNT_LOCK, Second, second},
};

/// So many wrong codes of a second factor a link takes.
const MOST_WRONG: i16 = 5;

impl Accounts {
    fn by_mail(&self) -> Result<()> {
        if self.settings().mail_sign_in {
            return Ok(());
        }
        Err(Refusal::new(403, "mail_sign_in_off").into())
    }
}

/// Sends a letter with a link to sign in by, if the address is one of an account; the answer is the same where it is not.
pub(crate) async fn begin(tx: Tx, Json(input): Json<Address>) -> Result<()> {
    tx.shared::<Accounts>()?.by_mail()?;
    links::to_whose_it_is(&tx, &input, Purpose::SignIn, What::SignIn).await
}

#[derive(Deserialize, Schema)]
#[schema(name = "MailLogin")]
pub(crate) struct Login {
    /// What stands behind the `#` of the link.
    #[check(length = 1..=200)]
    secret: String,
    /// Asked for with `code_required`: of the telephone's authenticator, or one that was written down.
    code: Option<String>,
    /// Signing in on a device, as he calls it: the answer has a token, and no cookie is set.
    #[check(length = 1..=100)]
    device: Option<String>,
}

struct Open {
    id: Uuid,
    account: Id<Account>,
    address: String,
}

/// Lets in whoever has the link; who has a second factor shows it too, and the link stays good until he does or was wrong too often.
pub(crate) async fn login(visit: Visit, Json(input): Json<Login>) -> Result<SignedIn> {
    let (cx, caller) = (visit.context(), visit.caller());
    let accounts: Arc<Accounts> = cx.shared()?;
    accounts.by_mail()?;
    let now = cx.now();
    let proves = cx.proves().await?;
    let tx = Db::begin(&cx.write, Mode::Write).await?;
    let open = look(&tx, &digest(&input.secret), now).await?;
    let who = Caller {
        account: open.as_ref().map(|open| open.account),
        ..caller.clone()
    };
    let refused = async |code: &str| {
        let mut event = Event::new("accounts.mail_login", Outcome::Refused);
        event.codes = vec![code.to_owned()];
        cx.record(&who, event).await;
    };
    let Some(open) = open else {
        drop(tx);
        refused(VOID).await;
        return Err(refuse(VOID));
    };
    // The account may be shut since, or have another address.
    let Some(admitted) = admit(&tx, open.account, By::Address(open.address)).await? else {
        drop(tx);
        refused(VOID).await;
        return Err(refuse(VOID));
    };
    let mut last = Batch::default();
    let both = match second(cx, &tx, open.account, input.code.as_deref(), now).await? {
        Second::None => false,
        Second::Used(used) => {
            last = used;
            true
        }
        Second::Missing => return Err(Refusal::new(401, "code_required").into()),
        Second::Wrong => {
            last.change(
                "a link",
                Some(1),
                "UPDATE roka_accounts.link SET wrong = wrong + 1 WHERE id = $1",
                vec![Box::new(open.id)],
            );
            tx.commit(last).await?;
            refused("code_wrong").await;
            return Err(Refusal::new(401, "code_wrong").into());
        }
    };
    let opening = Opening::of(caller, input.device);
    let showed = Showed {
        second: both,
        himself: both,
    };
    sessions::begin(&mut last, &opening, admitted, now, showed);
    // This one, and what else he asked for to sign in by.
    last.change(
        "links",
        None,
        "UPDATE roka_accounts.link SET until = $2 WHERE account_id = $1 AND purpose = 'sign_in' AND until > $2",
        vec![Box::new(open.account), Box::new(now)],
    );
    Event::new("accounts.mail_login", Outcome::Done).write(&mut last, &who, now, &proves);
    tx.commit(last).await?;
    Ok(opening.done())
}

/// The link, if it still opens. Of two who come with it at once the second finds none: it is not waited for, since whoever sets a
/// password by another link holds this one and waits for those who sign in.
async fn look(tx: &Db, secret: &[u8], now: Timestamp) -> Result<Option<Open>> {
    let mut ask = Batch::default();
    ask.read(
        "a link",
        "SELECT pg_advisory_xact_lock_shared($1, hashtext((SELECT account_id::text FROM roka_accounts.link WHERE digest = $2)))",
        vec![Box::new(ACCOUNT_LOCK), Box::new(secret.to_vec())],
    );
    ask.read(
        "a link",
        "SELECT id, account_id, address FROM roka_accounts.link WHERE digest = $1 AND purpose = 'sign_in' AND account_id IS NOT NULL AND address IS NOT NULL AND until > $2 AND wrong < $3 FOR UPDATE SKIP LOCKED",
        vec![Box::new(secret.to_vec()), Box::new(now), Box::new(MOST_WRONG)],
    );
    let rows = tx.send(ask).await?.pop().map(Got::rows).unwrap_or_default();
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    Ok(Some(Open {
        id: row.try_get(0)?,
        account: row.try_get(1)?,
        address: row.try_get(2)?,
    }))
}
