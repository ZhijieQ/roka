//! For whoever looks after the files that did not pass: which there are, and to let them through, take away what is in them or have them
//! looked at again. And how it stands, for the same people and for the command `check`.

use std::sync::Arc;

use anyhow::ensure;
use bytes::Bytes;
use futures_util::stream;
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Caller, Context, Cut, Due, Id, PartAsked, Reader, Record, Refusal, Result,
    RowsOf, Schema, Tx, refuse,
};
use roka_web::{Json, Path, Query, Visit};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    File, Files,
    clamd::{Clamd, MOST, No, Said, Unfit},
    cleaning::bytes_go,
    giving,
    virus::{
        ASKED, HeldAs, LOOK_AFTER, SCANNER, SIGNATURES_OLD, Scanner, VIRUS_KEPT, begin,
        has_changed, quiet, watches, watches_all,
    },
};

const FIT: &str = "file_not_held";
const NOT_SET: &str = "scanner_not_set";
pub(crate) const REFUSED: &[&str] = &[FIT];
pub(crate) const REFUSED_AGAIN: &[&str] = &[FIT, NOT_SET];

#[derive(Deserialize, Schema)]
#[schema(name = "HeldAsked")]
pub(crate) struct Asked {
    /// Left out: all of them.
    state: Option<HeldAs>,
    /// 50 where nothing is said.
    #[check(range = 1..=200)]
    limit: Option<u16>,
    /// The `next_cursor` of the part before; the `prev_cursor` for what comes right before it.
    cursor: Option<String>,
    /// What is before and behind this place: the id of one of them, or a moment.
    around: Option<String>,
}

#[derive(Record)]
struct Row {
    id: Id<File>,
    name: String,
    r#type: String,
    size: i64,
    held: HeldAs,
    what: Option<String>,
    sent_by: Id<Account>,
    sent_at: Timestamp,
    since: Timestamp,
    kind: Option<String>,
    record_id: Option<Uuid>,
}

/// A file nobody has, or not yet.
#[derive(Serialize, Schema)]
#[schema(name = "HeldFile")]
pub(crate) struct Seen {
    id: Id<File>,
    name: String,
    r#type: String,
    size: i64,
    is: HeldAs,
    /// What the virus is called; or why it cannot be looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    what: Option<String>,
    sent_by: Id<Account>,
    sent_at: Timestamp,
    /// It has been so since then.
    since: Timestamp,
    /// The kind of the record it is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    /// That record, where whoever asks sees it.
    #[serde(skip_serializing_if = "Option::is_none")]
    record_id: Option<Uuid>,
    /// Its content is removed then.
    #[serde(skip_serializing_if = "Option::is_none")]
    goes_at: Option<Timestamp>,
}

