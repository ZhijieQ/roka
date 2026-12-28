//! A system for trying as it was at the beginning: all that was done in it goes, what is made up is put in anew, and who may come in and
//! how the system is set stays.

use std::{collections::BTreeSet, time::Duration};

use anyhow::{anyhow, bail};
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Caller, Context, Id, Permission, Reader, Record, Refusal, Result, Schema, Tx,
};
use roka_web::{Json, Route, get, post};
use serde::Serialize;
use tokio_postgres::Client;

use crate::{Program, which};

/// To empty a system for trying and have it begin anew.
pub const RESET: Permission = Permission::new(
    "system.reset",
    "Empty the system for trying, and have it begin anew",
);

/// Of Roka's own, what goes with the records of the modules.
const GOES: &[&str] = &[
    "roka.request",
    "roka.audit_checked",
    "roka.audit_fault",
    "roka.audit_section",
    "roka.audit_waits",
    "roka.bin",
    "roka.numbering",
    "roka.outside_sent",
    "roka.step",
    "roka.warm_brought_back",
    "roka_tasks.task",
    "roka_tasks.batch",
    "roka_tasks.look",
    "roka_notices.notice",
    "roka_notices.sent",
    "roka_notices.standing",
    "roka_files.virus_told",
    "roka_hooks.delivery",
    "roka_hooks.received",
    "roka_hooks.known",
    "roka_streams.said",
];
/// It goes too, and yet nobody gives himself a right by it from the seat of another.
const GOES_GUARDED: &[&str] = &["roka_permissions.stand_in"];
/// What stays, and is changed by nobody from the seat of another: who comes in and how, what he may, and how the system is set.
const STAYS: &[&str] = &[
    "roka.setting",
    "roka.audit_proved",
    "roka.work_day",
    "roka_accounts.account",
    "roka_accounts.factor",
    "roka_accounts.identity",
    "roka_accounts.kept",
    "roka_accounts.link",
    "roka_accounts.login",
    "roka_accounts.number",
    "roka_accounts.passkey",
    "roka_accounts.recovery_code",
    "roka_directory.member",
    "roka_directory.person",
    "roka_directory.team",
    "roka_hooks.hook",
    "roka_hooks.source",
    "roka_notices.choice",
    "roka_notices.chose",
    "roka_notices.quiet",
    "roka_oauth.client",
    "roka_oauth.secret",
    "roka_oauth.signed_in",
    "roka_permissions.grant",
    "roka_permissions.pause",
    "roka_permissions.role",
];
/// What the system keeps for itself: it stays, or something of it goes by the kind of record it is of.
#[cfg(test)]
const ITS_OWN: &[&str] = &[
    "roka.answered",
    "roka.audit",
    "roka.audit_key",
    "roka.beside",
    "roka.in_memory",
    "roka.machine",
    "roka.machine_run",
    "roka.old_state",
    "roka.outside",
    "roka.removal",
    "roka.room",
    "roka.round",
    "roka.seed",
    "roka.share",
    "roka.sign_of_life",
    "roka.token",
    "roka.trouble",
    "roka.warm_link",
    "roka.watched",
    "roka_accounts.answered",
    "roka_accounts.attempt",
    "roka_accounts.renewed",
    "roka_accounts.retired",
    "roka_accounts.session",
    "roka_accounts.shut",
    "roka_accounts.text_code",
    "roka_cold.block",
    "roka_cold.forget",
    "roka_cold.pack",
    "roka_cold.point",
    "roka_cold.shape",
    "roka_cold.stays",
    "roka_cold.told",
    "roka_cold.void",
    "roka_files.file",
    "roka_files.look",
    "roka_files.moved",
    "roka_files.scanner",
    "roka_hooks.cursor",
    "roka_mcp.waiting",
    "roka_migrations.ran",
    "roka_oauth.code",
    "roka_oauth.ended",
    "roka_oauth.key",
    "roka_permissions.role_was",
    "roka_permissions.version",
    "roka_streams.heard",
    "roka_streams.place",
    "roka_streams.turn",
    "roka_system.mark",
    "roka_tasks.deadline",
    "roka_tasks.kind",
    "roka_web.asked",
];
/// Of those, what a database that is made anew is given besides [`STAYS`]: what was said of whom, and what each file and session is.
const BROUGHT: &[&str] = &[
    "roka.audit",
    "roka.audit_key",
    "roka.seed",
    "roka.share",
    "roka.token",
    "roka_accounts.retired",
    "roka_accounts.session",
    "roka_accounts.shut",
    "roka_files.file",
    "roka_files.look",
    "roka_permissions.role_was",
    "roka_permissions.version",
];
/// The rounds that take away the files of what went, and its packs.
const TAKE_AWAY: &[&str] = &["files.clean", "roka.packs"];

