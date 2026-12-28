use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Choice, Due, Fault, Id, Reader, Record, Refusal, Result, Schema, clear_out,
};
use roka_web::{Created, Json, Visit};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How long a program that says it is an assistant's is known before anybody lets it in; and how long after the last time somebody
/// did, once nobody has it in any more.
const NEW: SignedDuration = SignedDuration::from_hours(24);
const UNUSED: SignedDuration = SignedDuration::from_hours(90 * 24);

/// The program of an assistant, or another system, for its id.
pub enum Client {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub(crate) enum ClientKind {
    Assistant,
    System,
}

#[derive(Clone, Debug, Record)]
pub(crate) struct ClientRow {
    pub id: Id<Client>,
    pub kind: ClientKind,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub on_since: Option<Timestamp>,
    pub picture: Option<String>,
    pub after_logout_uris: Vec<String>,
    pub public: bool,
    pub asks: bool,
    pub tells_groups: bool,
    pub tells_roles: bool,
    pub everybody: bool,
    pub group_ids: Vec<Uuid>,
    pub roles: Vec<String>,
    pub account_ids: Vec<Id<Account>>,
}

const CLIENT: &str = "SELECT id, kind, name, redirect_uris, on_since, picture, after_logout_uris, public, asks, tells_groups, tells_roles, everybody, group_ids, roles, account_ids FROM roka_oauth.client";

impl ClientRow {
    pub fn is_system(&self) -> bool {
        self.kind == ClientKind::System
    }
    pub fn is_off(&self) -> bool {
        self.is_system() && self.on_since.is_none()
    }

    pub async fn of(db: &Reader, id: Uuid) -> Result<Option<Self>> {
        db.maybe(&format!("{CLIENT} WHERE id = $1"), &[&id]).await
    }

    pub async fn systems(db: &Reader) -> Result<Vec<Self>> {
        let sql = format!("{CLIENT} WHERE kind = 'system' ORDER BY created_at, id");
        db.all(&sql, &[]).await
    }
}

/// Whether there is any system people sign in to by their account here: without one the addresses for them are not there.
pub(crate) async fn any_system(db: &Reader) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT FROM roka_oauth.client WHERE kind = 'system')";
    db.scalar(sql, &[]).await
}

/// Where a code may be sent: to a site, or to a program on the person's own machine.
pub(crate) fn fits(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    url.fragment().is_none()
        && match url.scheme() {
            "https" => true,
            "http" => is_loopback(&url),
            // A program's own scheme (`cursor://`, `com.example.app:/`): only that program opens it. What a browser runs or
            // reads itself is none.
            "javascript" | "data" | "file" | "vbscript" | "about" | "blob" | "ftp" | "ws"
            | "wss" => false,
            other => other.len() > 2,
        }
}

fn is_loopback(url: &url::Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// The same for a system: written out in full, for it is compared as it is written, and a scheme of its own only where it can keep no
/// secret, by a name that is its maker's (`com.example.app:/`).
pub(crate) fn fits_system(uri: &str, public: bool) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    let plain = url.username().is_empty() && url.password().is_none() && !uri.contains('*');
    let known = match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" => is_loopback(&url),
        own => public && own.contains('.'),
    };
    plain && known && fits(uri)
}

/// What tells where a code goes: the host, or the scheme where it is a program's own (`cursor:`).
pub(crate) fn goes_to(uri: &str) -> String {
    match url::Url::parse(uri) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => {
            url.host_str().unwrap_or_default().to_owned()
        }
        Ok(url) => format!("{}:", url.scheme()),
        Err(_) => uri.to_owned(),
    }
}

