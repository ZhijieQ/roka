//! Signed out: from another system one comes here to be signed out here too, and what ends here is told to the systems it was for.

use std::{sync::Arc, time::Duration};

use anyhow::anyhow;
use axum::{
    body::Bytes,
    extract::RawQuery,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use jiff::Timestamp;
use roka_calls::{Outgoing, Request};
use roka_core::{
    Account, Due, Id, Reader, Record, Result, Schema,
    outside::{self, Outside, Way},
};
use roka_tasks::{Enqueue as _, Job, Task};
use roka_web::{Json, Output, Problem, Reply, Visit};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::form_urlencoded;
use uuid::Uuid;

use crate::{
    asking::{base, on_to, with},
    clients::{Client, ClientRow, any_system},
    keys,
    token::{Form, form},
};

pub const SERVICE: &str = "provider";
/// Where the system has the page that asks whether he is to be signed out here too.
const PAGE: &str = "/let-out";
/// So long what is told is good, in seconds: the other side takes no older one.
const GOOD: i64 = 120;
const WITHIN: Duration = Duration::from_secs(10);
/// So many are taken up in one go.
const TOGETHER: i64 = 500;

/// Where he is sent back to, where the system he comes from put that down.
async fn back_to(
    db: &Reader,
    client: Option<Id<Client>>,
    to: Option<&str>,
    state: Option<&str>,
) -> Result<Option<String>> {
    let (Some(client), Some(to)) = (client, to) else {
        return Ok(None);
    };
    let known = ClientRow::of(db, client.uuid()).await?;
    let known = known.filter(|one| one.is_system() && !one.is_off());
    if !known.is_some_and(|one| one.after_logout_uris.iter().any(|uri| uri == to)) {
        return Ok(None);
    }
    let more: Vec<_> = state.iter().map(|state| ("state", *state)).collect();
    match more.is_empty() {
        true => Ok(Some(to.to_owned())),
        false => with(to, &more).map(Some),
    }
}

/// Another system has his browser come, for he signed out there.
pub(crate) async fn sign_out(visit: Visit, RawQuery(query): RawQuery) -> Response {
    match signing_out(&visit, query.as_deref().unwrap_or_default()).await {
        Ok(response) => response,
        Err(error) => Problem(error).into_response(),
    }
}

/// The same said by a form: the browser is had to look, as it does with what it knows of him.
pub(crate) async fn sign_out_by_form(body: Bytes) -> Response {
    let query: String = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form_urlencoded::parse(&body))
        .finish();
    on_to(&format!("/api/oauth/sign-out?{query}"))
}

#[derive(Record)]
struct One {
    id: Uuid,
}

