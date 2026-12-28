//! Files are looked at for viruses where whoever runs the system has a ClamAV for it (APP_FILES_CLAMAV): what people send, and what the
//! system fetched from outside. Until one has passed nobody has it; one with a virus nobody gets at all. Where there is no ClamAV nothing
//! of this is done, and nothing is asked of the database for it.

use std::{
    convert::Infallible,
    pin::pin,
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::TryStreamExt;
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, Action, Caller, Choice, Context, Due, Error, Event, Id, Outcome, Permission, Reader,
    Record, Refusal, Result, Schema, Scope, Setting, SettingGroup, Topic, Tx,
};
use roka_notices::{Notice, Notify as _};
use roka_permissions::who_holds;
use roka_tasks::{Enqueue as _, Job, Task, Twice, outcome};
use roka_web::Visit;
use roka_words::Text;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    File, Files,
    clamd::{Clamd, No, Said, Unfit},
};

pub const LOOK_AFTER: Permission = Permission::new(
    "files.look_after",
    "Look after files that did not pass the check for viruses",
);
const GROUP: SettingGroup = SettingGroup::new("virus_check", "Checking for viruses");
pub const GIVE_UNCHECKED: Setting<bool> = Setting::new(
    "files.give_unchecked",
    "Give out files that cannot be checked",
    || false,
)
.for_all()
.in_group(GROUP);
pub const VIRUS_KEPT: Setting<i64> = Setting::new(
    "files.virus_kept_days",
    "Days until the content of a file with a virus is removed",
    || 30,
)
.least(1)
.most(365)
.for_all()
.in_group(GROUP);
pub const SIGNATURES_OLD: Setting<i64> = Setting::new(
    "files.virus_db_days",
    "Days without new virus signatures until people are told",
    || 7,
)
.least(1)
.most(365)
.for_all()
.in_group(GROUP);

pub(crate) const FOUND: &str = "roka.files.virus_found";
const FOUND_LATE: &str = "roka.files.virus_found_late";
pub(crate) const WRONG: &str = "roka.files.scanner_wrong";
const OLD_SIGNATURES: &str = "roka.files.signatures_old";

/// What anything changes of that is not had, or waits.
const ALL: &str = "roka.files.held";
const ONE: &str = "roka.file";

/// As large as this, or larger, and it is looked at alone: a scanner takes as much memory for an archive as that is large.
const LARGE: i64 = 15 << 20;
const SMALL_AT_ONCE: u8 = 3;
/// How long whoever sends one waits for what comes of it: three seconds.
const WAITS: [u64; 7] = [60, 120, 240, 480, 700, 700, 700];
/// Who has gone meanwhile hears of it as anybody does.
const WAITS_NO_LONGER: SignedDuration = SignedDuration::from_secs(10);
const ANEW: SignedDuration = SignedDuration::from_mins(10);
/// It is wrong for so long before people are told.
const TOLD_AFTER: SignedDuration = SignedDuration::from_mins(10);
const NOT_SET: SignedDuration = SignedDuration::from_hours(1);
const AT_LEAST_EVERY: Duration = Duration::from_secs(30);
const LEASE: SignedDuration = SignedDuration::from_mins(3);
const AGAIN: [SignedDuration; 2] = [SignedDuration::from_mins(1), SignedDuration::from_mins(5)];
/// New viruses are known some days later: one that passed is looked at again so many days after it came.
const ONCE_MORE: [i64; 3] = [1, 7, 30];
const IN_A_TURN: i64 = 3000;

const NEW: i16 = 0;
pub(crate) const ASKED: i16 = 1;
const MORE: i16 = 2;
const OLD: i16 = 3;

fn days(n: i64) -> SignedDuration {
    SignedDuration::from_hours(24 * n)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Choice)]
pub enum HeldAs {
    /// It waits, or is being looked at.
    Checking,
    Virus,
    /// It cannot be looked at.
    NotChecked,
}