/// What else the standard has (RFC 7591: `grant_types`, `scope`, `logo_uri` and more) is let be, as it says: the answer tells what
/// the program gets.
#[derive(Deserialize, Schema)]
#[schema(open)]
pub(crate) struct Registering {
    /// What it calls itself; one that does not say is called by where it sends people back to.
    #[check(length = 1..=100)]
    client_name: Option<String>,
    /// Where the person is sent back with the code: https, or a loopback address of a program on his own machine.
    #[check(items = 1..=10)]
    redirect_uris: Vec<String>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Registered {
    client_id: Id<Client>,
    client_name: String,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: String,
    grant_types: Vec<String>,
    response_types: Vec<String>,
}

/// A program of an assistant says what it is: nobody signs in for that.
pub(crate) async fn register(
    visit: Visit,
    Json(input): Json<Registering>,
) -> Result<Created<Registered>> {
    let wrong = input.redirect_uris.iter().position(|u| !fits(u));
    if let Some(nth) = wrong {
        let fault = Fault::new(format!("redirect_uris.{nth}"), "invalid");
        return Err(Refusal::invalid(vec![fault]).into());
    }
    let uris = input.redirect_uris;
    let name = input.client_name.or_else(|| Some(goes_to(uris.first()?)));
    let name: String = name.unwrap_or_default().chars().take(100).collect();
    let id = visit
        .transaction_as("assistants.register", |tx| {
            let (name, uris) = (&name, &uris);
            async move {
                let id = tx.new_id::<Client>();
                tx.execute(
                    "INSERT INTO roka_oauth.client (id, kind, name, redirect_uris, created_at) VALUES ($1, 'assistant', $2, $3, $4)",
                    &[&id, name, uris, &tx.now()],
                )
                .await?;
                tx.about("client", id);
                Ok(id)
            }
        })
        .await?;
    Ok(Created(Registered {
        client_id: id,
        client_name: name,
        redirect_uris: uris,
        token_endpoint_auth_method: "none".to_owned(),
        grant_types: vec!["authorization_code".to_owned(), "refresh_token".to_owned()],
        response_types: vec!["code".to_owned()],
    }))
}

/// Lets go of programs of assistants nobody let in within a day, and of those nobody has in any more, long after: anybody may say he is
/// one, and one that comes again says it again.
pub(crate) async fn forget_clients(due: Due) -> Result<()> {
    let cx = due.context();
    clear_out(
        cx,
        "roka_oauth.client",
        "kind = 'assistant' AND CASE WHEN let_in_at IS NULL THEN created_at < $1 ELSE let_in_at < $2 END AND NOT EXISTS (SELECT FROM roka_oauth.code WHERE client_id = client.id) AND NOT EXISTS (SELECT FROM roka_accounts.session WHERE client_id = client.id)",
        &[&(cx.now() - NEW), &(cx.now() - UNUSED)],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_goes_to_a_site_or_to_a_program_on_the_persons_machine() {
        for fine in [
            "https://claude.ai/callback",
            "http://127.0.0.1:33418/cb",
            "http://localhost:8080/",
            "cursor://anysphere.cursor-retrieval/oauth",
        ] {
            assert!(fits(fine), "{fine}");
        }
        for wrong in [
            "http://evil.example.com/cb",
            "https://x.example/cb#frag",
            "javascript:alert(1)",
            "nonsense",
        ] {
            assert!(!fits(wrong), "{wrong}");
        }
    }

    #[test]
    fn the_address_of_a_system_is_written_out_in_full() {
        for (fine, public) in [
            ("https://books.example/back?of=1", false),
            ("http://127.0.0.1:8090/back", false),
            ("com.example.app:/back", true),
        ] {
            assert!(fits_system(fine, public), "{fine}");
        }
        for (wrong, public) in [
            ("https://*.example/back", false),
            ("http://books.example/back", false),
            ("https://ann:secret@books.example/back", false),
            ("https://books.example/back#here", false),
            ("com.example.app:/back", false),
            ("cursor://back", true),
            ("data.text:x*", true),
        ] {
            assert!(!fits_system(wrong, public), "{wrong}");
        }
    }
}