/// Which tables of the modules stay ([`Module::keeps`]).
pub(crate) struct Keeps(pub Vec<&'static str>);

/// The tables that whoever sits in the seat of another does not change.
pub(crate) fn guarded(keeps: &[&'static str]) -> Vec<&'static str> {
    [STAYS, GOES_GUARDED, keeps].concat()
}

/// Only a system for trying has it.
pub(crate) fn routes() -> [Route; 2] {
    [
        get("/api/system/reset", RESET, look),
        post("/api/system/reset", RESET, reset)
            .named("reset")
            .refuses(&["reset_under_way"])
            .repeatable("what is as at the beginning is as at the beginning")
            .confirmed(),
    ]
}

/// How long what is under way may take before it is broken off.
const PATIENCE: Duration = Duration::from_secs(10);
/// Whoever did something so lately is still at it.
const LATELY: SignedDuration = SignedDuration::from_mins(10);

/// What would go, and what would stay.
#[derive(Debug, Serialize, Schema)]
#[schema(name = "ResetSeen")]
pub(crate) struct Seen {
    /// Which system this is, and which its database says it is of: `develop`, both.
    pub system: String,
    pub database: String,
    pub goes: Vec<Goes>,
    /// The kinds of records that stay.
    pub stays: Vec<String>,
    /// Who did something in the last ten minutes.
    pub at_it: Vec<Id<Account>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<Last>,
}

/// A kind of record, and how many there are of it.
#[derive(Debug, Serialize, Schema)]
#[schema(name = "ResetGoes")]
pub(crate) struct Goes {
    pub kind: String,
    pub count: i64,
}

/// When it was last done, and by whom; by nobody where a command did it.
#[derive(Debug, Serialize, Schema, Record)]
#[schema(name = "LastReset")]
pub(crate) struct Last {
    at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<Id<Account>>,
}

/// What was done.
#[derive(Debug, Serialize, serde::Deserialize, Schema)]
pub struct WasReset {
    /// So many records went, and so many were put in.
    pub gone: i64,
    pub put_in: i64,
}

async fn look(db: Reader) -> Result<Json<Seen>> {
    db.require_everywhere(RESET)?;
    seen(&db).await.map(Json)
}

/// A kind goes with its table; what only shows the rows of another is not counted twice.
struct Kinds {
    go: Vec<(&'static str, &'static str)>,
    stay: Vec<&'static str>,
}

fn kinds(cx: &Context) -> Result<Kinds> {
    let keeps = cx.shared::<Keeps>()?;
    let stays = |table: &str| keeps.0.contains(&table) || is_rokas(table);
    let own = cx.kinds.all().map(|kind| (kind.name, kind.table));
    let with = cx.kinds.all_with().map(|one| (one.kind, one.table));
    let all: BTreeSet<_> = own.chain(with).collect();
    let (stay, go): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, table)| stays(table));
    Ok(Kinds {
        go,
        stay: stay.into_iter().map(|(kind, _)| kind).collect(),
    })
}

fn is_rokas(table: &str) -> bool {
    let schema = table.split('.').next().unwrap_or_default();
    schema == "roka" || schema.starts_with("roka_")
}

/// So many records a table that goes has, with those that were put aside or pressed.
async fn how_many(db: &Reader, table: &str) -> Result<i64> {
    db.unchecked("how many of a kind go, for who empties the system or is about to fill it")
        .scalar(
            &format!(
                "SELECT (SELECT count(*) FROM {table}) + (SELECT coalesce(sum(b.records - (SELECT count(*) FROM roka_cold.void v WHERE v.block = b.id)), 0)::bigint
                 FROM roka_cold.block b JOIN roka.warm_link l ON l.kind = b.kind AND l.nth = 0 AND l.cold WHERE l.\"table\" = $1)"
            ),
            &[&table],
        )
        .await
}

pub(crate) async fn seen(db: &Reader) -> Result<Seen> {
    let cx = db.context();
    let kinds = kinds(cx)?;
    let mut goes = Vec::new();
    let mut counted = BTreeSet::new();
    for (kind, table) in kinds.go {
        if !counted.insert(table) {
            continue;
        }
        goes.push(Goes {
            kind: kind.to_owned(),
            count: how_many(db, table).await?,
        });
    }
    let at_it: Vec<AtIt> = db
        .all(
            "SELECT DISTINCT account_id FROM roka_accounts.session WHERE seen_at > $1 AND agent <> 'seed' ORDER BY 1",
            &[&(db.now() - LATELY)],
        )
        .await?;
    let last = db
        .maybe(
            "SELECT at, account_id AS by FROM roka.audit WHERE action = $1 AND outcome = 'done' ORDER BY id DESC LIMIT 1",
            &[&ACTION],
        )
        .await?;
    let own = cx.write.get().await?;
    let of = which::of(&own).await?.unwrap_or_default();
    Ok(Seen {
        system: cx.system.to_string(),
        database: of.to_string(),
        goes,
        stays: kinds.stay.into_iter().map(str::to_owned).collect(),
        at_it: at_it.into_iter().map(|one| one.account_id).collect(),
        last,
    })
}

#[derive(Record)]
struct AtIt {
    account_id: Id<Account>,
}

async fn reset(tx: Tx) -> Result<Json<WasReset>> {
    tx.caller().is_here_himself()?;
    tx.require_everywhere(RESET)?;
    begin_anew(&tx).await.map(Json)
}

/// What it is called in the audit, by whichever way it is done.
const ACTION: &str = "system.reset";

impl Program {
    /// What would go and what would stay: what the command `reset` says before anything is done.
    pub(crate) async fn reset_seen(&self) -> anyhow::Result<Seen> {
        self.is_for_trying()?;
        self.check_tables().await?;
        let (caller, action) = (Caller::system("command reset"), Action::new(ACTION));
        let db = Reader::begin(&self.cx, caller, action).await;
        let db = db.map_err(roka_core::Error::into_anyhow)?;
        seen(&db).await.map_err(roka_core::Error::into_anyhow)
    }

    /// Empties it and puts in anew what is made up, as the command `reset --yes` does.
    pub async fn reset(&self) -> anyhow::Result<WasReset> {
        self.is_for_trying()?;
        self.check_tables().await?;
        let (caller, action) = (Caller::system("command reset"), Action::new(ACTION));
        let done = self
            .cx
            .transaction(&caller, &action, |tx| async move { begin_anew(&tx).await })
            .await;
        done.map_err(roka_core::Error::into_anyhow)
    }

    /// The tables a database made anew is to be given of the one before, for `reset --yes` to bring the system to its beginning in it:
    /// where a migration was written anew that only this system had run. What was put aside is not among them, so nothing of what stays
    /// may be.
    pub async fn brings_along(&self) -> anyhow::Result<Vec<&'static str>> {
        self.is_for_trying()?;
        let keeps = self.cx.shared::<Keeps>();
        let keeps = keeps.map_err(roka_core::Error::into_anyhow)?;
        let all = [STAYS, BROUGHT, &keeps.0].concat();
        let db = self.cx.write.get().await?;
        let there = "SELECT to_regclass(t) IS NOT NULL, to_regclass(format('roka_warm.%I', t))::text FROM unnest($1::text[]) WITH ORDINALITY AS a (t, n) ORDER BY n";
        let mut brings = Vec::new();
        for (row, table) in db.query(there, &[&all]).await?.iter().zip(&all) {
            if !row.try_get::<_, bool>(0)? {
                continue;
            }
            if let Some(warm) = row.try_get::<_, Option<String>>(1)? {
                let some = format!("SELECT EXISTS (SELECT FROM {warm})");
                if db.query_one(&some, &[]).await?.try_get(0)? {
                    bail!(
                        "something of {table}, which stays, was put aside: bring it back first (old.manage), for it is not brought along from there"
                    );
                }
            }
            brings.push(*table);
        }
        let of = |kind: &&roka_core::Kind| all.contains(&kind.table);
        let kinds: Vec<_> = self
            .cx
            .kinds
            .all()
            .filter(of)
            .map(|kind| kind.name)
            .collect();
        let pressed =
            "SELECT string_agg(DISTINCT kind, ', ') FROM roka_cold.block WHERE kind = ANY ($1)";
        if let Some(kinds) = db
            .query_one(pressed, &[&kinds])
            .await?
            .try_get::<_, Option<String>>(0)?
        {
            bail!(
                "something of what stays was pressed ({kinds}): bring it back first (old.manage), for it is not brought along from there"
            );
        }
        Ok(brings)
    }

    /// Refuses the real system.
    pub(crate) fn is_for_trying(&self) -> anyhow::Result<()> {
        if self.settings.system.is_develop() {
            return Ok(());
        }
        bail!(
            "this is the real system (APP_SYSTEM is main): only one for trying is filled with what is made up, or emptied"
        )
    }
}