/// Why nobody has a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Schema)]
#[schema(name = "FileHeld")]
pub struct Held {
    pub is: HeldAs,
    /// What the virus is called; or why it cannot be looked at: `too_large`, `over_limits`, `encrypted`, `unreadable`, `scanner_broke`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// Its content was removed then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gone_at: Option<Timestamp>,
}

impl Held {
    pub(crate) fn checking() -> Self {
        Self {
            is: HeldAs::Checking,
            what: None,
            gone_at: None,
        }
    }
    pub(crate) fn refusal(&self) -> Refusal {
        match self.is {
            HeldAs::Checking => {
                Refusal::new(409, "file_not_checked_yet").again_in(crate::TRY_AGAIN)
            }
            HeldAs::Virus => Refusal::new(409, "file_has_virus"),
            HeldAs::NotChecked => Refusal::new(409, "file_not_checked"),
        }
    }
}

/// As its row says it; whether it is so now, [`Files::held`] says.
pub(crate) struct AsKept {
    pub is: Option<HeldAs>,
    pub what: Option<String>,
    pub gone_at: Option<Timestamp>,
}

impl Files {
    /// The ClamAV files are looked at by (APP_FILES_CLAMAV): `tcp://clamav:3310` or `unix:/run/clamav/clamd.sock`.
    pub fn set_clamd(&mut self, at: &str) -> anyhow::Result<()> {
        self.clamd = Some(Clamd::open(at)?);
        Ok(())
    }
    /// Whether files are looked at for viruses.
    pub fn scans(&self) -> bool {
        self.clamd.is_some()
    }

    pub(crate) async fn held(&self, db: &Reader, kept: AsKept) -> Result<Option<Held>> {
        let AsKept { is, what, gone_at } = kept;
        let Some(is) = is else { return Ok(None) };
        let stays = gone_at.is_some()
            || match is {
                HeldAs::Virus => true,
                HeldAs::Checking => self.scans(),
                HeldAs::NotChecked => self.scans() && !db.setting(&GIVE_UNCHECKED, None).await?,
            };
        Ok(stays.then_some(Held { is, what, gone_at }))
    }
}

/// Written down by itself, or not worth a line in the audit.
pub(crate) fn quiet(name: &'static str) -> Action {
    Action {
        audited: false,
        ..Action::new(name)
    }
}

fn system() -> Caller {
    Caller::system(Check::NAME)
}

/// Whoever looks at one of these gets it anew.
fn topics(id: Uuid, on: Option<(String, Uuid)>) -> Vec<Topic> {
    let mut all = vec![Topic::new(ALL), Topic::of(ONE, id)];
    all.extend(on.map(|(kind, record)| Topic::of(&kind, record)));
    all
}
pub(crate) fn has_changed(tx: &Tx, id: Uuid, on: Option<(String, Uuid)>) {
    let known = on.filter(|(kind, _)| tx.context().kinds.get(kind).is_some());
    for topic in topics(id, known) {
        tx.changed(topic);
    }
}
pub(crate) fn watches_all(db: &Reader) {
    db.watch(Topic::new(ALL));
}
pub(crate) fn watches(db: &Reader, id: Id<File>) {
    db.watch(Topic::of(ONE, id.uuid()));
}

/// Looks at one after the other until none is due. So many of these are there by their keys, over all instances: no more files are
/// looked at at once.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Check {
    large: bool,
    nth: u8,
}

impl Check {
    fn of(id: Uuid, size: i64) -> Self {
        let large = size >= LARGE;
        let nth = id.as_bytes()[15] % SMALL_AT_ONCE;
        Self {
            large,
            nth: if large { 0 } else { nth },
        }
    }
    fn all(large: bool) -> impl Iterator<Item = Self> {
        (0..if large { 1 } else { SMALL_AT_ONCE }).map(move |nth| Self { large, nth })
    }
}

