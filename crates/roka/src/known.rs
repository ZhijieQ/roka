//! What the system knows of somebody, out of the same list that says what goes when he closes his account: the records that are
//! about him ([`roka_core::Resource::subject`]) with their personal fields (`#[record(personal)]`), and what each module said it keeps of
//! him ([`roka_web::Module::personal`]). He is shown before he goes what goes, what is emptied and what stays and why; and he may
//! take all of it away as JSON. Whoever manages accounts may do both for another who holds no more than he.

use std::sync::Arc;

use jiff::{Timestamp, civil::Time};
use roka_accounts::{LoginKind, Looks, MANAGE_ACCOUNTS, SetRight};
use roka_core::{
    Account, CallersOf, Departure, Id, Leaves, Reader, Record, Refusal, Result, Schema, Scope,
    Sought, Tx,
};
use roka_notices::{Notice, Notify as _};
use roka_permissions::who_holds;
use roka_web::{Json, Module, Path, Personal, SIGNED_IN, get, post};
use roka_words::Text;
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Most lines of what he did that are given.
const MOST_DONE: i64 = 10_000;

/// What the modules keep of people, as they said it.
pub(crate) struct Known(pub Vec<Personal>);

/// Roka's own.
fn of_roka() -> Vec<Personal> {
    vec![
        Personal {
            name: "account",
            about: "Your account: how you sign in, here and elsewhere, your password, telephone number, second factors, passkeys, and where you are signed in",
            stays: None,
            export: Some(Arc::new(|db, account| Box::pin(account_of(db, account)))),
        },
        Personal {
            name: "notices",
            about: "What you were told, and how and when you chose to be told",
            stays: None,
            export: Some(Arc::new(|db, account| Box::pin(notices_of(db, account)))),
        },
        Personal {
            name: "audit",
            about: "What you did, without what you asked for that is not for you to see",
            stays: Some(
                "It stays under your number, without where you came from or with what: what was done has to be known later",
            ),
            export: Some(Arc::new(|db, account| Box::pin(done_by(db, account)))),
        },
    ]
}

pub(crate) fn module() -> Module {
    Module::new("known")
        .hears(|tx: Tx, left: Arc<Leaves>| async move {
            if left.how == Departure::Closed {
                forget_owned(&tx, left.account).await?;
            }
            Ok(())
        })
        .hears(|tx: Tx, looks: Arc<Looks>| async move { told_of_looking(&tx, &looks).await })
        .hears(|tx: Tx, it: Arc<SetRight>| async move { told_of_his_login(&tx, &it).await })
        .notices(&[
            "roka.accounts.email_set",
            "roka.accounts.looked_at",
            "roka.accounts.looks",
            "roka.accounts.number_set",
            "roka.accounts.username_set",
        ])
        .routes([
            get("/api/me/close", SIGNED_IN, preview_mine).named("preview_mine"),
            // What is given is not kept as the answer to the same request: it would be one more copy of it.
            post("/api/me/known", SIGNED_IN, export_mine)
                .always("what is known is given out at any time")
                .named("export_mine")
                .confirmed()
                .shown_once()
                .repeatable("it gives what there is"),
            get("/api/accounts/{id}/close", MANAGE_ACCOUNTS, preview_of).named("preview_of"),
            post("/api/accounts/{id}/known", MANAGE_ACCOUNTS, export_of)
                .always("what is known is given out at any time")
                .named("export_of")
                .confirmed()
                .shown_once()
                .repeatable("it gives what there is"),
        ])
}

/// The one somebody looks as is told who and why; and so is everybody else who looks after the accounts.
async fn told_of_looking(tx: &Tx, looks: &Looks) -> Result<()> {
    let name = async |account| {
        let his = roka_accounts::beside::logins(tx, account).await?;
        Ok::<_, roka_core::Error>(his.called().unwrap_or_default())
    };
    let with = json!({
        "by": name(looks.by).await?,
        "as": name(looks.as_account).await?,
        "why": looks.why,
        "until": Text::moment(looks.until),
    });
    let his = Notice::words("roka.accounts.looked_at", with.clone());
    tx.notify(looks.as_account, his)?;
    for account in who_holds(tx, MANAGE_ACCOUNTS, Scope::Everything).await? {
        if account != looks.by && account != looks.as_account {
            tx.notify(account, Notice::words("roka.accounts.looks", with.clone()))?;
        }
    }
    Ok(())
}

