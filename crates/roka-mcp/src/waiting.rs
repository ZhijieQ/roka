//! What an assistant would change, as the person sees it in our pages: he confirms it, and it is done as he would do it, by way of
//! the assistant; or he says no. One whose tool went meanwhile (another version of the system runs now) can only be said no to.
//! Ten minutes and it is gone; what the assistant says about the person's yes counts for nothing.

use std::sync::Arc;

use jiff::Timestamp;
use roka_core::{Action, Caller, Context, Id, Record, Refusal, Result, Schema, Way};
use roka_web::{Asked, Endpoint, Json, Path, Served, Visit};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// A change that waits for the person, for its id.
pub enum Waiting {}

#[derive(Serialize, Schema, Record)]
pub(crate) struct Seen {
    id: Id<Waiting>,
    /// Which tool, which is which route.
    tool: String,
    /// The tool is still there. Where it is not, there is nothing to confirm: he takes it off by saying no.
    there: bool,
    /// What it would be asked with: where, and what.
    asked: Value,
    /// The assistant, as its program called itself.
    by: Option<String>,
    made_at: Timestamp,
    until: Timestamp,
    state: String,
}

const SEEN: &str = "SELECT w.id, w.tool, true AS there, w.asked, s.name AS by, w.made_at, w.until, w.state FROM roka_mcp.waiting w LEFT JOIN roka_accounts.session s ON s.id = w.session_id";

/// What waits for him now.
pub(crate) async fn mine(db: roka_core::Reader) -> Result<Json<Vec<Seen>>> {
    let me = db.account()?;
    let mut all: Vec<Seen> = db
        .all(
            &format!("{SEEN} WHERE w.account_id = $1 AND w.state = 'waiting' AND w.until > $2 ORDER BY w.id"),
            &[&me, &db.now()],
        )
        .await?;
    let served: Arc<Served> = db.shared()?;
    for one in &mut all {
        one.there = tool(&served, &one.tool, &one.asked)?.is_some();
    }
    Ok(Json(all))
}

/// The tool a change waits to be done by, and what it is asked with; none where the system has no such tool for assistants any
/// more, or cannot read what was kept for it.
fn tool(served: &Served, name: &str, asked: &Value) -> Result<Option<(Arc<Endpoint>, Asked)>> {
    let server = served
        .server()
        .ok_or_else(|| anyhow::anyhow!("no interface"))?;
    let tool = server
        .endpoints()
        .iter()
        .find(|e| e.name() == name && e.for_assistants().is_some());
    let asked = serde_json::from_value(asked.clone()).ok();
    Ok(tool.cloned().zip(asked))
}

#[derive(Record)]
struct Taken {
    session_id: Uuid,
    tool: String,
    asked: Value,
}

#[derive(Serialize, Schema)]
pub(crate) struct Outcome {
    status: u16,
    /// What the route answered.
    answer: Value,
}

/// He confirms it: done as he would do it himself, by way of the assistant, once whatever happens.
pub(crate) async fn confirm(visit: Visit, Path(id): Path<Id<Waiting>>) -> Result<Json<Outcome>> {
    let me = visit.caller().account()?;
    let taken: Option<Taken> = visit
        .transaction_as("assistants.confirm", |tx| async move {
            tx.maybe(
                "UPDATE roka_mcp.waiting SET state = 'running' WHERE id = $1 AND account_id = $2 AND state = 'waiting' AND until > $3 RETURNING session_id, tool, asked",
                &[&id, &me, &tx.now()],
            )
            .await
        })
        .await?;
    let Some(taken) = taken else {
        return Err(no_more(&visit.reader().await?, id, me).await);
    };
    let served: Arc<Served> = visit.context().shared()?;
    let server = served
        .server()
        .ok_or_else(|| anyhow::anyhow!("no interface"))?;
    let Some((tool, asked)) = tool(&served, &taken.tool, &taken.asked)? else {
        // Told to him now, and to the assistant when it asks.
        let gone = || roka_core::refuse("tool_gone");
        let (status, body) = crate::mcp::problem(gone());
        became(&visit, id, status, &body).await?;
        return Err(gone());
    };
    // His, as he is now, by way of the assistant that asked for it.
    let caller = Caller {
        way: Way::Assistant,
        key: Some(taken.session_id),
        ..visit.caller().clone()
    };
    let (status, body) = match tool
        .run(&server, caller, &asked, Some(&id.to_string()))
        .await
    {
        Ok(done) => done,
        Err(error) => crate::mcp::problem(error),
    };
    let answer = became(&visit, id, status, &body).await?;
    Ok(Json(Outcome { status, answer }))
}