impl Task for Check {
    const NAME: &'static str = "files.check";
    const WITHIN: Duration = Duration::from_mins(3);
    /// The round has it done again.
    const AGAIN: &'static [Duration] = &[Duration::from_mins(1)];
    const WAITS: bool = false;

    fn key(&self) -> Option<String> {
        let size = if self.large { "large" } else { "small" };
        Some(format!("{size} {}", self.nth))
    }

    async fn run(self, job: Job) -> Result<()> {
        let files: Arc<Files> = job.shared()?;
        let Some(clamd) = &files.clamd else {
            return Ok(());
        };
        let mut looks = Looks {
            job: &job,
            files: &files,
            clamd,
            told: Instant::now(),
            done: 0,
        };
        if !fits(job.context(), clamd).await? {
            return Ok(());
        }
        while let Some(one) = next(job.context(), self.large).await? {
            let went = looks.at(&one).await;
            if went.is_err() {
                release(job.context(), one.id, SignedDuration::ZERO).await?;
            }
            if !went? {
                break;
            }
        }
        Ok(())
    }
}

#[derive(Record)]
struct One {
    id: Uuid,
    is_cold: bool,
    tries: i16,
    came: Timestamp,
}

/// The next that is due, for this one alone for a while.
async fn next(cx: &Context, large: bool) -> Result<Option<One>> {
    let now = cx.now();
    let sql = "UPDATE roka_files.look l SET until = $3 FROM (
        SELECT file FROM roka_files.look WHERE large = $1 AND due <= $2 AND (until IS NULL OR until <= $2)
        ORDER BY turn, due, file DESC LIMIT 1 FOR UPDATE SKIP LOCKED) n
      JOIN roka_files.file f ON f.id = n.file
      WHERE l.file = n.file RETURNING f.id, coalesce(f.cold IN ('comes', 'there'), false) AS is_cold, l.tries, l.came";
    let db = cx.write.get().await?;
    let row = db.query_opt(sql, &[&large, &now, &(now + LEASE)]).await?;
    Ok(row.as_ref().map(One::read).transpose()?)
}

/// It is looked at after a while, and that it was not now does not count.
async fn release(cx: &Context, id: Uuid, after: SignedDuration) -> Result<()> {
    let sql = "UPDATE roka_files.look SET until = NULL, due = greatest(due, $2) WHERE file = $1 AND due IS NOT NULL";
    let db = cx.write.get().await?;
    db.execute(sql, &[&id, &(cx.now() + after)]).await?;
    Ok(())
}

struct Looks<'a> {
    job: &'a Job,
    files: &'a Files,
    clamd: &'a Clamd,
    told: Instant,
    done: i64,
}