/// The newest first.
pub(crate) async fn list(db: Reader, Query(asked): Query<Asked>) -> Result<Json<Cut<Seen>>> {
    db.require_everywhere(LOOK_AFTER)?;
    watches_all(&db);
    let Asked {
        state,
        limit,
        cursor,
        around,
    } = asked;
    let its = RowsOf {
        list: &format!("held files {state:?}"),
        kind: "",
        of: None,
        sql: "SELECT f.id, f.name, f.type, f.size, f.held, f.held_by AS what, f.sent_by, f.sent_at, l.since, f.kind, f.record_id FROM roka_files.file f JOIN roka_files.look l ON l.file = f.id WHERE f.held IS NOT NULL AND ($1::text IS NULL OR f.held = $1) AND f.emptied_at IS NULL AND NOT f.goes",
        with: &[&state],
    };
    let part = PartAsked {
        limit,
        cursor,
        around,
    };
    let Cut {
        data: rows,
        at,
        prev_cursor,
        next_cursor,
    } = db.part_of(its, &part, |one: &Row| one.id.uuid()).await?;
    let mut kinds: Vec<&str> = rows.iter().filter_map(|row| row.kind.as_deref()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let mut sees = Vec::new();
    for name in kinds {
        let Some(kind) = db.context().kinds.get(name) else {
            continue;
        };
        let its = rows.iter().filter(|row| row.kind.as_deref() == Some(name));
        let ids = its.filter_map(|row| row.record_id).collect();
        sees.extend((kind.which)(db.clone(), ids).await?);
    }
    let kept = SignedDuration::from_hours(24 * db.setting(&VIRUS_KEPT, None).await?);
    let data = rows.into_iter().map(|row| Seen {
        id: row.id,
        name: row.name,
        r#type: row.r#type,
        size: row.size,
        is: row.held,
        what: row.what,
        sent_by: row.sent_by,
        sent_at: row.sent_at,
        since: row.since,
        kind: row.kind,
        record_id: row.record_id.filter(|id| sees.contains(id)),
        goes_at: (row.held == HeldAs::Virus).then(|| row.since + kept),
    });
    Ok(Json(Cut {
        data: data.collect(),
        at,
        prev_cursor,
        next_cursor,
    }))
}

/// A file as it is now, for whoever may have it: a page that shows one that waits hears of it here.
pub(crate) async fn known(db: Reader, Path(id): Path<Id<File>>) -> Result<Json<File>> {
    watches(&db, id);
    giving::Kept::file(&db, id).await.map(Json)
}

#[derive(Deserialize, Schema)]
#[schema(name = "HeldFilesChosen")]
pub(crate) struct Chosen {
    #[check(items = 1..=100)]
    files: Vec<Id<File>>,
    /// Kept in the audit.
    #[check(length = 1..=500)]
    why: String,
}

#[derive(Deserialize, Schema)]
#[schema(name = "HeldFilesAgain")]
pub(crate) struct Again {
    /// Left out: all that cannot be looked at.
    #[check(items = 1..=100)]
    files: Option<Vec<Id<File>>>,
    /// Kept in the audit.
    #[check(length = 1..=500)]
    why: String,
}

#[derive(Record)]
struct Locked {
    id: Uuid,
    held: bool,
    given: bool,
    kind: Option<String>,
    record_id: Option<Uuid>,
}

/// These, each of which is held: or was let through by a person, where that will do.
async fn locked(tx: &Tx, chosen: &[Id<File>]) -> Result<Vec<Uuid>> {
    changed(tx, chosen, false).await
}
async fn changed(tx: &Tx, chosen: &[Id<File>], or_given: bool) -> Result<Vec<Uuid>> {
    let sql = "SELECT f.id, f.held IS NOT NULL AS held, l.given, f.kind, f.record_id FROM roka_files.look l JOIN roka_files.file f ON f.id = l.file WHERE l.file = ANY ($1) AND f.emptied_at IS NULL AND NOT f.goes ORDER BY l.file FOR UPDATE";
    let mut all: Vec<Locked> = tx.all(sql, &[&chosen]).await?;
    all.retain(|one| one.held || (or_given && one.given));
    let others: Vec<_> = chosen
        .iter()
        .filter(|id| !all.iter().any(|one| one.id == id.uuid()))
        .collect();
    if !others.is_empty() {
        return Err(Refusal::new(422, FIT).about(others)?.into());
    }
    let ids = all.iter().map(|one| one.id).collect();
    for one in all {
        tx.about("file", one.id);
        has_changed(tx, one.id, one.kind.zip(one.record_id));
    }
    Ok(ids)
}

/// Lets them through. One that still waits is looked at all the same.
pub(crate) async fn give(tx: Tx, Json(chosen): Json<Chosen>) -> Result<()> {
    tx.require_everywhere(LOOK_AFTER)?;
    let ids = locked(&tx, &chosen.files).await?;
    let sql = "UPDATE roka_files.look l SET given = true, since = $2, opened_at = $2, again_at = NULL, due = CASE WHEN f.held = 'checking' THEN l.due END FROM roka_files.file f WHERE f.id = l.file AND l.file = ANY ($1)";
    tx.execute(sql, &[&ids, &tx.now()]).await?;
    let sql = "UPDATE roka_files.file SET held = NULL, held_by = NULL WHERE id = ANY ($1)";
    tx.execute(sql, &[&ids]).await?;
    tx.note("why", chosen.why);
    Ok(())
}

/// Has them looked at again.
pub(crate) async fn check_again(tx: Tx, Json(asked): Json<Again>) -> Result<()> {
    tx.require_everywhere(LOOK_AFTER)?;
    if !tx.shared::<Files>()?.scans() {
        return Err(refuse(NOT_SET));
    }
    let ids = match &asked.files {
        Some(chosen) => changed(&tx, chosen, true).await?,
        None => {
            let sql = "SELECT f.id, true AS held, l.given, f.kind, f.record_id FROM roka_files.look l JOIN roka_files.file f ON f.id = l.file WHERE f.held = 'not_checked' AND f.emptied_at IS NULL AND NOT f.goes ORDER BY l.file FOR UPDATE";
            let all: Vec<Locked> = tx.all(sql, &[]).await?;
            let ids: Vec<_> = all.iter().map(|one| one.id).collect();
            tx.note("files", json!(ids.len()));
            for one in all {
                has_changed(&tx, one.id, one.kind.zip(one.record_id));
            }
            ids
        }
    };
    let sql = "UPDATE roka_files.look SET turn = $3, due = $2, until = NULL, tries = 0, since = $2, given = false, again_at = NULL WHERE file = ANY ($1)";
    tx.execute(sql, &[&ids, &tx.now(), &ASKED]).await?;
    let sql = "UPDATE roka_files.file SET held = 'checking', held_by = NULL WHERE id = ANY ($1)";
    tx.execute(sql, &[&ids]).await?;
    tx.note("why", asked.why);
    begin(&tx, true, true)
}

/// Takes away what is in them; what is known of them stays.
pub(crate) async fn take_away(visit: Visit, Json(chosen): Json<Chosen>) -> Result<()> {
    let ids = visit
        .transaction(|tx| {
            let (chosen, why) = (chosen.files.clone(), chosen.why.clone());
            async move {
                tx.require_everywhere(LOOK_AFTER)?;
                let ids = locked(&tx, &chosen).await?;
                goes(&tx, &ids).await?;
                tx.note("why", why);
                Ok(ids)
            }
        })
        .await?;
    let files: Arc<Files> = visit.context().shared()?;
    for id in ids {
        if let Err(error) = empty(visit.context(), &files, id).await {
            tracing::warn!(error = format!("{error:#}"), file = %id, "what is in it is left for later");
        }
    }
    Ok(())
}

async fn goes(tx: &Tx, ids: &[Uuid]) -> Result<()> {
    let sql = "UPDATE roka_files.look SET empties = true, due = NULL, again_at = NULL WHERE file = ANY ($1)";
    tx.execute(sql, &[&ids]).await?;
    let sql = "UPDATE roka_files.file SET emptied_at = $2, held = CASE WHEN held = 'checking' THEN 'not_checked' ELSE held END WHERE id = ANY ($1)";
    tx.execute(sql, &[&ids, &tx.now()]).await?;
    Ok(())
}

/// The content of one goes at once, as it had a virus when it was sent.
pub(crate) async fn at_once(cx: &Context, files: &Files, id: Id<File>) -> anyhow::Result<()> {
    let caller = Caller::system("files.check");
    cx.transaction(&caller, &quiet("files.check"), |tx| async move {
        goes(&tx, &[id.uuid()]).await
    })
    .await
    .map_err(roka_core::Error::into_anyhow)?;
    empty(cx, files, id.uuid()).await
}

/// Takes the bytes away of one whose row says that they go.
async fn empty(cx: &Context, files: &Files, id: Uuid) -> anyhow::Result<()> {
    let cold =
        "SELECT cold IS NOT NULL FROM roka_files.file WHERE id = $1 AND emptied_at IS NOT NULL";
    let row = cx.write.get().await?.query_opt(cold, &[&id]).await?;
    let Some(row) = row else { return Ok(()) };
    bytes_go(files, id, row.try_get(0)?, None).await?;
    let sql = "WITH l AS (UPDATE roka_files.look SET empties = false WHERE file = $1) UPDATE roka_files.file SET cold = NULL, small = NULL WHERE id = $1 AND emptied_at IS NOT NULL";
    cx.write.get().await?.execute(sql, &[&id]).await?;
    Ok(())
}

/// What is in files with a virus goes after some days; and what was to go before and could not.
pub(crate) async fn clean_up(due: &Due, files: &Files) -> Result<()> {
    let cx = due.context();
    let rows = {
        let sql = "SELECT l.file, l.since FROM roka_files.file f JOIN roka_files.look l ON l.file = f.id WHERE f.held = 'virus' AND f.emptied_at IS NULL";
        cx.write.get().await?.query(sql, &[]).await?
    };
    if !rows.is_empty() {
        let kept = due.read().await?.setting(&VIRUS_KEPT, None).await?;
        let before = cx.now() - SignedDuration::from_hours(24 * kept);
        let mut ids = Vec::new();
        for row in rows {
            if row.try_get::<_, Timestamp>(1)? <= before {
                ids.push(row.try_get::<_, Uuid>(0)?);
            }
        }
        if !ids.is_empty() {
            let ids = &ids;
            due.transaction(|tx| async move {
                let chosen: Vec<Id<File>> = ids.iter().map(|id| Id::new(*id)).collect();
                goes(&tx, &locked(&tx, &chosen).await?).await
            })
            .await?;
        }
    }
    let rows = {
        let sql = "SELECT file FROM roka_files.look WHERE empties";
        cx.write.get().await?.query(sql, &[]).await?
    };
    for row in rows {
        let id = row.try_get(0)?;
        if let Err(error) = empty(cx, files, id).await {
            tracing::error!(error = format!("{error:#}"), file = %id, "the content of a file does not go");
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema, Record)]
#[schema(name = "NotCheckedCount")]
pub(crate) struct NotChecked {
    /// As with a file: `too_large`.
    why: String,
    n: i64,
}

/// How it stands with checking files for viruses.
#[derive(Clone, Debug, Serialize, Schema)]
#[schema(name = "VirusCheckSeen")]
pub(crate) struct Stands {
    /// A ClamAV is set (APP_FILES_CLAMAV).
    is_set: bool,
    /// Why nothing it says counts: `away`, `no_signatures`, `limits_not_said`; none where it does.
    wrong: Option<String>,
    /// It has been so since then.
    since: Option<Timestamp>,
    /// `ClamAV 1.4.7`.
    version: Option<String>,
    /// The day of its signatures, where it says one.
    signatures: Option<Timestamp>,
    /// They are older than people want them (`files.virus_db_days`).
    signatures_old: bool,
    checking: i64,
    /// The one that has waited longest came then.
    oldest: Option<Timestamp>,
    virus: i64,
    not_checked: Vec<NotChecked>,
    /// So many that were there before are still to be looked at, and can be had until then.
    before: i64,
    /// No file larger than this can be looked at, though larger ones may be sent; none where all can.
    most: Option<i64>,
}

#[derive(Record)]
struct Counts {
    checking: i64,
    oldest: Option<Timestamp>,
    virus: i64,
}

impl Stands {
    async fn read(db: &Reader) -> Result<Self> {
        let files: Arc<Files> = db.shared()?;
        let is_set = files.scans();
        let sql = "SELECT count(*) FILTER (WHERE f.held = 'checking') AS checking, min(l.since) FILTER (WHERE f.held = 'checking') AS oldest, count(*) FILTER (WHERE f.held = 'virus') AS virus FROM roka_files.file f JOIN roka_files.look l ON l.file = f.id WHERE f.held IN ('checking', 'virus') AND f.emptied_at IS NULL AND NOT f.goes";
        let counts: Counts = db.one(sql, &[]).await?;
        let sql = "SELECT coalesce(held_by, '') AS why, count(*) AS n FROM roka_files.file WHERE held = 'not_checked' AND emptied_at IS NULL AND NOT goes GROUP BY 1 ORDER BY 1";
        let not_checked = db.all(sql, &[]).await?;
        let is: Scanner = db.one(SCANNER, &[]).await?;
        let mut before = 0;
        if is_set {
            let sql = "SELECT count(*) FROM roka_files.look WHERE turn = 3 AND due IS NOT NULL";
            before = db.scalar(sql, &[]).await?;
            if !is.old_done {
                let sql = "SELECT count(*) FROM roka_files.file f WHERE size IS NOT NULL AND NOT goes AND (NOT kept OR outside) AND held IS NULL AND NOT EXISTS (SELECT FROM roka_files.look l WHERE l.file = f.id)";
                before += db.scalar::<i64>(sql, &[]).await?;
            }
        }
        let signatures = is.signatures.filter(|_| is_set);
        let old = SignedDuration::from_hours(24 * db.setting(&SIGNATURES_OLD, None).await?);
        let too_large = is_set && files.largest as u64 > MOST;
        Ok(Self {
            is_set,
            wrong: is.wrong.filter(|_| is_set),
            since: is.since.filter(|_| is_set),
            version: is.version.filter(|_| is_set),
            signatures,
            signatures_old: signatures.is_some_and(|of| of <= db.now() - old),
            checking: counts.checking,
            oldest: counts.oldest,
            virus: counts.virus,
            not_checked,
            before,
            most: too_large.then_some(MOST.cast_signed()),
        })
    }
}

pub(crate) async fn stands(db: Reader) -> Result<Json<Stands>> {
    db.require_everywhere(LOOK_AFTER)?;
    watches_all(&db);
    Stands::read(&db).await.map(Json)
}

/// For the command `check`: it is asked now, and not only how it was.
pub(crate) async fn told(cx: &Context) -> Result<Vec<String>> {
    let files: Arc<Files> = cx.shared()?;
    let db = Reader::begin(
        cx,
        Caller::system("files.checks"),
        Action::new("files.checks"),
    )
    .await?;
    let it = Stands::read(&db).await?;
    let days = db.setting(&SIGNATURES_OLD, None).await?;
    drop(db);
    let mut said = Vec::new();
    let Some(clamd) = &files.clamd else {
        said.push("ok   files are not checked for viruses: APP_FILES_CLAMAV is not set".to_owned());
        let not: i64 = it.not_checked.iter().map(|one| one.n).sum();
        if it.checking + not + it.virus > 0 {
            said.push(format!(
                "ok   from when it was set: {} never checked and {not} that could not be, which are given out; {} with a virus, which are not",
                it.checking, it.virus
            ));
        }
        return Ok(said);
    };
    let at = clamd.called();
    match clamd.look().await {
        Err((unfit, error)) => said.push(match unfit {
            Unfit::Away => {
                format!("--   ClamAV, {at}: {error:#}: what is sent waits, and nobody has it")
            }
            Unfit::NoSignatures | Unfit::LimitsNotSaid => {
                format!(
                    "--   ClamAV, {at}: {}: what is sent waits, and nobody has it",
                    unfit.told()
                )
            }
        }),
        Ok(version) => {
            let is = version.program.unwrap_or_else(|| "it".to_owned());
            match version.signatures {
                None => said.push(format!("--   {is} answers: {at}. It does not say of which day its signatures are: does freshclam fetch them?")),
                Some(of) => {
                    let age = cx.now().duration_since(of).as_hours() / 24;
                    let line = format!("{is} answers: {at}, its signatures are {age} days old");
                    said.push(if age >= days {
                        format!("--   {line}: does freshclam fetch new ones?")
                    } else {
                        format!("ok   {line}")
                    });
                }
            }
        }
    }
    if it.checking > 0 {
        let since = it.oldest.unwrap_or(cx.now());
        let minutes = cx.now().duration_since(since).as_mins();
        let late = if minutes >= 10 { "--" } else { "ok" };
        said.push(format!(
            "{late}   {} files wait to be checked for viruses, one of them for {minutes} minutes",
            it.checking
        ));
    }
    if it.before > 0 {
        said.push(format!(
            "ok   {} files that were there before are still to be checked, and are given out meanwhile",
            it.before
        ));
    }
    if it.virus > 0 {
        said.push(format!(
            "ok   {} files have a virus, and nobody gets them",
            it.virus
        ));
    }
    for NotChecked { why, n } in &it.not_checked {
        said.push(format!("ok   {n} files cannot be checked: {why}"));
    }
    if let Some(most) = it.most {
        said.push(format!(
            "ok   files larger than {most} bytes cannot be checked, and APP_FILES_LARGEST lets larger ones be sent"
        ));
    }
    Ok(said)
}

/// Does once all that is asked of the ClamAV at this address, and says of each whether it went well: `ok`, or `--` and what to change. A
/// file as large as the largest one may send, `largest`, goes there too. An error: something did not go well.
pub async fn prove_clamav(
    at: &str,
    largest: usize,
    mut say: impl FnMut(&str),
) -> anyhow::Result<()> {
    let clamd = Clamd::open(at)?;
    let at = clamd.called();
    let version = match clamd.version().await {
        Ok(version) => version,
        Err(error) => {
            say(&format!("--   it answers: {at}: {error:#}"));
            anyhow::bail!("nothing else was tried");
        }
    };
    let program = version.program.as_deref().unwrap_or("it does not say what");
    say(&format!("ok   it answers: {at}, {program}"));
    let mut failed = 0;
    let mut step = |what: &str, wrong: Option<String>| match wrong {
        None => say(&format!("ok   {what}")),
        Some(wrong) => {
            failed += 1;
            say(&format!("--   {what}: {wrong}"));
        }
    };
    step(
        "it says of which day its signatures are",
        match version.signatures {
            Some(_) => None,
            None => Some("it has none of ClamAV's own: let freshclam fetch them".to_owned()),
        },
    );
    let looked = clamd.look().await;
    let unfit = looked.err();
    let is = |which: Unfit| {
        let of = unfit.as_ref().filter(|(unfit, _)| *unfit == which);
        of.map(|(_, error)| format!("{error:#}"))
    };
    if let Some(wrong) = is(Unfit::Away) {
        step("it looks at a file", Some(wrong));
    } else {
        step("it finds a virus", is(Unfit::NoSignatures));
        if unfit
            .as_ref()
            .is_none_or(|(unfit, _)| *unfit != Unfit::NoSignatures)
        {
            step("it says what it did not look at", is(Unfit::LimitsNotSaid));
        }
        let size = (largest as u64).min(MOST);
        let what = format!("it takes a file of {size} bytes, the largest that is sent there");
        step(&what, takes(&clamd, size).await);
    }
    ensure!(failed == 0, "{failed} did not go well");
    Ok(())
}

async fn takes(clamd: &Clamd, size: u64) -> Option<String> {
    const PIECE: usize = 1 << 20;
    let zeros = Bytes::from(vec![0; PIECE]);
    let all = stream::unfold(size, move |left| {
        let now = left.min(PIECE as u64);
        let some = zeros.slice(..usize::try_from(now).unwrap_or(PIECE));
        std::future::ready((now > 0).then(|| (Ok(some), left - now)))
    });
    match clamd.scan(Box::pin(all)).await {
        Ok(Said::Clean) => None,
        Ok(Said::TooLarge) => Some(
            "write no less for StreamMaxLength and MaxFileSize in clamd.conf, and four times as much for MaxScanSize"
                .to_owned(),
        ),
        Ok(Said::OverLimits) => {
            Some("write four times as much for MaxScanSize in clamd.conf".to_owned())
        }
        Ok(said) => Some(format!("it says {said:?} of nothing but zeros")),
        Err(No::Away(error) | No::Broke(error) | No::NotRead(error)) => Some(format!(
            "{error:#}: has it as much memory as that, beside its signatures?"
        )),
    }
}
