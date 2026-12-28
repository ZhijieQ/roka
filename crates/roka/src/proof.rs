use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, bail, ensure};
use jiff::{SignedDuration, Timestamp, civil::Date};
use roka_core::{
    Account, AtWork, Context, Id, Reader, Record, Refusal, Result, Round, Schema, Tx,
    proof::{self, Faulty, Restored, Wrong},
};
use roka_web::{Found, Json, Lookout, Module, Path, Said, Trouble, get, post, put};
use roka_words::Text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Program, adjust::MANAGE_SETTINGS, looked_up::READ_AUDIT};

const SHOWN: i64 = 200;
const LATE: SignedDuration = SignedDuration::from_hours(24);

pub(crate) struct Suggested(pub Vec<&'static str>);

pub(crate) fn added_to(module: Module) -> Module {
    module
        .routes([
            get("/api/audit/proof", READ_AUDIT, stands),
            put("/api/audit/proof", MANAGE_SETTINGS, choose)
                .named("prove")
                .refuses(&["no_keys"])
                .confirmed(),
            post("/api/audit/proof/{id}/seen", MANAGE_SETTINGS, see)
                .named("seen")
                .confirmed(),
        ])
        .round(
            Round::every(Duration::from_mins(1), "audit.chain", async |due| {
                proof::join(due.context()).await
            })
            .always("what is proved is joined whatever may be done to the system")
            .never_waits("whoever has it wait could alter what is not joined yet"),
        )
        .round(
            Round::every(Duration::from_mins(5), "audit.check", async |due| {
                proof::check_round(due.context()).await
            })
            .always("whether the audit was altered is looked at whatever may be done to the system")
            .at_least_every(Duration::from_hours(1)),
        )
        .looks_out(
            Lookout::new(
                "roka.watch.proof",
                &[
                    "roka.watch.proof.gone",
                    "roka.watch.proof.altered",
                    "roka.watch.proof.added",
                    "roka.watch.proof.section_gone",
                    "roka.watch.proof.section_altered",
                    "roka.watch.proof.choice",
                    "roka.watch.proof.unsent",
                ],
                look,
            )
            .every(Duration::from_mins(1)),
        )
}

#[derive(Serialize, Schema)]
#[schema(name = "AuditProof")]
struct Proof {
    /// Nothing can be proved without APP_KEYS.
    has_keys: bool,
    /// A copy of each section goes to a place outside the database.
    has_outside: bool,
    what: Vec<What>,
    /// When all that was to be looked at was last looked at.
    checked_at: Option<Timestamp>,
    /// Up to when all of it agrees.
    agrees_until: Option<Timestamp>,
    /// Up to when the copies are outside.
    sent_at: Option<Timestamp>,
    /// Since when some wait to be sent there.
    waits_since: Option<Timestamp>,
    /// How many places do not agree.
    wrong: i64,
    /// The first of them.
    faults: Vec<Fault>,
}

/// What may be proved: a kind of record, or lines that are of none.
#[derive(Serialize, Schema)]
#[schema(name = "AuditProved")]
struct What {
    name: String,
    /// It is a kind of record.
    is_kind: bool,
    /// The system says that it should be.
    suggested: bool,
    /// From when on it is proved; none: it is not.
    since: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
#[schema(name = "AuditFault")]
struct Fault {
    id: Uuid,
    fault: Wrong,
    at: Option<Timestamp>,
    /// Of the line it is.
    action: Option<String>,
    kind: Option<String>,
    record_id: Option<Uuid>,
    account_id: Option<Id<Account>>,
    account: Option<String>,
    acting_id: Option<Id<Account>>,
    /// Where what is proved was altered: which.
    what: Vec<String>,
    found_at: Timestamp,
    seen_at: Option<Timestamp>,
    seen_by: Option<Id<Account>>,
    seen_why: Option<String>,
}

#[derive(Record)]
struct Login {
    account_id: Id<Account>,
    value: String,
}

async fn logins(db: &Reader, all: &[Faulty]) -> Result<HashMap<Id<Account>, String>> {
    let ids: Vec<Id<Account>> = all.iter().filter_map(|one| one.account_id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = "SELECT DISTINCT ON (account_id) account_id, value FROM roka_accounts.login WHERE account_id = ANY ($1) ORDER BY account_id, kind DESC";
    let all: Vec<Login> = db.all(sql, &[&ids]).await?;
    Ok(all
        .into_iter()
        .map(|one| (one.account_id, one.value))
        .collect())
}

async fn stands(db: Reader) -> Result<Json<Proof>> {
    db.require_everywhere(READ_AUDIT)?;
    let cx = db.context();
    let stands = proof::stands(&db).await?;
    let mut since: BTreeMap<String, Timestamp> = BTreeMap::new();
    for one in proof::chosen(&db).await? {
        if one.until.is_none() {
            since.insert(one.what, one.since);
        }
    }
    let suggested: Arc<Suggested> = db.shared()?;
    let mut kinds: Vec<&str> = proof::kinds(&cx.kinds).collect();
    kinds.sort_unstable();
    let groups = proof::GROUPS.iter().map(|name| (*name, false));
    let what = groups.chain(kinds.into_iter().map(|name| (name, true)));
    let what = what.map(|(name, is_kind)| What {
        name: name.to_owned(),
        is_kind,
        suggested: suggested.0.contains(&name),
        since: since.get(name).copied(),
    });
    let what = what.collect();
    let faults = proof::faults(&db, false, SHOWN).await?;
    let logins = logins(&db, &faults).await?;
    let faults = faults.into_iter().map(|one| {
        let is_choice = one.fault == Wrong::Choice;
        let (kind, what) = match one.kind {
            Some(what) if is_choice => (None, what.split(',').map(str::to_owned).collect()),
            kind => (kind, Vec::new()),
        };
        Fault {
            id: one.id,
            fault: one.fault,
            at: one.at,
            action: one.action,
            kind,
            record_id: one.record_id,
            account_id: one.account_id,
            account: one.account_id.and_then(|id| logins.get(&id).cloned()),
            acting_id: one.acting_id,
            what,
            found_at: one.found_at,
            seen_at: one.seen_at,
            seen_by: one.seen_by,
            seen_why: one.seen_why,
        }
    });
    let faults = faults.collect();
    let has_outside = proof::has_outside(cx);
    Ok(Json(Proof {
        has_keys: !cx.keys.first().is_empty(),
        has_outside,
        what,
        checked_at: stands.ended_at,
        agrees_until: stands.agrees_until,
        sent_at: stands.sent_until,
        waits_since: stands.unsent_since.filter(|_| has_outside),
        wrong: stands.wrong,
        faults,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "AuditProves")]
struct Chosen {
    /// All that is to be proved from now on; what is not among them is not any more.
    #[check(items = 0..=1000)]
    what: Vec<String>,
}

async fn choose(tx: Tx, Json(chosen): Json<Chosen>) -> Result<()> {
    tx.require_everywhere(MANAGE_SETTINGS)?;
    let what: BTreeSet<String> = chosen.what.into_iter().collect();
    let kinds = &tx.context().kinds;
    let is_known = |name: &String| proof::is_there(kinds, name);
    if !what.iter().all(is_known) {
        return Err(Refusal::invalid(vec![roka_core::Fault::new("what", "unknown")]).into());
    }
    proof::choose(&tx, &what).await
}

#[derive(Deserialize, Schema)]
#[schema(name = "AuditFaultSeen")]
struct Seen {
    #[check(length = 1..=1000)]
    why: String,
}

async fn see(tx: Tx, Path(id): Path<Uuid>, Json(seen): Json<Seen>) -> Result<()> {
    tx.require_everywhere(MANAGE_SETTINGS)?;
    proof::see(&tx, id, &seen.why).await
}

fn named(fault: Wrong) -> (&'static str, &'static str) {
    match fault {
        Wrong::Gone => ("gone", "roka.watch.proof.gone"),
        Wrong::Altered => ("altered", "roka.watch.proof.altered"),
        Wrong::Added => ("added", "roka.watch.proof.added"),
        Wrong::SectionGone => ("section_gone", "roka.watch.proof.section_gone"),
        Wrong::SectionAltered => ("section_altered", "roka.watch.proof.section_altered"),
        Wrong::Choice => ("choice", "roka.watch.proof.choice"),
    }
}

fn within(key: &'static str) -> Value {
    Text::within(&Text::words(key, json!({})))
}

async fn look(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let stands = proof::stands(&db).await?;
    if !stands.sections {
        let nothing = Said::new("roka.watch.proof.none", json!({}));
        return Ok(Found::Nothing(nothing));
    }
    let all = proof::faults(&db, true, SHOWN).await?;
    let logins = logins(&db, &all).await?;
    let mut by_name: BTreeMap<&str, (&'static str, Vec<&Faulty>)> = BTreeMap::new();
    for one in &all {
        let (name, key) = named(one.fault);
        by_name.entry(name).or_insert((key, Vec::new())).1.push(one);
    }
    let mut troubles = Vec::new();
    for (name, (key, all)) in by_name {
        let Some(first) = all.first() else { continue };
        let who = first.account_id.and_then(|id| logins.get(&id));
        let who = who.map_or_else(|| within("roka.watch.proof.nobody"), |who| json!(who));
        let says = json!({
            "at": Text::moment(first.at.unwrap_or(first.found_at)),
            "what": first.action.as_deref().unwrap_or("?"),
            "who": who,
            "n": all.len(),
        });
        let trouble = Trouble::new(key).which(name).with(says);
        troubles.push(trouble.since(first.found_at));
    }
    let late = |since: &Timestamp| db.now().duration_since(*since) > LATE;
    if let Some(since) = stands.unsent_since.filter(late)
        && proof::has_outside(db.context())
    {
        let trouble = Trouble::new("roka.watch.proof.unsent").which("unsent");
        troubles.push(trouble.with(json!({"at": Text::moment(since)})));
    }
    let well = stands.agrees_until.map_or_else(
        || Said::new("roka.watch.proof.not_yet", json!({})),
        |at| Said::new("roka.watch.proof.now", json!({"at": Text::moment(at)})),
    );
    Ok(Found::of(troubles, Some(well)))
}

fn says(cx: &Context, at: Timestamp) -> String {
    let here = cx.zone.to_datetime(at);
    here.strftime("%Y-%m-%d %H:%M:%S").to_string()
}

async fn check(program: &Program, from: Option<Date>) -> anyhow::Result<()> {
    let cx = &program.cx;
    let since = from.map(|day| cx.zone.to_timestamp(day.at(0, 0, 0, 0)));
    let failed = roka_core::Error::into_anyhow;
    let agrees = proof::check_all(cx, since.transpose()?).await;
    let agrees = agrees.map_err(failed)?;
    let caller = roka_core::Caller::system("command audit check");
    let action = roka_core::Action::new("command.audit");
    let db = Reader::begin(cx, caller, action).await.map_err(failed)?;
    let chosen = proof::chosen(&db).await.map_err(failed)?;
    if chosen.is_empty() {
        println!("--   nothing of the audit is proved: nobody chose any of it");
        return Ok(());
    }
    for one in &chosen {
        let until = one.until.map(|at| format!(" to {}", says(cx, at)));
        let until = until.unwrap_or_default();
        println!(
            "ok   {} is proved from {}{until}",
            one.what,
            says(cx, one.since)
        );
    }
    println!(
        "ok   {} sections with {} lines were read",
        agrees.sections, agrees.rows
    );
    if agrees.wrong == 0 {
        if let Some(until) = agrees.until {
            println!("ok   all of it agrees, up to {}", says(cx, until));
        }
        return Ok(());
    }
    let all = proof::faults(&db, false, SHOWN).await.map_err(failed)?;
    let logins = logins(&db, &all).await.map_err(failed)?;
    for (nth, one) in all.iter().enumerate() {
        let whose = one.account_id;
        let whose = whose.map(|id| logins.get(&id).cloned().unwrap_or_else(|| id.to_string()));
        let of = match (&one.kind, one.record_id) {
            (Some(kind), Some(id)) => format!(" {kind} {id}"),
            (Some(what), None) => format!(" {what}"),
            _ => String::new(),
        };
        println!(
            "{}   {}: {} {}{of} by {}",
            if nth == 0 { "FIRST" } else { "WRONG" },
            named(one.fault).0,
            one.at.map(|at| says(cx, at)).unwrap_or_default(),
            one.action.as_deref().unwrap_or("-"),
            whose.as_deref().unwrap_or("-"),
        );
    }
    bail!("the audit does not agree in {} places", agrees.wrong)
}

pub(crate) async fn command(program: Program, rest: &[&str]) -> anyhow::Result<()> {
    match rest {
        ["check"] => check(&program, None).await,
        ["check", "--from", day] => {
            let day = day.parse().context("--from takes a day: 2026-12-28")?;
            check(&program, Some(day)).await
        }
        ["restored"] => {
            let done = proof::restored(&program.cx).await;
            match done.map_err(roka_core::Error::into_anyhow)? {
                Restored::Said => println!("it is said that the database was put back"),
                Restored::Nothing => {
                    println!("nothing of the audit is proved: nothing is to be said")
                }
            }
            Ok(())
        }
        _ => bail!("audit check [--from <day>], or audit restored"),
    }
}

pub(crate) fn fits(suggested: &[&'static str], kinds: &roka_core::Kinds) -> anyhow::Result<()> {
    let unknown = |name: &&&'static str| !proof::is_there(kinds, name);
    let unknown: Vec<_> = suggested.iter().filter(unknown).copied().collect();
    ensure!(
        unknown.is_empty(),
        "App::suggests_proof names what there is not: {}",
        unknown.join(", ")
    );
    Ok(())
}