impl Looks<'_> {
    /// That it is still at it.
    async fn still(&mut self, id: Uuid) -> Result<()> {
        self.job.step(self.done, self.done, &()).await?;
        self.told = Instant::now();
        let cx = self.job.context();
        let sql = "UPDATE roka_files.look SET until = $2 WHERE file = $1 AND due IS NOT NULL";
        let db = cx.write.get().await?;
        db.execute(sql, &[&id, &(cx.now() + LEASE)]).await?;
        Ok(())
    }

    /// Looks at one. Whether to go on with the next.
    async fn at(&mut self, one: &One) -> Result<bool> {
        if self.told.elapsed() >= AT_LEAST_EVERY {
            self.still(one.id).await?;
        }
        let (cx, clamd) = (self.job.context(), self.clamd);
        let name = one.id.to_string();
        let said = match self.files.coming(&name, one.is_cold, None).await {
            Ok(coming) => {
                let mut scan = pin!(clamd.scan(coming.map_err(anyhow::Error::from)));
                loop {
                    tokio::select! {
                        said = &mut scan => break said,
                        () = tokio::time::sleep(AT_LEAST_EVERY) => self.still(one.id).await?,
                    }
                }
            }
            // The place it is in is away: that is not its fault.
            Err(error) if error.refusal().is_some() => {
                release(cx, one.id, AGAIN[0]).await?;
                return Ok(false);
            }
            Err(error) => Err(No::NotRead(error.into_anyhow())),
        };
        let why = match said {
            Ok(Said::Clean) => {
                passed(cx, one).await?;
                None
            }
            Ok(Said::Virus(name)) => {
                found(cx, one.id, &name).await?;
                None
            }
            Ok(Said::TooLarge) => Some("too_large"),
            Ok(Said::OverLimits) => Some("over_limits"),
            Ok(Said::Encrypted) => Some("encrypted"),
            Err(No::NotRead(error)) => {
                tracing::error!(error = format!("{error:#}"), file = %one.id, "a file is not read to its end, and not looked at for viruses");
                self.broke(one, "unreadable").await?
            }
            Err(No::Away(error) | No::Broke(error)) => {
                tracing::warn!(error = format!("{error:#}"), file = %one.id, "ClamAV did not say whether there is a virus in a file");
                if !look_anew(cx, clamd).await? {
                    release(cx, one.id, AGAIN[0]).await?;
                    return Ok(false);
                }
                self.broke(one, "scanner_broke").await?
            }
        };
        if let Some(why) = why {
            not_checked(cx, one, why).await?;
        }
        self.done += 1;
        Ok(true)
    }

    /// It is tried again a little later; once too often, this is why it cannot be looked at.
    async fn broke(&self, one: &One, why: &'static str) -> Result<Option<&'static str>> {
        let Some(after) = AGAIN.get(usize::try_from(one.tries).unwrap_or_default()) else {
            return Ok(Some(why));
        };
        let cx = self.job.context();
        let sql = "UPDATE roka_files.look SET until = NULL, tries = tries + 1, due = $2 WHERE file = $1 AND due IS NOT NULL";
        let db = cx.write.get().await?;
        db.execute(sql, &[&one.id, &(cx.now() + *after)]).await?;
        Ok(None)
    }
}

fn once_more(one: &One, now: Timestamp) -> Option<Timestamp> {
    let mut all = ONCE_MORE.iter().map(|n| one.came + days(*n));
    all.find(|at| *at > now)
}

async fn passed(cx: &Context, one: &One) -> Result<()> {
    let now = cx.now();
    let sql = "WITH l AS (UPDATE roka_files.look SET due = NULL, until = NULL, tries = 0, given = false, passed_at = $2, signatures = (SELECT signatures FROM roka_files.scanner), again_at = $3, opened_at = coalesce(opened_at, $2) WHERE file = $1 RETURNING file)
      UPDATE roka_files.file f SET held = NULL, held_by = NULL FROM l WHERE f.id = l.file AND f.held IS NOT NULL AND f.emptied_at IS NULL RETURNING f.kind, f.record_id";
    let db = cx.write.get().await?;
    let row = db
        .query_opt(sql, &[&one.id, &now, &once_more(one, now)])
        .await?;
    tells(cx, one.id, row.as_ref())
}

/// One a person let through stays with who has it, and so does one that passed before.
async fn not_checked(cx: &Context, one: &One, why: &str) -> Result<()> {
    let now = cx.now();
    let sql = "WITH l AS (UPDATE roka_files.look SET due = NULL, until = NULL, tries = 0, since = CASE WHEN given OR turn = 2 THEN since ELSE $2 END, again_at = CASE WHEN turn = 2 THEN $3::timestamptz END WHERE file = $1 RETURNING file, given OR turn = 2 AS stays)
      UPDATE roka_files.file f SET held = 'not_checked', held_by = $4 FROM l WHERE f.id = l.file AND NOT l.stays AND f.emptied_at IS NULL RETURNING f.kind, f.record_id";
    let db = cx.write.get().await?;
    let row = db
        .query_opt(sql, &[&one.id, &now, &once_more(one, now), &why])
        .await?;
    tells(cx, one.id, row.as_ref())
}