/// All of it in one transaction: it is as at the beginning, or as it was.
async fn begin_anew(tx: &Tx) -> Result<WasReset> {
    let cx = tx.context();
    if !cx.system.is_develop() {
        return Err(Refusal::not_found().into());
    }
    let (own, its) = {
        let db = cx.write.get().await?;
        let its = which::fits(&db, cx.system).await?;
        (which::may_be_emptied(&db).await?, its)
    };
    if !own || !its.is_some_and(roka_core::System::is_develop) {
        return Err(anyhow!(
            "this database was not made as one of a system for trying: it is not emptied"
        )
        .into());
    }
    let alone: bool = tx
        .scalar(
            "SELECT pg_try_advisory_xact_lock(hashtextextended('roka.system.reset', 0))",
            &[],
        )
        .await?;
    if !alone {
        return Err(Refusal::conflict("reset_under_way").into());
    }
    let kinds = kinds(cx)?;
    let mut gone = 0;
    let mut counted = BTreeSet::new();
    for (_, table) in &kinds.go {
        if counted.insert(*table) {
            gone += how_many(tx, table).await?;
        }
    }
    // What is old of Roka's own goes with the rest.
    let old = cx.kinds.warm().filter(|one| GOES.contains(&one.table));
    let going = kinds.go.iter().map(|(kind, _)| *kind);
    let going: Vec<&str> = going.chain(old.map(|one| one.kind)).collect();
    empty(tx, &going).await?;
    #[cfg(feature = "files")]
    files_go(tx, &kinds.stay).await?;
    let put_in = crate::seed::put_in_again(tx).await?;
    tx.execute(
        "UPDATE roka.round SET at = $2 WHERE name = ANY ($1) AND paused_at IS NULL",
        &[&TAKE_AWAY, &tx.now()],
    )
    .await?;
    tx.note("gone", gone);
    tx.note("put_in", put_in);
    all_is_another(tx);
    Ok(WasReset { gone, put_in })
}