async fn signing_out(visit: &Visit, query: &str) -> Result<Response> {
    let ours = base(visit.context())?;
    let form: Form = form(query.as_bytes()).unwrap_or_default();
    let said = |name: &str| form.get(name).map(String::as_str);
    let (client, is_this_one, back) = {
        let db = visit.reader().await?;
        if !any_system(&db).await? {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        let hint = match said("id_token_hint") {
            Some(token) => keys::ours(&db, token).await?,
            None => None,
        };
        let id = |name: &str| {
            let hint = hint.as_ref()?;
            hint.get(name)?.as_str()?.parse::<Uuid>().ok()
        };
        let named = said("client_id").and_then(|id| id.parse::<Uuid>().ok());
        // One that names another than the token was for says nothing.
        let fits = said("client_id").is_none() || named == id("aud");
        let client = id("aud").filter(|_| fits).or(named).map(Id::<Client>::from);
        let here = match &visit.caller().session {
            Some(session) => {
                let sql = "SELECT id FROM roka_accounts.session WHERE digest = $1";
                db.maybe::<One>(sql, &[session]).await?
            }
            None => None,
        };
        let from = match id("sid").filter(|_| fits) {
            Some(session) => roka_accounts::in_system(&db, session).await?,
            None => None,
        };
        let from = from.and_then(|from| from.parent_id);
        let is_this_one = here.is_none() || from.is_some() && from == here.map(|one| one.id);
        let to = said("post_logout_redirect_uri");
        let back = back_to(&db, client, to, said("state")).await?;
        (client, is_this_one, back)
    };
    if !is_this_one {
        let mut more = form_urlencoded::Serializer::new(String::new());
        if let Some(client) = client.filter(|_| back.is_some()) {
            more.append_pair("client_id", &client.to_string());
            for name in ["post_logout_redirect_uri", "state"] {
                if let Some(value) = said(name) {
                    more.append_pair(name, value);
                }
            }
        }
        return Ok(on_to(&format!("{ours}{PAGE}?{}", more.finish())));
    }
    let cookie = roka_accounts::sign_out(visit).await?;
    let mut response = on_to(&back.unwrap_or_else(|| format!("{ours}{PAGE}?done=1")));
    let cookie = HeaderValue::from_str(&cookie).map_err(anyhow::Error::from)?;
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

#[derive(Clone, Deserialize, Schema)]
pub(crate) struct Leaving {
    /// The system he comes from, and where it wants him back, as the page was opened with.
    client_id: Option<Id<Client>>,
    #[check(length = ..=2000)]
    post_logout_redirect_uri: Option<String>,
    #[check(length = ..=2000)]
    state: Option<String>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Left {
    /// Where the page sends him; none: he stays.
    redirect: Option<String>,
}

/// He is signed out, and his browser forgets the cookie.
pub(crate) struct Out {
    left: Left,
    cookie: String,
}

impl Output for Out {
    const STATUS: u16 = 200;
    fn schema() -> Option<Value> {
        Some(Left::schema())
    }
    fn reply(self) -> Result<Reply> {
        Ok(Reply::json(200, &self.left)?.with_cookie(self.cookie))
    }
}

/// He says that he is to be signed out here too.
pub(crate) async fn yes(visit: Visit, Json(input): Json<Leaving>) -> Result<Out> {
    let redirect = {
        let db = visit.reader().await?;
        let to = input.post_logout_redirect_uri.as_deref();
        back_to(&db, input.client_id, to, input.state.as_deref()).await?
    };
    let cookie = roka_accounts::sign_out(&visit).await?;
    Ok(Out {
        left: Left { redirect },
        cookie,
    })
}

#[derive(Record)]
struct Over {
    client_id: Uuid,
    logout_uri: String,
    session_id: Uuid,
    account_id: Id<Account>,
    over_at: Timestamp,
    turn: Option<i64>,
}

/// Has each system told whose session ended. What came to its own end is over there too, or was never to be told.
pub(crate) async fn tell(due: Due) -> Result<()> {
    loop {
        let waits: bool = {
            let db = due.read().await?;
            let sql = "SELECT EXISTS (SELECT FROM roka_oauth.ended)";
            db.scalar(sql, &[]).await?
        };
        if !waits {
            return Ok(());
        }
        due.transaction(|tx| async move {
            let sql = "DELETE FROM roka_oauth.ended WHERE id IN (SELECT id FROM roka_oauth.ended ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED) RETURNING client_id, logout_uri, session_id, account_id, over_at, turn";
            let some: Vec<Over> = tx.all(sql, &[&TOGETHER]).await?;
            for one in some.into_iter().filter(|one| one.over_at > tx.now()) {
                let told = SignedOut {
                    system: one.client_id,
                    to: one.logout_uri,
                    session: one.session_id,
                    account: one.account_id,
                };
                let turn = one.turn.unwrap_or_default();
                outside::as_of(turn, async { tx.enqueue(told) }).await?;
            }
            Ok(())
        })
        .await?;
    }
}

/// Tells one system that somebody is signed out (OpenID Connect Back-Channel Logout).
#[derive(Serialize, Deserialize)]
pub(crate) struct SignedOut {
    system: Uuid,
    to: String,
    session: Uuid,
    account: Id<Account>,
}

impl Task for SignedOut {
    const NAME: &'static str = "provider.signed_out";
    const WITHIN: Duration = Duration::from_secs(30);

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let said = &self;
        let token = job
            .transaction(|tx| async move {
                let now = tx.now().as_second();
                let mut all = Map::new();
                let its = [
                    ("iss", base(tx.context())?.into()),
                    ("aud", json!(said.system)),
                    ("sub", json!(said.account)),
                    ("sid", json!(said.session)),
                    ("iat", now.into()),
                    ("exp", (now + GOOD).into()),
                    ("jti", json!(Uuid::new_v4())),
                    (
                        "events",
                        json!({"http://schemas.openid.net/event/backchannel-logout": {}}),
                    ),
                ];
                all.extend(its.map(|(name, value)| (name.to_owned(), value)));
                keys::signed(&tx, "logout+jwt", all).await
            })
            .await?;
        let body: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("logout_token", &token)
            .finish();
        let out: Arc<Outgoing> = job.shared()?;
        let to = out
            .check(&self.to)
            .map_err(|why| anyhow!("{}: {why}", self.to))?;
        let stands = cx.shared::<Outside>()?.stands(cx, SERVICE).await?;
        let way = stands.way_to(
            to.host_str().unwrap_or_default(),
            outside::turn().unwrap_or(i64::MAX),
        );
        if let Way::Simulated { answers, .. } = way {
            let said =
                json!({"system": self.system, "account": self.account, "session": self.session});
            outside::sent(cx, SERVICE, to.as_str(), &said, answers).await?;
            answers.delays(WITHIN).await;
            if answers == outside::Answers::Refuses {
                return Err(anyhow!("the simulated system refuses").into());
            }
            return Ok(());
        }
        let request = Request::post(self.to.clone(), body.into_bytes())
            .header("content-type", "application/x-www-form-urlencoded")
            .within(WITHIN)
            .most(64 << 10);
        let answer = out
            .send(request)
            .await
            .map_err(|why| anyhow!("{to}: {why}"))?;
        if (200..300).contains(&answer.status) {
            return Ok(());
        }
        Err(anyhow!("{to} answered {}", answer.status).into())
    }
}