fn tells(cx: &Context, id: Uuid, row: Option<&tokio_postgres::Row>) -> Result<()> {
    if let Some(row) = row {
        let (kind, record): (Option<String>, Option<Uuid>) = (row.try_get(0)?, row.try_get(1)?);
        cx.events.tell(topics(id, kind.zip(record)));
    }
    Ok(())
}

#[derive(Record)]
struct Has {
    name: String,
    sent_by: Id<Account>,
    kind: Option<String>,
    record_id: Option<Uuid>,
    opened_at: Option<Timestamp>,
    watched: bool,
}

/// Nobody has it any more. The record it is on says so in its history, and people are told.
async fn found(cx: &Context, id: Uuid, virus: &str) -> Result<()> {
    let caller = system();
    let work = |tx: Tx| async move {
        let now = tx.now();
        let sql = "SELECT f.name, f.sent_by, f.kind, f.record_id, l.opened_at, coalesce(l.watched > $2, false) AS watched FROM roka_files.look l JOIN roka_files.file f ON f.id = l.file WHERE l.file = $1 AND NOT f.goes AND f.emptied_at IS NULL FOR UPDATE";
        let Some(it) = tx.maybe::<Has>(sql, &[&id, &now]).await? else {
            return Ok(());
        };
        let sql = "UPDATE roka_files.look SET due = NULL, until = NULL, tries = 0, since = $2, opened_at = NULL, again_at = NULL, given = false WHERE file = $1";
        tx.execute(sql, &[&id, &now]).await?;
        let sql = "UPDATE roka_files.file SET held = 'virus', held_by = $2 WHERE id = $1";
        tx.execute(sql, &[&id, &virus]).await?;
        let on = it.kind.zip(it.record_id);
        has_changed(&tx, id, on.clone());
        // Of one that is stopped as it is sent, the request says who sent it and what it was.
        if !it.watched {
            let known =
                on.and_then(|(kind, record)| Some((tx.context().kinds.get(&kind)?.name, record)));
            let event = Event {
                op: known.map(|_| "update"),
                record: Some(known.unwrap_or(("file", id))),
                detail: Some(json!({"file": id, "virus": virus})),
                ..Event::new("files.virus_found", Outcome::Done)
            };
            let caller = tx.caller().clone();
            let proves = tx.proves().await?;
            tx.with_commit(|last| event.write(last, &caller, now, &proves));
        }
        let first = "INSERT INTO roka_files.virus_told AS t (account_id, at) VALUES ($1, $2) ON CONFLICT (account_id) DO UPDATE SET at = excluded.at WHERE t.at <= $3";
        let hour = now - SignedDuration::from_hours(1);
        if tx.execute(first, &[&it.sent_by, &now, &hour]).await? == 0 {
            return Ok(());
        }
        let mut to = who_holds(&tx, LOOK_AFTER, Scope::Everything).await?;
        if !it.watched {
            to.push(it.sent_by);
        }
        let said = match it.opened_at {
            None => Text::words(FOUND, json!({"file": it.name, "virus": virus})),
            Some(from) => Text::words(
                FOUND_LATE,
                json!({"file": it.name, "virus": virus, "from": Text::moment(from), "to": Text::moment(now)}),
            ),
        };
        tx.notify_all(&to, Notice::new(FOUND, said))
    };
    cx.transaction(&caller, &quiet("files.virus_found"), work)
        .await
}

/// One that is whole now is to be looked at, in the transaction that says so. Whether it is worth waiting for.
pub(crate) async fn is_whole(tx: &Tx, id: Uuid, size: i64, watched: bool) -> Result<bool> {
    let fits = "SELECT wrong IS NULL FROM roka_files.scanner";
    let fits: bool = tx.scalar(fits, &[]).await?;
    let sql = "WITH l AS (INSERT INTO roka_files.look (file, turn, large, due, came, since, watched) VALUES ($1, $2, $3, $4, $4, $4, $5))
      UPDATE roka_files.file SET held = 'checking' WHERE id = $1";
    let large = size >= LARGE;
    let watched = (watched && fits).then(|| tx.now() + WAITS_NO_LONGER);
    tx.execute(sql, &[&id, &NEW, &large, &tx.now(), &watched])
        .await?;
    if fits {
        tx.enqueue(Check::of(id, size))?;
    }
    Ok(fits)
}