/// Whoever looks at anything looks again, on every instance.
pub(crate) fn all_is_another(tx: &Tx) {
    tx.with_commit(|last| {
        let nothing_by_name = "SELECT pg_notify($1, '')";
        last.read(
            "all is another",
            nothing_by_name,
            vec![Box::new(roka_core::CHANNEL)],
        );
    });
    let cx = tx.context().clone();
    tx.after_commit_waiting(move || async move {
        crate::program::hears(&cx, &roka_core::Said::Anything).await;
        cx.wake();
    });
}

/// Whoever is at something finishes it; what takes longer is broken off, for this waits for all of them and all others wait for it.
async fn empty(tx: &Tx, kinds: &[&str]) -> Result<()> {
    let cx = tx.context();
    let (tables, sequences) = tables(tx).await?;
    let me: i32 = tx.scalar("SELECT pg_backend_pid()", &[]).await?;
    tx.execute("SET LOCAL lock_timeout = '60s'", &[]).await?;
    let breaks_off = async {
        loop {
            tokio::time::sleep(PATIENCE).await;
            let db = cx.write.get().await?;
            let sql =
                "SELECT count(pg_terminate_backend(pid)) FROM unnest(pg_blocking_pids($1)) AS pid";
            db.execute(sql, &[&me]).await.map_err(anyhow::Error::from)?;
        }
    };
    let now = tx.now();
    let with: [&(dyn roka_core::__private::ToSql + Sync); 4] = [&tables, &sequences, &kinds, &now];
    let empties = tx.execute("SELECT roka_system.empty($1, $2, $3, $4)", &with);
    tokio::select! {
        done = empties => done.map(drop),
        broken = breaks_off => {
            let broken: Result<()> = broken;
            broken
        }
    }
}