/// Whose login somebody else has put right is told by whom, and what it is now.
async fn told_of_his_login(tx: &Tx, it: &SetRight) -> Result<()> {
    let his = roka_accounts::beside::logins(tx, it.account).await?;
    let (kind, now) = match it.what {
        LoginKind::Username => ("roka.accounts.username_set", his.username),
        LoginKind::Email => ("roka.accounts.email_set", his.email),
        LoginKind::Number => ("roka.accounts.number_set", None),
    };
    let by = roka_accounts::beside::logins(tx, it.by).await?.called();
    tx.notify(
        it.account,
        Notice::words(kind, json!({"by": by, "now": now})),
    )
}

/// What a record about him says of him goes: its personal fields are emptied.
async fn forget_owned(tx: &Tx, account: Id<Account>) -> Result<()> {
    let kinds: Vec<_> = tx.context().kinds.all().copied().collect();
    for kind in &kinds {
        if kind.subject.is_some() && !kind.personal.is_empty() {
            (kind.forget)(tx.clone(), account).await?;
        }
    }
    // What the parts of a record about him say of him goes with it.
    let parts: Vec<_> = tx.context().kinds.parts().copied().collect();
    for part in parts {
        if part.about && !part.personal.is_empty() {
            (part.forget)(tx.clone(), account).await?;
        }
    }
    tx.forgets_in_audit(account).await
}

#[derive(Serialize, Schema)]
#[schema(name = "ClosingSeen")]
pub(crate) struct Preview {
    /// Goes with the account.
    goes: Vec<Part>,
    /// Records about him: they stay, with what they say of him emptied.
    emptied: Vec<Records>,
    /// Stays, and why.
    stays: Vec<Part>,
}

