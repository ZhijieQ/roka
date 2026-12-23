//! What came is looked at, kept and answered; once it is old it goes.

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Path as AxumPath, RawQuery},
    http::{HeaderMap, Method},
    response::{IntoResponse, Response},
    routing::post as axum_post,
};
use jiff::SignedDuration;
use roka_core::{
    Account, Action, Caller, Due, Event, Id, Outcome, Reader, Record, Refusal, Result, clear_out,
};
use roka_tasks::Enqueue as _;
use roka_web::{Problem, Visit};
use uuid::Uuid;

use super::{Answer, Arrival, Arrived, BODY, SECRET, Sources, doing::Taking, name_id};

/// How long what came is kept.
const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);
/// How long it is known that it came, where nothing in it says when it was sent: an old one sent again is as good as a new one.
const KNOWN: SignedDuration = SignedDuration::from_hours(365 * 24);
/// How much one message may have.
const LARGEST: usize = 1 << 20;

pub(crate) fn router() -> Router {
    Router::new().route("/api/inbound/{source}", axum_post(arrive).get(arrive))
}

/// For the description of the interface.
pub(crate) fn described() -> serde_json::Value {
    serde_json::json!({
        "operationId": "hooks.arrive",
        "description": "What another system sends, as that one writes it. Whose it is, is told by its signature; done is it afterwards. A source that asks first whether anybody is here does so by GET.",
        "tags": ["hooks"],
        "parameters": [{"name": "source", "in": "path", "required": true, "schema": {"type": "string"}}],
        "requestBody": {"required": true, "content": {"*/*": {"schema": {}}}},
        "responses": {
            "200": {"description": "Kept: what that system wants to hear."},
            "default": roka_web::refused(),
        },
    })
}

#[derive(Record)]
struct Set {
    account_id: Id<Account>,
    secret: Vec<u8>,
}

/// Looks whether it is from the source, keeps it, and has it done.
async fn arrive(
    visit: Visit,
    AxumPath(source): AxumPath<String>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let query = query.unwrap_or_default();
    match arrived(&visit, &source, &method, &query, &headers, &body).await {
        Ok(answer) => answer.into_response(),
        Err(error) => Problem(error).into_response(),
    }
}

async fn arrived(
    visit: &Visit,
    name: &str,
    method: &Method,
    query: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Answer> {
    let cx = visit.context();
    let sources: Arc<Sources> = cx.shared()?;
    let no = || -> roka_core::Error { Refusal::new(401, "not_from_there").into() };
    let Some(source) = sources.get(name) else {
        return Err(Refusal::not_found().into());
    };
    if body.len() > LARGEST {
        return Err(Refusal::new(413, "body_too_large").into());
    }
    let system = Reader::begin(cx, Caller::system("hooks"), Action::new("hooks.arrive")).await?;
    let set: Option<Set> = system
        .maybe(
            "SELECT account_id, secret FROM roka_hooks.source WHERE name = $1",
            &[&name],
        )
        .await?;
    drop(system);
    // A source nobody has given a secret is not let in.
    let Some(set) = set else {
        return Err(no());
    };
    let secret = String::from_utf8(cx.keys.open(&SECRET, name_id(name), &set.secret)?)?;
    let now = cx.now();
    let seen = source.judge.judge(&Arrived {
        method,
        headers,
        query,
        body,
        secret: &secret,
        from: visit.caller().origin.address,
        now,
        shared: &cx.shared,
    });
    let message = match seen {
        Arrival::Hello(answer) => return Ok(answer),
        Arrival::Message(it) if !it.id.is_empty() && it.id.chars().count() <= 300 => it,
        Arrival::NotFromThere | Arrival::Message(_) => {
            if method == Method::POST
                && let Some(times) = sources.not_from(source.name, now)
            {
                let event = Event {
                    codes: vec!["not_from_there".to_owned()],
                    detail: Some(serde_json::json!({ "source": name, "times": times })),
                    ..Event::new("hooks.arrive", Outcome::Refused)
                };
                cx.record(visit.caller(), event).await;
            }
            return Err(no());
        }
    };
    let mut kept = message.kept;
    for name in &source.keeps {
        if let Some(value) = headers.get(*name) {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            kept.insert((*name).to_owned(), value);
        }
    }
    let kept = serde_json::to_value(kept)?;
    let until = now + if message.dated { KEPT } else { KNOWN };
    let (their_id, body) = (&message.id, &message.body);
    visit
        .transaction_as("hooks.arrive", |tx| {
            let (name, their_id, kept) = (name.to_owned(), their_id.clone(), kept.clone());
            let body = body.clone();
            async move {
                let new = tx.new_id::<Uuid>().uuid();
                let (open, sealed) = if source.sealed {
                    (None, Some(tx.context().keys.seal(&BODY, new, &body)?))
                } else {
                    (Some(&body[..]), None)
                };
                let made = tx
                    .execute(
                        "WITH new AS (INSERT INTO roka_hooks.known (source, their_id, until) VALUES ($2, $3, $8) ON CONFLICT (source, their_id) DO NOTHING RETURNING 1)
                         INSERT INTO roka_hooks.received (id, source, their_id, body, sealed, kept, at, state) SELECT $1, $2, $3, $4, $5, $6, $7, 'waiting' FROM new",
                        &[&new, &name, &their_id, &open, &sealed, &kept, &tx.now(), &until],
                    )
                    .await?;
                // The same sent again is taken once: it is answered as if it were taken now.
                if made == 1 {
                    tx.enqueue(Taking { received: new })?;
                    tx.about("received", new);
                }
                Ok(())
            }
        })
        .await?;
    Ok(message.answer)
}

/// Lets go of what came, once it is old, and later of that it came.
pub(crate) async fn forget_old(due: Due) -> Result<()> {
    let (cx, now) = (due.context(), due.context().now());
    clear_out(cx, "roka_hooks.received", "at < $1", &[&(now - KEPT)]).await?;
    clear_out(cx, "roka_hooks.known", "until < $1", &[&now]).await
}