#[derive(Record)]
struct Named {
    name: String,
}

/// The tables that go, the modules' and Roka's, and the sequences of the modules that no table brings along.
async fn tables(tx: &Tx) -> Result<(Vec<String>, Vec<String>)> {
    let keeps = tx.shared::<Keeps>()?;
    let of_modules = "n.nspname !~ '^(pg_|roka_)' AND n.nspname NOT IN ('roka', 'information_schema') AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e')";
    let kept = "to_regclass(t) FROM unnest($1::text[]) AS t WHERE to_regclass(t) IS NOT NULL";
    let theirs: Vec<Named> = tx
        .all(
            &format!("SELECT format('%I.%I', n.nspname, c.relname) AS name FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p') AND {of_modules} AND c.oid <> ALL (SELECT {kept}) ORDER BY 1"),
            &[&keeps.0],
        )
        .await?;
    let sequences: Vec<Named> = tx
        .all(
            &format!("SELECT format('%I.%I', n.nspname, c.relname) AS name FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'S' AND {of_modules} AND c.oid <> ALL (SELECT {kept}) AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i')) ORDER BY 1"),
            &[&keeps.0],
        )
        .await?;
    let own = GOES.iter().chain(GOES_GUARDED).map(|one| (*one).to_owned());
    Ok((
        theirs.into_iter().map(|one| one.name).chain(own).collect(),
        sequences.into_iter().map(|one| one.name).collect(),
    ))
}

/// The files of what went, and those no record had yet, whole or not: the next round takes their bytes away wherever they lie, and then
/// their rows. No scanner looks at them any more.
#[cfg(feature = "files")]
async fn files_go(tx: &Tx, stay: &[&str]) -> Result<()> {
    let sql = "WITH gone AS (UPDATE roka_files.file SET goes = true, kind = NULL, record_id = NULL, sent_at = '-infinity' WHERE NOT goes AND (kind IS NULL OR kind <> ALL ($1)) RETURNING id)
        DELETE FROM roka_files.look WHERE file IN (SELECT id FROM gone)";
    tx.execute(sql, &[&stay]).await.map(drop)
}