#[derive(Serialize, Schema)]
#[schema(name = "KnownPart")]
pub(crate) struct Part {
    name: String,
    about: String,
    /// Why it stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Serialize, Schema)]
#[schema(name = "KnownRecords")]
pub(crate) struct Records {
    kind: String,
    count: i64,
    /// What is emptied in each; none: they stay as they are, for they say nothing more of him than that they are his.
    fields: Vec<String>,
}

/// The parts with personal fields of records that say whom they are about, by their tables.
fn personal_parts(db: &Reader) -> Vec<roka_core::PartKind> {
    let mut parts: Vec<_> = db
        .context()
        .kinds
        .parts()
        .copied()
        .filter(|p| p.about && !p.personal.is_empty())
        .collect();
    parts.sort_by_key(|p| p.table);
    parts
}

async fn preview(db: &Reader, account: Id<Account>) -> Result<Preview> {
    let known: Arc<Known> = db.shared()?;
    let (mut goes, mut stays) = (Vec::new(), Vec::new());
    for part in of_roka().iter().chain(&known.0) {
        let shown = Part {
            name: part.name.to_owned(),
            about: part.about.to_owned(),
            why: part.stays.map(str::to_owned),
        };
        match part.stays {
            None => goes.push(shown),
            Some(_) => stays.push(shown),
        }
    }
    let mut emptied = Vec::new();
    let mut kinds: Vec<_> = db.context().kinds.all().copied().collect();
    kinds.sort_by_key(|k| k.name);
    for kind in kinds.into_iter().filter(|k| k.subject.is_some()) {
        let count = (kind.owned)(db.clone(), account).await?;
        if count > 0 {
            emptied.push(Records {
                kind: kind.name.to_owned(),
                count,
                fields: kind.personal.iter().map(|f| (*f).to_owned()).collect(),
            });
        }
    }
    // the parts of those records that speak of him, by their tables
    for part in personal_parts(db) {
        let count = (part.owned)(db.clone(), account).await?;
        if count > 0 {
            emptied.push(Records {
                kind: part.table.to_owned(),
                count,
                fields: part.personal.iter().map(|f| (*f).to_owned()).collect(),
            });
        }
    }
    Ok(Preview {
        goes,
        emptied,
        stays,
    })
}

async fn everything(db: &Reader, account: Id<Account>) -> Result<Value> {
    let known: Arc<Known> = db.shared()?;
    let mut parts = Map::new();
    for part in of_roka().iter().chain(&known.0) {
        if let Some(export) = &part.export {
            parts.insert(part.name.to_owned(), export(db.clone(), account).await?);
        }
    }
    let mut records = Map::new();
    let mut kinds: Vec<_> = db.context().kinds.all().copied().collect();
    kinds.sort_by_key(|k| k.name);
    for kind in kinds.into_iter().filter(|k| k.subject.is_some()) {
        let all = (kind.export)(db.clone(), account).await?;
        if !all.is_empty() {
            records.insert(kind.name.to_owned(), Value::Array(all));
        }
    }
    for part in personal_parts(db) {
        let all = (part.export)(db.clone(), account).await?;
        if !all.is_empty() {
            records.insert(part.table.to_owned(), Value::Array(all));
        }
    }
    Ok(json!({ "id": account, "at": db.now(), "known": parts, "records": records }))
}

async fn preview_mine(db: Reader) -> Result<Json<Preview>> {
    let me = db.account()?;
    Ok(Json(preview(&db, me).await?))
}

/// All that is known of him, as JSON; that he asked for it is in the audit.
async fn export_mine(tx: Tx) -> Result<Json<Value>> {
    let me = tx.account()?;
    tx.about("account", me);
    Ok(Json(everything(&tx, me).await?))
}

/// Whoever manages accounts sees of another only where that one holds no more than he.
async fn may_see(db: &Reader, account: Id<Account>) -> Result<()> {
    db.require_everywhere(MANAGE_ACCOUNTS)?;
    let callers: Arc<CallersOf> = db.shared()?;
    if roka_accounts::beside::standing(db, account)
        .await?
        .is_none()
    {
        return Err(Refusal::not_found().into());
    }
    callers
        .no_more_than_caller(db, account, MANAGE_ACCOUNTS)
        .await
}

async fn preview_of(db: Reader, Path(account): Path<Id<Account>>) -> Result<Json<Preview>> {
    may_see(&db, account).await?;
    Ok(Json(preview(&db, account).await?))
}

async fn export_of(tx: Tx, Path(account): Path<Id<Account>>) -> Result<Json<Value>> {
    may_see(&tx, account).await?;
    tx.about("account", account);
    Ok(Json(everything(&tx, account).await?))
}

#[derive(Serialize, Record)]
struct Login {
    value: String,
    kind: String,
    verified_at: Option<Timestamp>,
}

#[derive(Serialize, Record)]
struct Way {
    kind: String,
    name: Option<String>,
    agent: String,
    begun_at: Timestamp,
    seen_at: Timestamp,
}

#[derive(Serialize, Record)]
struct Key {
    name: String,
    created_at: Timestamp,
    used_at: Option<Timestamp>,
}

#[derive(Serialize, Record)]
struct Number {
    value: String,
    since: Option<Timestamp>,
}

#[derive(Serialize, Record)]
struct Elsewhere {
    issuer: String,
    subject: String,
    since: Timestamp,
}

#[derive(Serialize, Record)]
struct Quiet {
    starts: Time,
    ends: Time,
    zone: String,
}

#[derive(Serialize, Record)]
struct Itself {
    state: String,
    language: Option<String>,
    time_zone: Option<String>,
    created_at: Timestamp,
    has_password: bool,
    has_second_factor: bool,
}

/// What the pages remember for him.
#[derive(Serialize, Record)]
struct Kept {
    name: String,
    value: Value,
    at: Timestamp,
}

async fn account_of(db: Reader, account: Id<Account>) -> Result<Value> {
    let itself: Itself = db
        .one(
            "SELECT state, language, time_zone, created_at, password IS NOT NULL AS has_password, EXISTS (SELECT FROM roka_accounts.factor WHERE account_id = a.id AND since IS NOT NULL) AS has_second_factor FROM roka_accounts.account a WHERE id = $1",
            &[&account],
        )
        .await?;
    let logins: Vec<Login> = db
        .all(
            "SELECT value, kind, verified_at FROM roka_accounts.login WHERE account_id = $1 ORDER BY kind",
            &[&account],
        )
        .await?;
    let ways: Vec<Way> = db
        .all(
            "SELECT kind, name, agent, begun_at, seen_at FROM roka_accounts.session WHERE account_id = $1 ORDER BY begun_at",
            &[&account],
        )
        .await?;
    let passkeys: Vec<Key> = db
        .all(
            "SELECT name, created_at, used_at FROM roka_accounts.passkey WHERE account_id = $1 ORDER BY created_at",
            &[&account],
        )
        .await?;
    let numbers: Vec<Number> = db
        .all(
            "SELECT value, since FROM roka_accounts.number WHERE account_id = $1",
            &[&account],
        )
        .await?;
    let kept: Vec<Kept> = db
        .all(
            "SELECT name, value, at FROM roka_accounts.kept WHERE account_id = $1 ORDER BY name",
            &[&account],
        )
        .await?;
    let elsewhere: Vec<Elsewhere> = db
        .all(
            "SELECT issuer, subject, since FROM roka_accounts.identity WHERE account_id = $1 ORDER BY since",
            &[&account],
        )
        .await?;
    Ok(
        json!({ "account": itself, "logins": logins, "elsewhere": elsewhere, "numbers": numbers, "sessions": ways, "passkeys": passkeys, "kept": kept }),
    )
}

#[derive(Serialize, Record)]
struct Told {
    kind: String,
    said: Value,
    link: Option<String>,
    at: Timestamp,
    read_at: Option<Timestamp>,
}

#[derive(Serialize, Record)]
struct Chose {
    kind: String,
    channel: String,
}

async fn notices_of(db: Reader, account: Id<Account>) -> Result<Value> {
    db.undo_rows("notices", account.uuid()).await?;
    let told: Vec<Told> = db
        .all(
            "SELECT kind, said, link, at, read_at FROM roka_notices.notice WHERE account_id = $1 ORDER BY id",
            &[&account],
        )
        .await?;
    let chosen: Vec<Chose> = db
        .all(
            "SELECT kind, channel FROM roka_notices.choice WHERE account_id = $1 ORDER BY kind, channel",
            &[&account],
        )
        .await?;
    let quiet: Option<Quiet> = db
        .maybe(
            "SELECT starts, ends, zone FROM roka_notices.quiet WHERE account_id = $1",
            &[&account],
        )
        .await?;
    Ok(json!({ "told": told, "chosen": chosen, "quiet": quiet }))
}

#[derive(Serialize, Record)]
struct Done {
    #[serde(skip)]
    id: uuid::Uuid,
    at: Timestamp,
    action: String,
    outcome: String,
    kind: Option<String>,
    record_id: Option<uuid::Uuid>,
}

/// What he did, the newest first, ten thousand lines at most: and whether there is more.
async fn done_by(db: Reader, account: Id<Account>) -> Result<Value> {
    let sought = Sought {
        names: Some(account.uuid()),
        stops: false,
        ..Sought::newest("audit", MOST_DONE as usize + 1)
    };
    let sql = "SELECT id, at, action, outcome, kind, record_id FROM roka.audit WHERE account_id = $1 AND NOT (outcome = 'refused' AND codes = ARRAY['not_found'] AND record_id IS NOT NULL) AND ($3::uuid IS NULL OR id < $3) ORDER BY id DESC LIMIT $2";
    let place = |one: &Done| (0, one.id);
    let (done, _) = db
        .in_order(sought, place, (sql, &[&account, &(MOST_DONE + 1)]))
        .await?;
    let more = done.len() as i64 > MOST_DONE;
    let done: Vec<&Done> = done.iter().take(MOST_DONE as usize).collect();
    Ok(json!({ "lines": done, "more": more }))
}