pub(crate) fn has_virus(called: String) -> Error {
    let no = Refusal::new(422, "file_has_virus");
    Refusal {
        reason: called,
        ..no
    }
    .into()
}

/// What comes of it, after a little while where that is worth it. One with a virus is refused, and that he sent it is written down.
pub(crate) async fn comes_of(
    visit: &Visit,
    files: &Files,
    file: &mut File,
    is_worth: bool,
) -> Result<()> {
    if !is_worth {
        file.held = Some(Held::checking());
        return Ok(());
    }
    let (cx, id) = (visit.context(), file.id);
    let still = "SELECT coalesce(held = 'checking', false) FROM roka_files.file WHERE id = $1";
    for ms in WAITS {
        visit
            .aside(tokio::time::sleep(Duration::from_millis(ms)))
            .await;
        let db = cx.write.get().await?;
        let row = db.query_opt(still, &[&id]).await?;
        let waits: Option<bool> = row.map(|row| row.try_get(0)).transpose()?;
        if waits != Some(true) {
            break;
        }
    }
    let now = {
        let db = cx.write.get().await?;
        // Whoever finds something from here on tells him.
        let sql = "UPDATE roka_files.look SET watched = NULL WHERE file = $1";
        db.execute(sql, &[&id]).await?;
        let sql = "SELECT held AS is, held_by AS what FROM roka_files.file WHERE id = $1";
        db.query_opt(sql, &[&id]).await?
    };
    let Some(row) = now else {
        return Err(Refusal::not_found().into());
    };
    let kept = AsKept {
        is: row.try_get(0)?,
        what: row.try_get(1)?,
        gone_at: None,
    };
    if kept.is == Some(HeldAs::Virus) {
        let virus = kept.what.unwrap_or_default();
        let event = Event {
            codes: vec!["file_has_virus".to_owned()],
            record: Some(("file", id.uuid())),
            detail: Some(json!({"name": file.name, "virus": virus})),
            ..Event::new("files.send", Outcome::Refused)
        };
        cx.recorded(visit.caller(), event).await?;
        return Err(has_virus(virus));
    }
    if kept.is.is_some() {
        file.held = files.held(&visit.reader().await?, kept).await?;
    }
    Ok(())
}

/// How the scanner was when it was last looked at.
#[derive(Clone, Debug, Record)]
pub(crate) struct Scanner {
    pub looked_at: Option<Timestamp>,
    pub wrong: Option<String>,
    pub since: Option<Timestamp>,
    pub told_at: Option<Timestamp>,
    pub version: Option<String>,
    pub signatures: Option<Timestamp>,
    pub signatures_told: Option<Timestamp>,
    pub old_from: Option<Uuid>,
    pub old_cold: bool,
    pub old_done: bool,
}

pub(crate) const SCANNER: &str = "SELECT looked_at, wrong, since, told_at, version, signatures, signatures_told, old_from, old_cold, old_done FROM roka_files.scanner";

async fn scanner(cx: &Context) -> Result<Scanner> {
    let db = cx.write.get().await?;
    Ok(Scanner::read(&db.query_one(SCANNER, &[]).await?)?)
}

fn is_known(is: &Scanner, now: Timestamp, for_long: SignedDuration) -> bool {
    is.looked_at.is_some_and(|at| now - for_long < at)
}

/// Whether what it says counts, as it was looked at not long ago or is now.
async fn fits(cx: &Context, clamd: &Clamd) -> Result<bool> {
    let is = scanner(cx).await?;
    if is_known(&is, cx.now(), ANEW + SignedDuration::from_mins(2)) {
        return Ok(is.wrong.is_none());
    }
    look_anew(cx, clamd).await
}