/// What is wrong with what is said to stay: a table that is not there, or something that stays and points to what goes, which would point
/// to nothing afterwards.
pub(crate) async fn wrong(db: &Client, keeps: &[&'static str]) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT t FROM unnest($1::text[]) AS t WHERE to_regclass(t) IS NULL";
    let mut wrong = Vec::new();
    for row in db.query(sql, &[&keeps]).await? {
        let table: String = row.try_get(0)?;
        wrong.push(format!("{table} is to stay when the system is reset (Module::keeps), and there is no such table"));
    }
    let stays = [STAYS, keeps].concat();
    let sql = "SELECT k.conrelid::regclass::text, (SELECT string_agg(a.attname, ', ') FROM pg_attribute a WHERE a.attrelid = k.conrelid AND a.attnum = ANY (k.conkey)), k.confrelid::regclass::text
        FROM pg_constraint k JOIN pg_class c ON c.oid = k.confrelid JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE k.contype = 'f' AND k.conrelid IN (SELECT to_regclass(t) FROM unnest($1::text[]) AS t) AND k.confrelid <> ALL (SELECT to_regclass(t) FROM unnest($1::text[]) AS t WHERE to_regclass(t) IS NOT NULL)
          AND n.nspname !~ '^roka' ORDER BY 1, 2";
    for row in db.query(sql, &[&stays]).await? {
        let (table, columns, to): (String, String, String) =
            (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        wrong.push(format!(
            "{table} stays when the system is reset (Module::keeps), and its {columns} points to {to}, which goes: both stay, or neither"
        ));
    }
    Ok(wrong)
}

/// The same of what a record of a kind that stays names by the id of another without a key in the database.
pub(crate) fn wrong_pointers(cx: &Context, keeps: &[&'static str]) -> Vec<String> {
    let goes = |table: &str| !keeps.contains(&table) && !is_rokas(table);
    let mut wrong = Vec::new();
    for kind in cx.kinds.all().filter(|kind| !goes(kind.table)) {
        for to in (kind.points)() {
            let Some(other) = cx.kinds.of_type(to.to) else {
                continue;
            };
            if goes(other.table) {
                wrong.push(format!(
                    "{} stays when the system is reset (Module::keeps), and its {} points to {}, which goes: both stay, or neither",
                    kind.name, to.field, other.name
                ));
            }
        }
    }
    wrong
}

/// Whether a database that is about to be filled has records in it: which kinds.
pub(crate) async fn there(tx: &Tx) -> Result<Vec<&'static str>> {
    let mut there = Vec::new();
    for (kind, table) in kinds(tx.context())?.go {
        if how_many(tx, table).await? > 0 {
            there.push(kind);
        }
    }
    Ok(there)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_table_of_roka_goes_or_stays() {
        let all = [
            roka_core::MIGRATIONS,
            roka_web::MIGRATIONS,
            roka_accounts::MIGRATIONS,
            roka_permissions::MIGRATIONS,
            roka_tasks::MIGRATIONS,
            roka_notices::MIGRATIONS,
            #[cfg(feature = "streams")]
            roka_streams::MIGRATIONS,
            #[cfg(feature = "files")]
            roka_files::MIGRATIONS,
            #[cfg(feature = "hooks")]
            roka_hooks::MIGRATIONS,
            #[cfg(feature = "directory")]
            roka_directory::MIGRATIONS,
            #[cfg(any(feature = "assistants", feature = "provider"))]
            roka_oauth::MIGRATIONS,
            #[cfg(feature = "assistants")]
            roka_mcp::MIGRATIONS,
        ];
        let known = [GOES, GOES_GUARDED, STAYS, ITS_OWN].concat();
        assert!(BROUGHT.iter().all(|one| ITS_OWN.contains(one)));
        let once: BTreeSet<_> = known.iter().collect();
        assert_eq!(once.len(), known.len(), "one of them is said twice");
        let mut there = BTreeSet::new();
        for set in all {
            for file in set.files {
                for line in file.sql.lines() {
                    let name = |said: &str| line.strip_prefix(said)?.split([' ', '(', ';']).next();
                    there.extend(name("CREATE TABLE "));
                    let gone = line.strip_prefix("DROP TABLE ").unwrap_or_default();
                    for one in gone.trim_end_matches(';').split(", ") {
                        there.remove(one);
                    }
                }
            }
        }
        let forgotten: Vec<_> = there.iter().filter(|one| !known.contains(one)).collect();
        assert!(
            forgotten.is_empty(),
            "does it go when a system for trying is reset, or stay? {forgotten:?}"
        );
    }
}
