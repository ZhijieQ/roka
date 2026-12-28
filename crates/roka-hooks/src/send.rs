//! What a hook is to be told goes out by one task of the hook, some at once and written down together: a hook that is slow or down
//! takes one place of all there are, and one that is told much does not hold up the others. Each change is tried again for about a
//! day. While nothing goes through to a hook only one is tried now and then, and what waits behind it uses up no try; three days on
//! end, and it is stopped, and whoever made it is told, or whoever looks after the system where that is the same.

use std::{sync::Arc, time::Duration};

use futures_util::future::try_join_all;
use jiff::{SignedDuration, Timestamp};
use roka_calls::Answer;
use roka_calls::{Outgoing, Refused, Request};
use roka_core::{
    Account, Action, Caller, CallersOf, Context, Id, Reader, Record, Result, Scope, Tx,
    outside::{self, Answers, Outside, Stands, Way},
};
use roka_notices::{Notice, Notify as _};
use roka_permissions::who_holds;
use roka_tasks::{Enqueue as _, Job, Task};
use roka_web::LOOK_AFTER_SYSTEM;
use roka_words::Text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    out::{Delivery, Hook, OLDER, SECRET},
    sign,
    troubled::side_of,
};

pub const SERVICE: &str = "hooks";

/// A hook that has failed this long on end, and in at least so many turns, is stopped.
const GIVE_UP: SignedDuration = SignedDuration::from_hours(72);
const FAILURES: i32 = 10;
/// How long a call to the other side may take.
const WITHIN: Duration = Duration::from_secs(10);
/// How long after each failure one is tried again: about a day in all.
const AGAIN: &[SignedDuration] = &[
    SignedDuration::from_mins(1),
    SignedDuration::from_mins(5),
    SignedDuration::from_mins(30),
    SignedDuration::from_hours(2),
    SignedDuration::from_hours(6),
    SignedDuration::from_hours(14),
];
/// So many are written down together, and may be sent once more where the program ends before that.
const TOGETHER: i64 = 20;
/// So many of them are under way at once.
const AT_ONCE: usize = 4;
/// After so many times that, the next hook has its turn.
const TURNS: usize = 10;
/// How long a hook that is down rests: half as long as it has been down, and between these.
const RESTS: (SignedDuration, SignedDuration) =
    (SignedDuration::from_mins(1), SignedDuration::from_mins(15));

/// Sends what waits for a hook.
#[derive(Serialize, Deserialize)]
pub(crate) struct Send {
    pub hook: Id<Hook>,
}

/// A hook that is on.
#[derive(Clone, Record)]
struct On {
    id: Id<Hook>,
    url: String,
    account_id: Id<Account>,
    secret: Vec<u8>,
    older: Option<Vec<u8>>,
    older_until: Option<Timestamp>,
    failing_since: Option<Timestamp>,
    rests_until: Option<Timestamp>,
    created_by: Id<Account>,
}

#[derive(Record)]
struct Due {
    id: Id<Delivery>,
    change_id: Uuid,
    kind: String,
    record_id: Uuid,
    op: String,
    version: Option<i64>,
    at: Timestamp,
    tries: i32,
    turn: i64,
    /// What it was, of what is gone.
    was: Option<Value>,
}

/// How one went.
struct Went {
    id: Id<Delivery>,
    tried: bool,
    state: &'static str,
    status: Option<i32>,
    error: Option<String>,
    next_at: Timestamp,
    simulated: bool,
}

impl Task for Send {
    const NAME: &'static str = "hooks.send";
    const WITHIN: Duration = Duration::from_mins(2);

    fn key(&self) -> Option<String> {
        Some(self.hook.to_string())
    }

    async fn run(self, job: Job) -> Result<()> {
        for _ in 0..TURNS {
            if !some(&job, self.hook).await? {
                return Ok(());
            }
            job.step(0, 0, &()).await?;
        }
        let hook = self.hook;
        job.transaction(|tx| async move { tx.enqueue(Self { hook }) })
            .await
    }
}