async fn look_anew(cx: &Context, clamd: &Clamd) -> Result<bool> {
    let looked = clamd.look().await;
    let (fits, now) = (looked.is_ok(), cx.now());
    let was = {
        let db = cx.write.get().await?;
        // Where nobody looked for a while it was not set: there may be files that were never put in.
        let rest = "old_from = CASE WHEN looked_at > $2 THEN old_from END, old_cold = old_cold AND looked_at > $2, old_done = old_done AND looked_at > $2 RETURNING old.wrong";
        let not_set = now - NOT_SET;
        match looked {
            Ok(version) => {
                let sql = format!("UPDATE roka_files.scanner SET looked_at = $1, wrong = NULL, since = NULL, told_at = NULL, version = $3, signatures = $4, {rest}");
                db.query_one(&sql, &[&now, &not_set, &version.program, &version.signatures])
                    .await?
            }
            Err((unfit, error)) => {
                let (error, at) = (format!("{error:#}"), clamd.called());
                tracing::error!(error, at, "no file is looked at for viruses: ClamAV is not fit for it");
                let sql = format!("UPDATE roka_files.scanner SET looked_at = $1, wrong = $3, since = coalesce(since, $1), {rest}");
                db.query_one(&sql, &[&now, &not_set, &unfit.as_str()]).await?
            }
        }
        .try_get::<_, Option<String>>(0)?
    };
    if was.is_none() != fits {
        cx.events.tell([Topic::new(ALL)]);
    }
    Ok(fits)
}

/// Each minute: whether the scanner is as it should be, and what there is to look at.
pub(crate) async fn checks(due: Due) -> Result<()> {
    let cx = due.context();
    let files: Arc<Files> = cx.shared()?;
    let Some(clamd) = &files.clamd else {
        return Ok(());
    };
    let was = scanner(cx).await?;
    if was.wrong.is_some() || !is_known(&was, cx.now(), ANEW) {
        look_anew(cx, clamd).await?;
    }
    let is = scanner(cx).await?;
    tell_people(&due, &is).await?;
    if is.wrong.is_some() {
        return Ok(());
    }
    looked_at_again(cx, &is).await?;
    if !is.old_done {
        were_there_before(cx, &is).await?;
    }
    post(cx).await
}

/// Tells people once that nothing is looked at, or by what is old.
async fn tell_people(due: &Due, is: &Scanner) -> Result<()> {
    let now = due.context().now();
    let long = |since: Timestamp| since <= now - TOLD_AFTER;
    let (says, notice) = match (&is.wrong, is.signatures) {
        (Some(wrong), _) if is.told_at.is_none() && is.since.is_some_and(long) => {
            let key = match Unfit::of(wrong) {
                Unfit::Away => WRONG,
                Unfit::NoSignatures => "roka.files.scanner_no_signatures",
                Unfit::LimitsNotSaid => "roka.files.scanner_limits_not_said",
            };
            let says = "UPDATE roka_files.scanner SET told_at = $1 WHERE told_at IS NULL AND $2::timestamptz IS NULL";
            (says, Text::words(key, json!({})))
        }
        (None, Some(of)) if is.signatures_told != Some(of) => {
            let most = due.read().await?.setting(&SIGNATURES_OLD, None).await?;
            if of > now - days(most) {
                return Ok(());
            }
            let old = now.duration_since(of).as_hours() / 24;
            let says = "UPDATE roka_files.scanner SET signatures_told = $2 WHERE $1::timestamptz IS NOT NULL AND signatures_told IS DISTINCT FROM $2";
            (says, Text::words(OLD_SIGNATURES, json!({"n": old})))
        }
        _ => return Ok(()),
    };
    let of = is.signatures.filter(|_| is.wrong.is_none());
    due.transaction(async |tx: Tx| {
        if tx.execute(says, &[&now, &of]).await? == 0 {
            return Ok(());
        }
        let to = who_holds(&tx, LOOK_AFTER, Scope::Everything).await?;
        tx.notify_all(&to, Notice::new(WRONG, notice.clone()))
    })
    .await
}

