//! The systems people sign in to by their account here, as an administrator puts them down.

use std::sync::Arc;

use base64::{Engine as _, prelude::BASE64_STANDARD};
use jiff::{SignedDuration, Timestamp};
use roka_accounts::digest;
use roka_calls::Outgoing;
use roka_core::{
    Account, Fault, Id, Reader, Record, Refusal, Result, Schema, Tx, WhoTheyAre, changed, check,
};
use roka_web::{Created, Json, Path};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    MANAGE,
    asking::base,
    clients::{Client, fits_system},
    keys,
    who::judge,
};

/// The most a picture has, in bytes.
const PICTURE: usize = 64 << 10;
/// How the pictures begin that are taken, by what they are.
const PICTURES: [(&str, &[u8]); 3] = [
    ("image/png", b"\x89PNG\r\n\x1a\n"),
    ("image/jpeg", b"\xff\xd8\xff"),
    ("image/webp", b"RIFF"),
];

#[derive(Serialize, Schema)]
pub(crate) struct SystemSecret {
    made_at: Timestamp,
    /// None: until there is another.
    until: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
pub(crate) struct SystemSeen {
    /// `client_id`, as the other system is to write it down.
    id: Id<Client>,
    name: String,
    /// `data:image/png;base64,…`
    picture: Option<String>,
    /// It keeps no secret, and goes by PKCE alone.
    public: bool,
    /// Off: nobody signs in to it.
    active: bool,
    redirect_uris: Vec<String>,
    after_logout_uris: Vec<String>,
    logout_uri: Option<String>,
    asks: bool,
    tells_groups: bool,
    tells_roles: bool,
    everybody: bool,
    group_ids: Vec<Uuid>,
    roles: Vec<String>,
    account_ids: Vec<Id<Account>>,
    created_at: Timestamp,
    created_by: Option<Id<Account>>,
    /// Those that are good, the newest first.
    secrets: Vec<SystemSecret>,
    /// How many people are signed in to it now.
    signed_in: i64,
}

#[derive(Record)]
struct Row {
    id: Id<Client>,
    name: String,
    picture: Option<String>,
    public: bool,
    on_since: Option<Timestamp>,
    redirect_uris: Vec<String>,
    after_logout_uris: Vec<String>,
    logout_uri: Option<String>,
    asks: bool,
    tells_groups: bool,
    tells_roles: bool,
    everybody: bool,
    group_ids: Vec<Uuid>,
    roles: Vec<String>,
    account_ids: Vec<Id<Account>>,
    created_at: Timestamp,
    created_by: Option<Id<Account>>,
    signed_in: i64,
}

#[derive(Record)]
struct Secret {
    client_id: Id<Client>,
    made_at: Timestamp,
    until: Option<Timestamp>,
}

async fn seen(db: &Reader, one: Option<Id<Client>>) -> Result<Vec<SystemSeen>> {
    let rows: Vec<Row> = db
        .all(
            "SELECT c.id, c.name, c.picture, c.public, c.on_since, c.redirect_uris, c.after_logout_uris, c.logout_uri, c.asks, c.tells_groups, c.tells_roles, c.everybody, c.group_ids, c.roles, c.account_ids, c.created_at, c.created_by, (SELECT count(DISTINCT s.account_id) FROM roka_accounts.session s WHERE s.client_id = c.id AND s.kind = 'system' AND s.refresh_until > $2) AS signed_in
             FROM roka_oauth.client c WHERE c.kind = 'system' AND ($1::uuid IS NULL OR c.id = $1) ORDER BY c.created_at, c.id",
            &[&one, &db.now()],
        )
        .await?;
    let secrets: Vec<Secret> = db
        .all(
            "SELECT client_id, made_at, until FROM roka_oauth.secret WHERE ($1::uuid IS NULL OR client_id = $1) AND (until IS NULL OR until > $2) ORDER BY made_at DESC, id DESC",
            &[&one, &db.now()],
        )
        .await?;
    let all = rows.into_iter().map(|row| SystemSeen {
        id: row.id,
        name: row.name,
        picture: row.picture,
        public: row.public,
        active: row.on_since.is_some(),
        redirect_uris: row.redirect_uris,
        after_logout_uris: row.after_logout_uris,
        logout_uri: row.logout_uri,
        asks: row.asks,
        tells_groups: row.tells_groups,
        tells_roles: row.tells_roles,
        everybody: row.everybody,
        group_ids: row.group_ids,
        roles: row.roles,
        account_ids: row.account_ids,
        created_at: row.created_at,
        created_by: row.created_by,
        secrets: secrets
            .iter()
            .filter(|secret| secret.client_id == row.id)
            .map(|secret| SystemSecret {
                made_at: secret.made_at,
                until: secret.until,
            })
            .collect(),
        signed_in: row.signed_in,
    });
    Ok(all.collect())
}

async fn the_one(db: &Reader, id: Id<Client>) -> Result<SystemSeen> {
    let mut all = seen(db, Some(id)).await?;
    all.pop().ok_or_else(|| Refusal::not_found().into())
}

#[derive(Serialize, Schema)]
pub(crate) struct Systems {
    /// What another system is given besides its number: it finds the rest from there.
    issuer: String,
    systems: Vec<SystemSeen>,
}

pub(crate) async fn all(db: Reader) -> Result<Json<Systems>> {
    db.require_everywhere(MANAGE)?;
    Ok(Json(Systems {
        issuer: base(db.context())?,
        systems: seen(&db, None).await?,
    }))
}

#[derive(Clone, Deserialize, Schema)]
pub(crate) struct SystemInput {
    #[check(length = 1..=100)]
    name: String,
    /// A PNG, JPEG or WebP of 64 KB at most: `data:image/png;base64,…`.
    #[check(length = ..=90_000)]
    picture: Option<String>,
    /// Where people are sent back to, as the other system writes it to the letter: https, or this machine.
    #[check(items = 1..=20)]
    redirect_uris: Vec<String>,
    /// Where they are sent back to once they are signed out.
    #[check(items = ..=20)]
    after_logout_uris: Vec<String>,
    /// Where it is told that somebody is signed out (back-channel logout).
    #[check(length = 1..=2000)]
    logout_uri: Option<String>,
    /// People are asked the first time whether it may know them; for the firm's own not.
    asks: bool,
    /// What the system groups people in is told too, and which roles they hold.
    tells_groups: bool,
    tells_roles: bool,
    /// Everybody may in; else who is in one of these groups, holds one of these roles, or is one of these people.
    everybody: bool,
    #[check(items = ..=500)]
    group_ids: Vec<Uuid>,
    #[check(items = ..=200)]
    roles: Vec<String>,
    #[check(items = ..=1000)]
    account_ids: Vec<Id<Account>>,
}

#[derive(Clone, Deserialize, Schema)]
pub(crate) struct NewSystem {
    /// It can keep no secret: a program on people's machines, or in a page. It stays as it is said here.
    public: bool,
    system: SystemInput,
}

fn is_picture(said: &str) -> bool {
    let read = |(kind, begins): &(&str, &[u8])| {
        let rest = said.strip_prefix("data:")?.strip_prefix(kind)?;
        let plain = BASE64_STANDARD
            .decode(rest.strip_prefix(";base64,")?)
            .ok()?;
        let webp = *kind != "image/webp" || plain.get(8..12) == Some(b"WEBP");
        Some(plain.len() <= PICTURE && plain.starts_with(begins) && webp)
    };
    PICTURES.iter().any(|one| read(one) == Some(true))
}

#[derive(Record)]
struct There {
    said: String,
}

/// What is wrong with it, each where it stands: `within` what was sent.
async fn fits(tx: &Tx, input: &SystemInput, public: bool, within: &str) -> Result<()> {
    let mut faults = Vec::new();
    let mut wrong =
        |at: String, code: &'static str| faults.push(Fault::new(format!("{within}{at}"), code));
    if input.name.trim().is_empty() {
        wrong("name".to_owned(), "required");
    }
    if input.picture.as_ref().is_some_and(|one| !is_picture(one)) {
        wrong("picture".to_owned(), "invalid");
    }
    let uris = [
        ("redirect_uris", &input.redirect_uris),
        ("after_logout_uris", &input.after_logout_uris),
    ];
    for (field, all) in uris {
        for (nth, uri) in all.iter().enumerate() {
            if uri.len() > 1000 || !fits_system(uri, public) {
                wrong(format!("{field}.{nth}"), "invalid");
            }
        }
    }
    if let Some(uri) = &input.logout_uri {
        let out: Arc<Outgoing> = tx.shared()?;
        match out.check(uri) {
            Ok(_) => {}
            Err(roka_calls::Refused::Inward(_)) => wrong("logout_uri".to_owned(), "inward"),
            Err(_) => wrong("logout_uri".to_owned(), "invalid"),
        }
    }
    let roles: Vec<There> = tx
        .all(
            "SELECT name AS said FROM roka_permissions.role WHERE name = ANY ($1)",
            &[&input.roles],
        )
        .await?;
    let accounts: Vec<There> = tx
        .all(
            "SELECT id::text AS said FROM roka_accounts.account WHERE id = ANY ($1)",
            &[&input.account_ids],
        )
        .await?;
    let is = |all: &[There], one: &str| all.iter().any(|there| there.said == one);
    for (nth, role) in input.roles.iter().enumerate() {
        if !is(&roles, role) {
            wrong(format!("roles.{nth}"), "unknown");
        }
    }
    for (nth, account) in input.account_ids.iter().enumerate() {
        if !is(&accounts, &account.to_string()) {
            wrong(format!("account_ids.{nth}"), "unknown");
        }
    }
    let of_groups = !input.group_ids.is_empty() || input.tells_groups;
    if of_groups {
        let nobody = WhoTheyAre {
            accounts: Vec::new(),
        };
        if tx.ask_maybe(nobody).await?.is_none() {
            wrong("group_ids".to_owned(), "unknown");
        }
    }
    if faults.is_empty() {
        return Ok(());
    }
    Err(Refusal::invalid(faults).into())
}

fn noted(tx: &Tx, name: &str, before: Option<&SystemSeen>, now: Option<&SystemSeen>) {
    let both = |field: fn(&SystemSeen) -> Value| {
        let of = |one: Option<&SystemSeen>| one.map_or(Value::Null, field);
        (of(before), of(now))
    };
    let fields: [(&'static str, fn(&SystemSeen) -> Value); 14] = [
        ("name", |s| s.name.clone().into()),
        ("picture", |s| s.picture.is_some().into()),
        ("public", |s| s.public.into()),
        ("active", |s| s.active.into()),
        ("redirect_uris", |s| s.redirect_uris.clone().into()),
        ("after_logout_uris", |s| s.after_logout_uris.clone().into()),
        ("logout_uri", |s| s.logout_uri.clone().into()),
        ("asks", |s| s.asks.into()),
        ("tells_groups", |s| s.tells_groups.into()),
        ("tells_roles", |s| s.tells_roles.into()),
        ("everybody", |s| s.everybody.into()),
        ("group_ids", |s| serde_json::json!(s.group_ids)),
        ("roles", |s| s.roles.clone().into()),
        ("account_ids", |s| serde_json::json!(s.account_ids)),
    ];
    tx.note("system", name);
    let all = fields.map(|(name, field)| {
        let (was, is) = both(field);
        (name, was, is)
    });
    tx.note("changes", changed(all));
}

async fn write(tx: &Tx, id: Id<Client>, input: &SystemInput) -> Result<()> {
    tx.execute(
        "UPDATE roka_oauth.client SET name = $2, picture = $3, redirect_uris = $4, after_logout_uris = $5, logout_uri = $6, asks = $7, tells_groups = $8, tells_roles = $9, everybody = $10, group_ids = $11, roles = $12, account_ids = $13 WHERE id = $1",
        &[&id, &input.name.trim(), &input.picture, &input.redirect_uris, &input.after_logout_uris, &input.logout_uri, &input.asks, &input.tells_groups, &input.tells_roles, &input.everybody, &input.group_ids, &input.roles, &input.account_ids],
    )
    .await?;
    Ok(())
}

async fn new_secret(tx: &Tx, id: Id<Client>) -> Result<String> {
    let secret = hex::encode(rand::random::<[u8; 32]>());
    let of = tx.new_id::<Uuid>().uuid();
    tx.execute(
        "INSERT INTO roka_oauth.secret (id, client_id, digest, made_at) VALUES ($1, $2, $3, $4)",
        &[&of, &id, &digest(&secret), &tx.now()],
    )
    .await?;
    Ok(secret)
}

fn may(tx: &Tx) -> Result<()> {
    tx.require_everywhere(MANAGE)?;
    tx.caller().is_here_himself()
}

#[derive(Serialize, Schema)]
pub(crate) struct SystemMade {
    system: SystemSeen,
    /// `client_secret`, shown this once; a public one has none.
    secret: Option<String>,
}

pub(crate) async fn add(tx: Tx, Json(new): Json<NewSystem>) -> Result<Created<SystemMade>> {
    may(&tx)?;
    fits(&tx, &new.system, new.public, "system.").await?;
    let id = tx.new_id::<Client>();
    tx.execute(
        "INSERT INTO roka_oauth.client (id, kind, name, redirect_uris, created_at, created_by, on_since, public) VALUES ($1, 'system', $2, $3, $4, $5, $4, $6)",
        &[&id, &new.system.name.trim(), &new.system.redirect_uris, &tx.now(), &tx.account()?, &new.public],
    )
    .await?;
    write(&tx, id, &new.system).await?;
    keys::there_is_one(&tx).await?;
    let secret = match new.public {
        true => None,
        false => Some(new_secret(&tx, id).await?),
    };
    let system = the_one(&tx, id).await?;
    tx.about("system", id);
    noted(&tx, &system.name, None, Some(&system));
    Ok(Created(SystemMade { system, secret }))
}

/// It as it is, and nobody else at it.
async fn held(tx: &Tx, id: Id<Client>) -> Result<SystemSeen> {
    let sql = "SELECT id FROM roka_oauth.client WHERE id = $1 AND kind = 'system' FOR UPDATE";
    let _: Uuid = tx.scalar(sql, &[&id]).await?;
    the_one(tx, id).await
}

pub(crate) async fn change(
    tx: Tx,
    Path(id): Path<Id<Client>>,
    Json(input): Json<SystemInput>,
) -> Result<Json<SystemSeen>> {
    may(&tx)?;
    let was = held(&tx, id).await?;
    fits(&tx, &input, was.public, "").await?;
    write(&tx, id, &input).await?;
    if let Some(client) = crate::clients::ClientRow::of(&tx, id.uuid()).await? {
        judge(&tx, &client).await?;
    }
    let now = the_one(&tx, id).await?;
    tx.about("system", id);
    noted(&tx, &now.name, Some(&was), Some(&now));
    Ok(Json(now))
}

#[derive(Clone, Deserialize, Schema)]
pub(crate) struct AnotherSecret {
    /// So many hours the one of now is good yet, 30 days at most, for the other side to take the new one in the meantime.
    #[check(range = 0..=720)]
    older_for_hours: i64,
}

#[derive(Serialize, Schema)]
pub(crate) struct SystemSecretMade {
    /// `client_secret`, shown this once.
    secret: String,
    system: SystemSeen,
}

pub(crate) async fn another_secret(
    tx: Tx,
    Path(id): Path<Id<Client>>,
    Json(input): Json<AnotherSecret>,
) -> Result<Json<SystemSecretMade>> {
    may(&tx)?;
    let was = held(&tx, id).await?;
    check(!was.public, "no_secret")?;
    let until = tx.now() + SignedDuration::from_hours(input.older_for_hours);
    // Two at most: the newest of those that are there stays for that time, and what is older goes.
    tx.execute(
        "DELETE FROM roka_oauth.secret WHERE client_id = $1 AND (until <= $2 OR id <> (SELECT id FROM roka_oauth.secret WHERE client_id = $1 ORDER BY made_at DESC, id DESC LIMIT 1) OR $3 <= $2)",
        &[&id, &tx.now(), &until],
    )
    .await?;
    tx.execute(
        "UPDATE roka_oauth.secret SET until = $2 WHERE client_id = $1",
        &[&id, &until],
    )
    .await?;
    let secret = new_secret(&tx, id).await?;
    let system = the_one(&tx, id).await?;
    tx.about("system", id);
    tx.note("system", system.name.clone());
    tx.note("older_until", until.to_string());
    Ok(Json(SystemSecretMade { secret, system }))
}

/// Nobody has anything of it any more.
async fn end_all(tx: &Tx, id: Id<Client>) -> Result<()> {
    let of = [
        "DELETE FROM roka_oauth.code WHERE client_id = $1",
        "DELETE FROM roka_accounts.session WHERE client_id = $1 AND kind = 'system'",
    ];
    for sql in of {
        tx.execute(sql, &[&id]).await?;
    }
    Ok(())
}

async fn turned(tx: &Tx, id: Id<Client>, on: bool) -> Result<Json<SystemSeen>> {
    may(tx)?;
    let was = held(tx, id).await?;
    tx.execute(
        "UPDATE roka_oauth.client SET on_since = CASE WHEN $2 THEN coalesce(on_since, $3) END WHERE id = $1",
        &[&id, &on, &tx.now()],
    )
    .await?;
    if !on {
        end_all(tx, id).await?;
    }
    let now = the_one(tx, id).await?;
    tx.about("system", id);
    noted(tx, &now.name, Some(&was), Some(&now));
    Ok(Json(now))
}

pub(crate) async fn turn_off(tx: Tx, Path(id): Path<Id<Client>>) -> Result<Json<SystemSeen>> {
    turned(&tx, id, false).await
}

pub(crate) async fn turn_on(tx: Tx, Path(id): Path<Id<Client>>) -> Result<Json<SystemSeen>> {
    turned(&tx, id, true).await
}

pub(crate) async fn remove(tx: Tx, Path(id): Path<Id<Client>>) -> Result<()> {
    may(&tx)?;
    let was = held(&tx, id).await?;
    // While it is still there: whoever is signed in to it, it is told of.
    end_all(&tx, id).await?;
    tx.execute("DELETE FROM roka_oauth.client WHERE id = $1", &[&id])
        .await?;
    tx.about("system", id);
    noted(&tx, &was.name, Some(&was), None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_what_it_says() {
        let png = BASE64_STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
        assert!(is_picture(&format!("data:image/png;base64,{png}")));
        for wrong in [
            format!("data:image/jpeg;base64,{png}"),
            format!("data:image/svg+xml;base64,{png}"),
            format!("https://books.example/{png}.png"),
            "data:image/png;base64,#".to_owned(),
        ] {
            assert!(!is_picture(&wrong), "{wrong}");
        }
        let large = [b"\x89PNG\r\n\x1a\n".to_vec(), vec![0; PICTURE]].concat();
        let large = BASE64_STANDARD.encode(large);
        assert!(!is_picture(&format!("data:image/png;base64,{large}")));
    }
}