/// Sends some of what is due. Says whether to go on; where not, the task is put in again for when there is something to do.
async fn some(job: &Job, hook: Id<Hook>) -> Result<bool> {
    let cx = job.context();
    let now = cx.now();
    let (hook, due) = {
        let db = Reader::begin(cx, Caller::system("hooks"), Action::new(Send::NAME)).await?;
        // Gone, or stopped: what waits for a stopped one goes when it is on again.
        let Some(hook) = db
            .maybe::<On>(
                "SELECT id, url, account_id, secret, older, older_until, failing_since, rests_until, created_by FROM roka_hooks.hook WHERE id = $1 AND on_since IS NOT NULL",
                &[&hook],
            )
            .await?
        else {
            return Ok(false);
        };
        let most = match hook.failing_since {
            // Whether it is up again is seen by one.
            Some(_) => 1,
            None => TOGETHER,
        };
        let sql = "SELECT d.id, d.change_id, d.kind, d.record_id, d.op, d.version, d.at, d.tries, d.turn, CASE WHEN d.op = 'delete' THEN a.changes END AS was
                 FROM roka_hooks.delivery d LEFT JOIN roka.audit a ON d.op = 'delete' AND a.id = d.change_id
                 WHERE d.hook_id = $1 AND d.state = 'waiting' AND d.next_at <= $2 ORDER BY d.next_at, d.id LIMIT $3";
        let mut due: Vec<Due> = db.all(sql, &[&hook.id, &now, &most]).await?;
        let lacks = |one: &&Due| one.op == "delete" && one.was.is_none();
        let lack: Vec<Uuid> = due.iter().filter(lacks).map(|one| one.change_id).collect();
        if !lack.is_empty() {
            db.undo_lines("audit", &lack).await?;
            due = db.all(sql, &[&hook.id, &now, &most]).await?;
        }
        (hook, due)
    };
    let rests = hook.rests_until.filter(|until| *until > now);
    if due.is_empty() || rests.is_some() {
        let id = hook.id;
        job.transaction(|tx| async move {
            let sql = "SELECT min(next_at) FROM roka_hooks.delivery WHERE hook_id = $1 AND state = 'waiting'";
            let next: Option<Timestamp> = tx.scalar(sql, &[&id]).await?;
            if let Some(next) = next {
                tx.enqueue_at(Send { hook: id }, rests.map_or(next, |until| until.max(next)))?;
            }
            Ok(())
        })
        .await?;
        return Ok(false);
    }
    let (seen, mut went) = seen(cx, &hook, due).await?;
    let secrets = secrets(cx, &hook)?;
    let out: Arc<Outgoing> = job.shared()?;
    let outside = cx.shared::<Outside>()?;
    let mut seen = seen.into_iter();
    loop {
        let some: Vec<_> = seen.by_ref().take(AT_ONCE).collect();
        if some.is_empty() {
            break;
        }
        let stands = outside.stands(cx, SERVICE).await?;
        let sent = some
            .into_iter()
            .map(|one| send(cx, &out, &stands, &hook.url, &secrets, one));
        went.extend(try_join_all(sent).await?);
    }
    let now = side_of(&outside.stands(cx, SERVICE).await?, &hook.url, i64::MAX) != Way::Real;
    let went = &went;
    job.transaction(|tx| {
        let hook = hook.clone();
        async move { outcome(&tx, hook, went, now).await }
    })
    .await
}