/// Those that passed some days ago, where the signatures are newer now.
async fn looked_at_again(cx: &Context, is: &Scanner) -> Result<()> {
    let sql = "UPDATE roka_files.look l SET
        due = CASE WHEN n.newer THEN $1::timestamptz END, turn = CASE WHEN n.newer THEN $2 ELSE l.turn END, again_at = CASE WHEN NOT n.newer THEN $4::timestamptz END
      FROM (SELECT file, coalesce($3::timestamptz > signatures, true) AS newer FROM roka_files.look WHERE again_at <= $1 AND due IS NULL ORDER BY again_at LIMIT $5 FOR UPDATE SKIP LOCKED) n
      WHERE l.file = n.file";
    let now = cx.now();
    let db = cx.write.get().await?;
    let with: [&(dyn tokio_postgres::types::ToSql + Sync); 5] =
        [&now, &MORE, &is.signatures, &(now + days(1)), &IN_A_TURN];
    db.execute(sql, &with).await?;
    Ok(())
}

/// What was there before anything was looked at is put in behind all else, the newest first and what is in the second place last.
async fn were_there_before(cx: &Context, is: &Scanner) -> Result<()> {
    let sql = "WITH batch AS (SELECT * FROM roka_files.file WHERE $1::uuid IS NULL OR id < $1 ORDER BY id DESC LIMIT $2),
      put AS (INSERT INTO roka_files.look (file, turn, large, due, came, since, opened_at)
        SELECT id, $3, size >= $4, $5, sent_at, sent_at, sent_at FROM batch
        WHERE size IS NOT NULL AND NOT goes AND (NOT kept OR outside) AND held IS NULL AND sent_at > '-infinity' AND coalesce(cold IN ('comes', 'there'), false) = $6
        ON CONFLICT (file) DO NOTHING)
      UPDATE roka_files.scanner SET
        old_from = CASE WHEN n.n = $2 THEN n.last END, old_cold = $6 OR n.n < $2, old_done = $6 AND n.n < $2
      FROM (SELECT count(*) AS n, (SELECT id FROM batch ORDER BY id LIMIT 1) AS last FROM batch) n";
    let db = cx.write.get().await?;
    let with: [&(dyn tokio_postgres::types::ToSql + Sync); 6] = [
        &is.old_from,
        &IN_A_TURN,
        &OLD,
        &LARGE,
        &cx.now(),
        &is.old_cold,
    ];
    db.execute(sql, &with).await?;
    Ok(())
}

/// Has them looked at that are due.
async fn post(cx: &Context) -> Result<()> {
    let sql = "SELECT EXISTS (SELECT FROM roka_files.look WHERE large AND due <= $1 AND (until IS NULL OR until <= $1)), EXISTS (SELECT FROM roka_files.look WHERE NOT large AND due <= $1 AND (until IS NULL OR until <= $1))";
    let row = {
        let db = cx.write.get().await?;
        db.query_one(sql, &[&cx.now()]).await?
    };
    let (large, small): (bool, bool) = (row.try_get(0)?, row.try_get(1)?);
    if large || small {
        cx.transaction(&system(), &quiet("files.checks"), |tx| async move {
            begin(&tx, large, small)
        })
        .await?;
    }
    Ok(())
}

pub(crate) fn begin(tx: &Tx, large: bool, small: bool) -> Result<()> {
    let larges = Check::all(true).filter(|_| large);
    let smalls = Check::all(false).filter(|_| small);
    larges.chain(smalls).try_for_each(|one| tx.enqueue(one))
}

/// What a task gets where it reads one that is still looked at: it is put off, and that is no try.
pub(crate) fn not_yet() -> Error {
    let shut = Err(roka_tasks::Failed::Shut);
    let Err(error) = outcome::<Infallible>("clamav", Twice::Harmless, shut);
    error
}