/// Writes down how one ended, for the assistant that asked for it, and gives what was answered.
async fn became(visit: &Visit, id: Id<Waiting>, status: u16, body: &[u8]) -> Result<Value> {
    let answer: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let state = if (200..300).contains(&status) {
        "done"
    } else {
        "failed"
    };
    visit
        .transaction_as("assistants.confirm", |tx| {
            let answer = answer.clone();
            async move {
                tx.execute(
                    "UPDATE roka_mcp.waiting SET state = $2, status = $3, answer = $4 WHERE id = $1",
                    &[&id, &state, &i32::from(status), &answer],
                )
                .await?;
                tx.about("waiting", id);
                Ok(())
            }
        })
        .await?;
    Ok(answer)
}

/// He says no, or takes off one whose tool is gone.
pub(crate) async fn refuse(tx: roka_core::Tx, Path(id): Path<Id<Waiting>>) -> Result<()> {
    let me = tx.account()?;
    let n = tx
        .execute(
            "UPDATE roka_mcp.waiting SET state = 'refused' WHERE id = $1 AND account_id = $2 AND state = 'waiting'",
            &[&id, &me],
        )
        .await?;
    if n != 1 {
        return Err(no_more(&tx, id, me).await);
    }
    tx.about("waiting", id);
    Ok(())
}

/// Why it cannot be confirmed or refused: not his, which is as if it were not there (404); or no longer waiting.
async fn no_more(
    db: &roka_core::Reader,
    id: Id<Waiting>,
    me: Id<roka_core::Account>,
) -> roka_core::Error {
    let his: Result<bool> = db
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_mcp.waiting WHERE id = $1 AND account_id = $2)",
            &[&id, &me],
        )
        .await;
    match his {
        Ok(true) => roka_core::refuse("not_waiting"),
        Ok(false) => Refusal::not_found().into(),
        Err(error) => error,
    }
}

#[derive(Record)]
struct Became {
    state: String,
    until: Timestamp,
    status: Option<i32>,
    answer: Option<Value>,
}

/// What became of one, for the assistant that asked for it.
pub(crate) async fn outcome(visit: &Visit, id: Uuid) -> Result<Value> {
    let caller = visit.caller();
    let session = caller.key.ok_or_else(Refusal::not_signed_in)?;
    let db = visit.reader().await?;
    let became: Option<Became> = db
        .maybe(
            "SELECT state, until, status, answer FROM roka_mcp.waiting WHERE id = $1 AND session_id = $2",
            &[&id, &session],
        )
        .await?;
    let Some(became) = became else {
        return Ok(crate::mcp::data(404, br#"{"code":"not_found"}"#));
    };
    // Running: it was begun, and nothing says how it ended (the program stopped meanwhile); the record it was about says.
    let state = if became.state == "waiting" && became.until <= db.now() {
        "gone"
    } else {
        became.state.as_str()
    };
    let said =
        serde_json::json!({"state": state, "status": became.status, "answer": became.answer});
    Ok(crate::mcp::data(200, &serde_json::to_vec(&said)?))
}

/// Lets go of what waited, a day after.
pub(crate) async fn forget_old(cx: Context) -> Result<()> {
    cx.transaction(
        &Caller::system("assistants"),
        &Action::new("assistants.forget_waiting"),
        |tx| async move {
            tx.execute(
                "DELETE FROM roka_mcp.waiting WHERE made_at < $1",
                &[&(tx.now() - jiff::SignedDuration::from_hours(24))],
            )
            .await?;
            Ok(())
        },
    )
    .await
}