/// What the account of the hook sees of it, and how the rest went: it is not told.
async fn seen(cx: &Context, hook: &On, due: Vec<Due>) -> Result<(Vec<Due>, Vec<Went>)> {
    let callers: Arc<CallersOf> = cx.shared()?;
    let caller = callers.0.caller(cx, hook.account_id).await?;
    let caller = Caller {
        way: roka_core::Way::Program,
        // Not what it has by standing in for another, no more than a key does.
        held: caller.held.clone().by_himself(),
        ..caller
    };
    // Nothing is told in the name of an account that is shut, whatever it holds.
    let shut = caller.shut;
    let mut sees = std::collections::BTreeSet::new();
    if !shut {
        let as_him = Reader::begin(cx, caller, Action::new(Send::NAME)).await?;
        let mut kinds: Vec<&str> = due.iter().map(|one| one.kind.as_str()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for kind in kinds.iter().filter_map(|kind| cx.kinds.get(kind)) {
            let (gone, there): (Vec<_>, Vec<_>) = due
                .iter()
                .filter(|one| one.kind == kind.name)
                .partition(|one| one.op == "delete");
            let ids: Vec<Uuid> = there.iter().map(|one| one.record_id).collect();
            let which = (kind.which)(as_him.clone(), ids).await?;
            let there = there.iter().filter(|one| which.contains(&one.record_id));
            sees.extend(there.map(|one| one.id));
            if !gone.is_empty() {
                let as_was =
                    |one: &&Due| crate::changes::as_it_was(one.was.as_ref(), one.record_id);
                let saw = (kind.saw)(as_him.clone(), gone.iter().map(as_was).collect()).await?;
                let gone = gone.iter().filter(|one| saw.contains(&one.record_id));
                sees.extend(gone.map(|one| one.id));
            }
        }
    }
    let (seen, not): (Vec<_>, Vec<_>) = due.into_iter().partition(|one| sees.contains(&one.id));
    let not = not.into_iter().map(|one| Went {
        id: one.id,
        tried: false,
        state: "not_seen",
        status: None,
        error: shut.then(|| "account_shut".to_owned()),
        next_at: cx.now(),
        simulated: false,
    });
    Ok((seen, not.collect()))
}

/// What it is signed with: the secret, and the one before as long as the other side may not have the new one.
fn secrets(cx: &Context, hook: &On) -> Result<Vec<String>> {
    let id = hook.id.uuid();
    let mut all = vec![String::from_utf8(cx.keys.open(
        &SECRET,
        id,
        &hook.secret,
    )?)?];
    if let (Some(older), Some(until)) = (&hook.older, hook.older_until)
        && until > cx.now()
    {
        all.push(String::from_utf8(cx.keys.open(&OLDER, id, older)?)?);
    }
    Ok(all)
}

async fn goes(
    cx: &Context,
    out: &Outgoing,
    request: Request,
    way: Way,
) -> Result<std::result::Result<Answer, Refused>> {
    let to = match out.check(&request.url) {
        Ok(to) => to,
        Err(why) => return Ok(Err(why)),
    };
    match way {
        Way::Real => Ok(out.send(request).await),
        Way::Simulated { answers, .. } => {
            let headers = request.headers.iter().cloned();
            let said = json!({
                "headers": headers.collect::<std::collections::BTreeMap<_, _>>(),
                "body": outside::in_words(&request.body),
            });
            outside::sent(cx, SERVICE, to.as_str(), &said, answers).await?;
            let answered = tokio::time::timeout(WITHIN, answers.delays(WITHIN)).await;
            Ok(answered.map_err(|_| Refused::TooLong).map(|()| Answer {
                status: if answers == Answers::Refuses {
                    422
                } else {
                    204
                },
                headers: Vec::new(),
                body: bytes::Bytes::new(),
            }))
        }
    }
}

async fn send(
    cx: &Context,
    out: &Outgoing,
    stands: &Stands,
    url: &str,
    secrets: &[String],
    one: Due,
) -> Result<Went> {
    let at = cx.now();
    let body = serde_json::to_vec(&json!({
        "type": format!("{}.{}", one.kind, past(&one.op)),
        "timestamp": one.at.to_string(),
        "data": {"kind": one.kind, "id": one.record_id, "op": one.op, "version": one.version, "change": one.change_id},
    }))?;
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let message = one.id.to_string();
    let signature = sign::signature(&secrets, &message, at.as_second(), &body);
    let request = Request::post(url, body)
        .header("content-type", "application/json")
        .header("webhook-id", message)
        .header("webhook-timestamp", at.as_second().to_string())
        .header("webhook-signature", signature)
        .within(WITHIN)
        .most(64 << 10);
    let way = side_of(stands, url, one.turn);
    let sent = goes(cx, out, request, way).await?;
    let (status, error) = match &sent {
        Ok(answer) if (200..300).contains(&answer.status) => (Some(answer.status), None),
        Ok(answer) => (
            Some(answer.status),
            Some(format!("answered {}", answer.status)),
        ),
        Err(Refused::TooLong) => (None, Some("no answer within 10 seconds".to_owned())),
        Err(why) => (None, Some(why.to_string())),
    };
    let again = usize::try_from(one.tries)
        .ok()
        .and_then(|n| AGAIN.get(n).copied());
    let (state, wait) = match (&error, again) {
        (None, _) => ("sent", SignedDuration::ZERO),
        (Some(_), None) => ("failed", SignedDuration::ZERO),
        (Some(_), Some(wait)) => ("waiting", wait),
    };
    // A little more at random, so that what failed together is not tried together.
    let more = i64::try_from(wait.as_millis() / 2).unwrap_or_default();
    let more = SignedDuration::from_millis(rand::random_range(0..=more));
    Ok(Went {
        id: one.id,
        tried: true,
        state,
        status: status.map(i32::from),
        error,
        next_at: cx.now() + wait + more,
        simulated: way != Way::Real,
    })
}

/// Writes how they went. Where nothing goes through, the hook rests; where nothing has for three days, it is stopped and whoever
/// made it is told. What was put in before a switch goes to the side of then, and says nothing of the one that is `simulated` or not
/// now. Says whether to go on.
async fn outcome(tx: &Tx, hook: On, went: &[Went], simulated: bool) -> Result<bool> {
    let ids: Vec<Uuid> = went.iter().map(|w| w.id.uuid()).collect();
    let tried: Vec<bool> = went.iter().map(|w| w.tried).collect();
    let state: Vec<&str> = went.iter().map(|w| w.state).collect();
    let status: Vec<Option<i32>> = went.iter().map(|w| w.status).collect();
    let error: Vec<Option<&str>> = went.iter().map(|w| w.error.as_deref()).collect();
    let next: Vec<Timestamp> = went.iter().map(|w| w.next_at).collect();
    let now = tx.now();
    tx.execute(
        "UPDATE roka_hooks.delivery d SET tries = d.tries + w.tried::int, state = w.state, status = w.status, error = w.error, next_at = w.next_at, sent_at = CASE WHEN w.state = 'sent' THEN $7::timestamptz END
         FROM unnest($1::uuid[], $2::bool[], $3::text[], $4::int[], $5::text[], $6::timestamptz[]) AS w (id, tried, state, status, error, next_at)
         WHERE d.id = w.id AND d.state = 'waiting'",
        &[&ids, &tried, &state, &status, &error, &next, &now],
    )
    .await?;
    let of_now = || went.iter().filter(|w| w.tried && w.simulated == simulated);
    let failed = of_now().filter(|w| w.state != "sent").count();
    let through = of_now().any(|w| w.state == "sent");
    if failed == 0 || through {
        if hook.failing_since.is_some() && through {
            tx.execute(
                "UPDATE roka_hooks.hook SET failing_since = NULL, failures = 0, rests_until = NULL WHERE id = $1",
                &[&hook.id],
            )
            .await?;
        }
        return Ok(true);
    }
    let since = hook.failing_since.unwrap_or(now);
    let down = now.duration_since(since);
    let until = now + (down / 2).clamp(RESTS.0, RESTS.1);
    let failures: i32 = tx
        .scalar(
            "UPDATE roka_hooks.hook SET failing_since = $2, failures = failures + 1, rests_until = $3 WHERE id = $1 RETURNING failures",
            &[&hook.id, &since, &until],
        )
        .await?;
    // Three days on end, and tried often enough to be sure: two failures days apart are no hook that is down.
    if failures < FAILURES || down < GIVE_UP {
        tx.enqueue_at(Send { hook: hook.id }, until)?;
        return Ok(false);
    }
    tx.execute(
        "UPDATE roka_hooks.hook SET on_since = NULL WHERE id = $1",
        &[&hook.id],
    )
    .await?;
    tx.execute(
        "UPDATE roka_hooks.delivery SET state = 'held' WHERE hook_id = $1 AND state = 'waiting'",
        &[&hook.id],
    )
    .await?;
    // Whoever looks after the system is told of it by that.
    let told = who_holds(tx, LOOK_AFTER_SYSTEM, Scope::Everything).await?;
    if !told.contains(&hook.created_by) {
        let says = match simulated {
            true => "roka.hooks.stopped.simulated",
            false => "roka.hooks.stopped",
        };
        let says = Text::words(says, json!({"hook": hook.id.to_string()}));
        tx.notify(
            hook.created_by,
            Notice::new("roka.hooks.stopped", says)
                .link(format!("/api/hooks/{}/deliveries", hook.id)),
        )?;
    }
    tx.about("hook", hook.id);
    Ok(false)
}

/// insert, update, delete as Standard Webhooks names what happened: `order.created`.
fn past(op: &str) -> &'static str {
    match op {
        "insert" => "created",
        "delete" => "deleted",
        _ => "updated",
    }
}
