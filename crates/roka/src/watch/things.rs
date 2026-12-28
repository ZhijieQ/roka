//! What of itself a system watches, whatever it is made for.

use std::{os::unix::fs::MetadataExt as _, path::Path, sync::Arc, time::Duration};

use jiff::{SignedDuration, Timestamp};
use roka_core::{AtWork, Reader, Record, Result};
use roka_tasks::{Lane, Queue};
use roka_web::{Found, Lookout, Said, Trouble};
use roka_words::Text;
use serde_json::{Value, json};

use super::{
    CONNECTIONS, DISK_DAYS, DISK_LEFT, ENDS, ERRORS_LEAST, ERRORS_SHARE, REPLICA, TRANSACTION,
    WAITS, Watching, sign,
};
use crate::{
    Environment, Settings,
    machines::{Machine, nobody_takes, orders_of, runs},
    rounds::Rounds,
};

/// What comes and goes by itself is told only once it stays so.
const A_WHILE: Duration = Duration::from_mins(5);
const GB: f64 = 1e9;

pub(super) fn all() -> Vec<Lookout> {
    vec![
        Lookout::new("roka.watch.disk", &["roka.watch.disk.low"], disk),
        Lookout::new("roka.watch.fills", &["roka.watch.fills.soon"], fills),
        Lookout::new(
            "roka.watch.database",
            &[
                "roka.watch.database.connections",
                "roka.watch.database.transaction",
            ],
            database,
        ),
        Lookout::new(
            "roka.watch.replica",
            &["roka.watch.replica.behind", "roka.watch.replica.away"],
            replica,
        ),
        Lookout::new("roka.watch.waits", &["roka.watch.waits.long"], waits),
        Lookout::new(
            "roka.watch.machines",
            &["roka.watch.machines.nobody"],
            machines,
        ),
        Lookout::new(
            "roka.watch.programs",
            &[
                "roka.watch.programs.failing",
                "roka.watch.programs.memory",
                "roka.watch.programs.nobody",
            ],
            programs,
        ),
        Lookout::new("roka.watch.stopped", &["roka.watch.stopped.some"], stopped),
        Lookout::new("roka.watch.rounds", &["roka.watch.rounds.failing"], rounds),
        Lookout::new("roka.watch.mail", &["roka.watch.mail.stuck"], mail),
        #[cfg(feature = "hooks")]
        Lookout::new(
            "roka.watch.hooks",
            &[
                "roka.watch.hooks.failing",
                "roka.watch.hooks.stopped",
                "roka.watch.hooks.stuck",
            ],
            hooks,
        ),
        #[cfg(feature = "streams")]
        Lookout::new("roka.watch.streams", &["roka.watch.streams.late"], streams),
        #[cfg(feature = "sources")]
        Lookout::new(
            "roka.watch.sources",
            &["roka.watch.sources.away", "roka.watch.sources.unfit"],
            sources,
        ),
        Lookout::new(
            "roka.watch.cold",
            &["roka.watch.cold.away", "roka.watch.cold.wrong"],
            crate::old::second_place,
        ),
        Lookout::new(
            "roka.watch.certificate",
            &["roka.watch.certificate.ends", "roka.watch.certificate.over"],
            certificate,
        )
        .every(Duration::from_hours(1)),
        Lookout::new(
            "roka.watch.credentials",
            &["roka.watch.credentials.end"],
            credentials,
        ),
        Lookout::new("roka.watch.errors", &["roka.watch.errors.many"], errors),
        Lookout::new("roka.watch.sign", &["roka.watch.sign.lost"], sign::look),
    ]
}

fn within(key: &'static str) -> Value {
    Text::within(&Text::words(key, json!({})))
}

/// How much room there is.
struct Room {
    /// The disk, whichever folders are on it.
    disk: String,
    whole: i64,
    left: i64,
    /// What of the system is on it.
    holds: &'static str,
}

impl Room {
    fn percent(&self) -> i64 {
        percent(self.left, self.whole)
    }
    fn says(&self) -> Value {
        json!({
            "holds": within(self.holds),
            "percent": self.percent(),
            "left": format!("{:.1}", self.left as f64 / GB),
        })
    }
}

fn percent(of: i64, whole: i64) -> i64 {
    let share = i128::from(of) * 100 / i128::from(whole.max(1));
    i64::try_from(share).unwrap_or(i64::MAX)
}

fn room_on(path: &Path, holds: &'static str) -> Result<Room> {
    let seen = |error: std::io::Error| anyhow::anyhow!("the disk is not seen: {error}");
    let disk = std::fs::metadata(path).map_err(seen)?.dev();
    let has = rustix::fs::statvfs(path).map_err(|error| seen(error.into()))?;
    let used = has.f_blocks.saturating_sub(has.f_bfree);
    let bytes =
        |blocks: u64| i64::try_from(blocks.saturating_mul(has.f_frsize)).unwrap_or(i64::MAX);
    Ok(Room {
        disk: disk.to_string(),
        whole: bytes(used.saturating_add(has.f_bavail)),
        left: bytes(has.f_bavail),
        holds,
    })
}

/// Each disk once: the database and the files may be on one. And how large the database may become, where that is said.
async fn rooms(db: &Reader) -> Result<Vec<Room>> {
    let settings: Arc<Settings> = db.shared()?;
    let mut all: Vec<Room> = Vec::new();
    if let Some(path) = settings.database_disk.as_deref() {
        all.push(room_on(path, "roka.watch.disk.of_database")?);
    }
    #[cfg(feature = "files")]
    if let roka_files::Place::Folder(path) = db.shared::<roka_files::Files>()?.place() {
        let room = room_on(path, "roka.watch.disk.of_files")?;
        if !all.iter().any(|it| it.disk == room.disk) {
            all.push(room);
        }
    }
    if let Some(most) = db.setting(&crate::DATABASE_MOST, None).await? {
        let sql = "SELECT pg_database_size(current_database())";
        let has: i64 = db.scalar(sql, &[]).await?;
        let whole = most.saturating_mul(1_000_000_000);
        all.push(Room {
            disk: "database_most".to_owned(),
            whole,
            left: (whole - has).max(0),
            holds: "roka.watch.disk.of_most",
        });
    }
    Ok(all)
}

const HOUR: SignedDuration = SignedDuration::from_hours(1);
const DAY: SignedDuration = SignedDuration::from_hours(24);

async fn disk(at: AtWork) -> Result<Found> {
    let (all, least, now) = {
        let db = at.read().await?;
        (
            rooms(&db).await?,
            db.setting(&DISK_LEFT, None).await?,
            db.now(),
        )
    };
    let db = at.context().write.get().await?;
    for room in &all {
        let sql = "INSERT INTO roka.room (disk, at, free) SELECT $1, $2, $3 WHERE NOT EXISTS (SELECT FROM roka.room WHERE disk = $1 AND at > $4) ON CONFLICT DO NOTHING";
        db.execute(sql, &[&room.disk, &now, &room.left, &(now - HOUR)])
            .await?;
    }
    db.execute("DELETE FROM roka.room WHERE at < $1", &[&(now - DAY * 8)])
        .await?;
    let Some(tightest) = all.iter().min_by_key(|room| room.percent()) else {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.disk.not_seen",
            json!({}),
        )));
    };
    let low = all.iter().filter(|room| room.percent() < least);
    let low = low.map(|room| {
        let trouble = Trouble::new("roka.watch.disk.low").which(&*room.disk);
        trouble.with(room.says())
    });
    Ok(Found::of(
        low.collect(),
        Some(Said::new("roka.watch.disk.now", tightest.says())),
    ))
}

/// So much was left at a moment.
#[derive(Record)]
struct WasLeft {
    at: Timestamp,
    free: i64,
}

/// A few hours say nothing of weeks.
const LEAST_SEEN: SignedDuration = SignedDuration::from_hours(3 * 24);

/// In how many days nothing is left, if it goes on as it went since then; none: it does not get less, or that is not known yet.
fn days_until_full(was: &WasLeft, left: i64, now: Timestamp) -> Option<i64> {
    let since = now.duration_since(was.at);
    let lost = was.free - left;
    if since < LEAST_SEEN || lost <= 0 {
        return None;
    }
    let days = left as f64 / lost as f64 * since.as_secs_f64() / DAY.as_secs_f64();
    Some(days as i64)
}

async fn fills(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let most = db.setting(&DISK_DAYS, None).await?;
    let (mut soon, mut first) = (Vec::new(), None);
    let all = rooms(&db).await?;
    if all.is_empty() {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.disk.not_seen",
            json!({}),
        )));
    }
    for room in all {
        let sql = "SELECT at, free FROM roka.room WHERE disk = $1 AND at >= $2 ORDER BY at LIMIT 1";
        let was: Option<WasLeft> = db.maybe(sql, &[&room.disk, &(db.now() - DAY * 7)]).await?;
        let days = was.and_then(|was| days_until_full(&was, room.left, db.now()));
        let Some(days) = days else { continue };
        first = Some(first.map_or(days, |first: i64| first.min(days)));
        if days < most {
            let with = json!({"holds": within(room.holds), "days": days.max(1)});
            soon.push(
                Trouble::new("roka.watch.fills.soon")
                    .which(room.disk)
                    .with(with),
            );
        }
    }
    let now = first.map_or(Said::new("roka.watch.fills.not_so", json!({})), |days| {
        Said::new("roka.watch.fills.now", json!({"days": days}))
    });
    Ok(Found::of(soon, Some(now)))
}

#[derive(Record)]
struct Connected {
    used: i64,
    most: i64,
}

#[derive(Record)]
struct Longest {
    n: i64,
    since: Option<Timestamp>,
}

/// What copies the whole database is long at it.
async fn database(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let sql = "SELECT (SELECT coalesce(sum(numbackends), 0)::bigint FROM pg_stat_database) AS used, current_setting('max_connections')::bigint - current_setting('superuser_reserved_connections')::bigint AS most";
    let connected: Connected = db.one(sql, &[]).await?;
    let mut wrong = Vec::new();
    let (used, most) = (connected.used, connected.most);
    if percent(used, most) >= db.setting(&CONNECTIONS, None).await? {
        let trouble = Trouble::new("roka.watch.database.connections").which("connections");
        let trouble = trouble.with(json!({"used": used, "most": most}));
        wrong.push(trouble.once_it_lasts(A_WHILE));
    }
    let minutes = db.setting(&TRANSACTION, None).await?;
    let sql = "SELECT count(*) AS n, min(xact_start) AS since FROM pg_stat_activity WHERE datname = current_database() AND xact_start < now() - $1 * interval '1 minute' AND application_name NOT LIKE 'pg_dump%' AND pid <> pg_backend_pid() AND state IS NOT NULL";
    let longest: Longest = db.one(sql, &[&(minutes as f64)]).await?;
    if let Some(since) = longest.since {
        let trouble = Trouble::new("roka.watch.database.transaction").which("transaction");
        let trouble = trouble.with(json!({"n": longest.n, "minutes": minutes}));
        wrong.push(trouble.since(since));
    }
    let now = Said::new(
        "roka.watch.database.now",
        json!({"used": used, "most": most}),
    );
    Ok(Found::of(wrong, Some(now)))
}

/// Has what is committed so soon, the copy is with it.
const SOON: Duration = Duration::from_secs(3);

async fn replica(at: AtWork) -> Result<Found> {
    let cx = at.context();
    if cx.reports.is_none() {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.replica.none",
            json!({}),
        )));
    }
    let most = at.read().await?.setting(&REPLICA, None).await?;
    let away = Trouble::new("roka.watch.replica.away").once_it_lasts(A_WHILE);
    let behind = match tokio::time::timeout(SOON * 2, roka_core::copy_is_behind(cx, SOON)).await {
        Ok(Ok(behind)) => behind,
        Ok(Err(error)) => return Ok(Found::Wrong(vec![away.why(error.to_string())])),
        Err(_) => return Ok(Found::Wrong(vec![away.why("it does not answer")])),
    };
    let long = behind
        .filter(|behind| behind.as_secs() >= most)
        .map(|behind| {
            let trouble = Trouble::new("roka.watch.replica.behind").once_it_lasts(A_WHILE);
            trouble.with(json!({"minutes": (behind.as_secs() / 60).max(1)}))
        });
    Ok(Found::of(
        long.into_iter().collect(),
        Some(Said::new("roka.watch.replica.now", json!({}))),
    ))
}

fn before(now: Timestamp, seconds: f64) -> Timestamp {
    now.checked_sub(SignedDuration::from_secs_f64(seconds))
        .unwrap_or(now)
}

/// Where the system was off for a while, much is due at once and is soon done.
async fn waits(at: AtWork) -> Result<Found> {
    let cx = at.context();
    let long = at.read().await?.setting(&WAITS, None).await?;
    let late = at.shared::<Queue>()?.measure(cx).await?;
    let elsewhere = told_elsewhere(&at).await?;
    let late = late
        .into_iter()
        .filter(|one| one.oldest >= (long * 60) as f64 && !elsewhere.contains(&one.what));
    let late: Vec<_> = late.collect();
    let Some(oldest) = late.iter().map(|one| one.oldest).reduce(f64::max) else {
        return Ok(Found::Well(None));
    };
    let n: i64 = late.iter().map(|one| one.due).sum();
    let why = late.iter().map(|one| format!("{}: {}", one.what, one.why));
    let trouble = Trouble::new("roka.watch.waits.long")
        .with(json!({"n": n}))
        .since(before(cx.now(), oldest))
        .why(why.collect::<Vec<_>>().join("; "))
        .once_it_lasts(A_WHILE);
    Ok(Found::Wrong(vec![trouble]))
}

/// The kinds of work that wait because no machine takes them, or for a program beside: that is told by itself.
async fn told_elsewhere(at: &AtWork) -> Result<Vec<String>> {
    let here = at.shared::<Machine>()?;
    let all = runs(&at.read().await?).await?;
    let nobody = nobody_takes(at.context(), &all).await?;
    let nobody = nobody.iter().map(|(lane, _)| lane.as_str());
    let programs = here.known().iter().map(|one| one.name);
    Ok(nobody.chain(programs).map(str::to_owned).collect())
}

async fn machines(at: AtWork) -> Result<Found> {
    let cx = at.context();
    let all = runs(&at.read().await?).await?;
    let nobody = nobody_takes(cx, &all).await?;
    let each = nobody.into_iter().map(|(lane, load)| {
        Trouble::new("roka.watch.machines.nobody")
            .which(lane.as_str())
            .with(json!({"work": lane.as_str(), "n": load.due}))
            .since(before(cx.now(), load.oldest))
            .once_it_lasts(A_WHILE)
    });
    Ok(Found::of(each.collect(), None))
}

async fn programs(at: AtWork) -> Result<Found> {
    let here = at.shared::<Machine>()?;
    if here.known().is_empty() {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.programs.none",
            json!({}),
        )));
    }
    let (cx, queue) = (at.context(), at.shared::<Queue>()?);
    let db = at.read().await?;
    let (all, orders) = (runs(&db).await?, orders_of(&db).await?);
    let now = cx.zone.to_datetime(cx.now()).time();
    let mut wrong = Vec::new();
    for known in here.known() {
        let load = queue.load(cx, Lane::Own(known.name)).await?;
        let order = orders.get(known.name);
        let runs = order.map_or(known.usual, |order| order.runs(known.usual));
        let by_hand = order.and_then(|order| order.by_hand);
        if !runs.is_on(by_hand, now, load.due > 0 || load.doing > 0) {
            continue;
        }
        let stay = all.iter().filter(|one| one.stays());
        let each: Vec<_> = stay
            .filter_map(|one| {
                let span = one.does.programs.get(known.name).copied()?;
                Some((span, one.report.programs.get(known.name)?))
            })
            .collect();
        if each.iter().any(|(_, one)| one.ready > 0) {
            continue;
        }
        let trouble = |key| {
            let says = json!({"program": known.name, "n": load.due});
            Trouble::new(key).which(known.name).with(says)
        };
        let could: Vec<_> = each
            .iter()
            .filter(|(span, one)| one.installed && span.most > 0)
            .map(|(_, one)| *one)
            .collect();
        if let Some(failing) = could.iter().find(|one| one.failing()) {
            let why = failing.why.clone().unwrap_or_default();
            wrong.push(trouble("roka.watch.programs.failing").why(why));
        } else if !could.is_empty() && could.iter().all(|one| !one.fits && one.there() == 0) {
            wrong.push(trouble("roka.watch.programs.memory"));
        } else if could.is_empty() && load.due > 0 {
            let since = before(cx.now(), load.oldest);
            let nobody = trouble("roka.watch.programs.nobody").since(since);
            wrong.push(nobody.once_it_lasts(A_WHILE));
        }
    }
    Ok(Found::of(wrong, None))
}

#[derive(Record)]
struct Stopped {
    name: String,
    n: i64,
}

async fn stopped(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let sql =
        "SELECT name, count(*) AS n FROM roka_tasks.task WHERE stopped GROUP BY name ORDER BY name";
    let all: Vec<Stopped> = db.all(sql, &[]).await?;
    let watching: Arc<Watching> = at.shared()?;
    let told: Vec<&str> = watching
        .0
        .iter()
        .flat_map(|(_, one)| one.tasks)
        .copied()
        .collect();
    let all = all.into_iter().filter(|one| !told.contains(&&*one.name));
    let each = all.map(|one| {
        let trouble = Trouble::new("roka.watch.stopped.some").which(&*one.name);
        trouble.with(json!({"n": one.n})).why(one.name)
    });
    Ok(Found::of(each.collect(), None))
}

async fn rounds(at: AtWork) -> Result<Found> {
    let cx = at.context();
    let long = at.read().await?.setting(&WAITS, None).await?;
    let late = at.shared::<Rounds>()?.failing(cx).await?;
    let late = late
        .into_iter()
        .filter(|one| one.oldest >= (long * 60) as f64);
    let each = late.map(|one| {
        let trouble = Trouble::new("roka.watch.rounds.failing").which(&*one.what);
        let trouble = trouble.since(before(cx.now(), one.oldest));
        trouble.why(format!("{}: {}", one.what, one.why))
    });
    Ok(Found::of(each.collect(), None))
}

#[cfg(any(feature = "mail", feature = "streams"))]
async fn is_simulated(at: &AtWork, service: &str) -> Result<bool> {
    let outside = at.shared::<roka_core::outside::Outside>()?;
    let stands = outside.stands(at.context(), service).await?;
    Ok(stands.simulated.is_some())
}

#[cfg(feature = "mail")]
async fn mail(at: AtWork) -> Result<Found> {
    let mailer: Arc<roka_mail::Mailer> = at.shared()?;
    let simulated = is_simulated(&at, roka_mail::SERVICE).await?;
    if !simulated && !mailer.is_there() {
        return Ok(Found::Nothing(Said::new("roka.watch.mail.none", json!({}))));
    }
    let db = at.read().await?;
    let long = db.setting(&WAITS, None).await?;
    let sql = "SELECT count(*) AS n, min(since) AS since FROM roka_tasks.task WHERE name = $1 AND failed IS NOT NULL AND NOT stopped AND since <= $2";
    let by = db.now() - SignedDuration::from_mins(long);
    let stuck: Longest = db
        .one(sql, &[&<roka_mail::Mail as roka_tasks::Task>::NAME, &by])
        .await?;
    let trouble = stuck.since.map(|since| {
        Trouble::new("roka.watch.mail.stuck")
            .with(json!({"n": stuck.n}))
            .since(since)
            .simulated(simulated)
    });
    let nobody = simulated.then(|| Said::new("roka.watch.mail.simulated", json!({})));
    Ok(Found::of(trouble.into_iter().collect(), nobody))
}
#[cfg(not(feature = "mail"))]
async fn mail(_: AtWork) -> Result<Found> {
    Ok(Found::Nothing(Said::new("roka.watch.mail.none", json!({}))))
}

#[cfg(feature = "hooks")]
async fn hooks(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let mut wrong = Vec::new();
    for one in roka_hooks::troubled(&db, db.now() - HOUR).await? {
        let key = if one.stopped {
            "roka.watch.hooks.stopped"
        } else {
            "roka.watch.hooks.failing"
        };
        let trouble = Trouble::new(key).which(one.id.to_string());
        let trouble = trouble.with(json!({"to": one.host})).since(one.since);
        wrong.push(trouble.simulated(one.simulated));
    }
    for one in roka_hooks::stuck(&db).await? {
        let trouble = Trouble::new("roka.watch.hooks.stuck").which(&*one.source);
        let trouble = trouble.with(json!({"n": one.n})).since(one.since);
        wrong.push(trouble.why(one.source));
    }
    Ok(Found::of(wrong, None))
}

#[cfg(feature = "streams")]
async fn streams(at: AtWork) -> Result<Found> {
    let cx = at.context();
    let Ok(streams) = at.shared::<roka_streams::Streams>() else {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.streams.none",
            json!({}),
        )));
    };
    let simulated = is_simulated(&at, roka_streams::SERVICE).await?;
    let each = streams.late(cx).await?.into_iter().map(|one| {
        let trouble = Trouble::new("roka.watch.streams.late").which(&*one.what);
        let trouble = trouble.since(before(cx.now(), one.oldest));
        trouble
            .why(format!("{}: {}", one.what, one.why))
            .once_it_lasts(A_WHILE)
            .simulated(simulated)
    });
    Ok(Found::of(each.collect(), None))
}

#[cfg(feature = "sources")]
async fn sources(at: AtWork) -> Result<Found> {
    let Ok(sources) = at.shared::<roka_sources::Sources>() else {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.sources.none",
            json!({}),
        )));
    };
    let all = sources.stand(at.context(), SOON).await?;
    let n = all.len();
    let mut wrong = Vec::new();
    for one in all {
        if let Err(why) = &one.version {
            let trouble = Trouble::new("roka.watch.sources.away").which(one.name);
            let trouble = trouble.with(json!({"name": one.name})).why(why.clone());
            wrong.push(trouble.once_it_lasts(A_WHILE).simulated(one.is_simulated));
        }
        if !one.unfit.is_empty() {
            let tables: Vec<_> = one.unfit.iter().map(|one| one.table).collect();
            let why = one.unfit.iter();
            let why = why.map(|one| format!("{}: {}", one.table, one.why));
            let with = json!({"name": one.name, "tables": tables.join(", ")});
            wrong.push(
                Trouble::new("roka.watch.sources.unfit")
                    .which(one.name)
                    .with(with)
                    .why(why.collect::<Vec<_>>().join("; ")),
            );
        }
    }
    let now = Said::new("roka.watch.sources.now", json!({"n": n}));
    Ok(Found::of(wrong, Some(now)))
}

/// What is good for a short time only is made anew by itself, some time before its end: told only once that should have happened.
fn soon_over(from: Timestamp, until: Timestamp, now: Timestamp, days: i64) -> bool {
    let quarter = until.duration_since(from) / 4;
    until.duration_since(now) < quarter.min(DAY * i32::try_from(days).unwrap_or(i32::MAX))
}

fn days_left(until: Timestamp, now: Timestamp) -> i64 {
    until.duration_since(now).as_hours() / 24
}

async fn certificate(at: AtWork) -> Result<Found> {
    let settings: Arc<Settings> = at.shared()?;
    let site = settings.public_url.as_str();
    if settings.environment != Environment::Production || !site.starts_with("https://") {
        return Ok(Found::Nothing(Said::new(
            "roka.watch.certificate.none",
            json!({}),
        )));
    }
    let days = at.read().await?.setting(&ENDS, None).await?;
    let good = match roka_calls::certificate(site, Duration::from_secs(8)).await {
        Ok(good) => good,
        Err(error) => {
            tracing::debug!(%error, "the certificate of APP_PUBLIC_URL is not seen from here");
            return Ok(Found::Nothing(Said::new(
                "roka.watch.certificate.not_reached",
                json!({}),
            )));
        }
    };
    let now = at.context().now();
    let left = days_left(good.until, now);
    let trouble = if good.until <= now {
        Some(Trouble::new("roka.watch.certificate.over").since(good.until))
    } else if soon_over(good.from, good.until, now, days) {
        Some(Trouble::new("roka.watch.certificate.ends").with(json!({"days": left})))
    } else {
        None
    };
    Ok(Found::of(
        trouble.into_iter().collect(),
        Some(Said::new(
            "roka.watch.certificate.now",
            json!({"days": left}),
        )),
    ))
}

async fn credentials(at: AtWork) -> Result<Found> {
    let db = at.read().await?;
    let (now, days) = (db.now(), db.setting(&ENDS, None).await?);
    let ending = roka_accounts::credentials_that_end(
        &db,
        now + DAY * i32::try_from(days).unwrap_or(i32::MAX),
    )
    .await?;
    let ending = ending
        .into_iter()
        .filter(|one| soon_over(one.begun_at, one.until, now, days));
    let each = ending.map(|one| {
        let trouble = Trouble::new("roka.watch.credentials.end").which(one.id.to_string());
        let with = json!({"name": one.name, "of": one.login, "days": days_left(one.until, now)});
        trouble.with(with).ends_unsaid()
    });
    Ok(Found::of(each.collect(), None))
}

#[derive(Record)]
struct Answered {
    n: i64,
    failed: i64,
}

async fn errors(at: AtWork) -> Result<Found> {
    let (counted, share, least, now) = {
        let db = at.read().await?;
        let sql = "SELECT coalesce(sum(n), 0)::bigint AS n, coalesce(sum(failed), 0)::bigint AS failed FROM roka.answered WHERE at > $1";
        let counted: Answered = db
            .one(sql, &[&(db.now() - SignedDuration::from_mins(5))])
            .await?;
        let (share, least) = (
            db.setting(&ERRORS_SHARE, None).await?,
            db.setting(&ERRORS_LEAST, None).await?,
        );
        (counted, share, least, db.now())
    };
    let db = at.context().write.get().await?;
    db.execute("DELETE FROM roka.answered WHERE at < $1", &[&(now - HOUR)])
        .await?;
    let with = json!({"all": counted.n, "failed": counted.failed});
    let many = counted.failed >= least && counted.failed * 100 > counted.n.saturating_mul(share);
    let trouble = many.then(|| Trouble::new("roka.watch.errors.many").with(with.clone()));
    Ok(Found::of(
        trouble.into_iter().collect(),
        Some(Said::new("roka.watch.errors.now", with)),
    ))
}

#[cfg(test)]
mod tests {
    use jiff::{SignedDuration, Timestamp};

    use super::{WasLeft, days_until_full, soon_over};

    const DAY: SignedDuration = SignedDuration::from_hours(24);

    #[test]
    fn a_disk_is_full_in_so_many_days_as_it_filled_lately() {
        let now = Timestamp::UNIX_EPOCH + DAY * 100;
        let was = |days: i32, free| WasLeft {
            at: now - DAY * days,
            free,
        };
        assert_eq!(days_until_full(&was(5, 100), 50, now), Some(5));
        assert_eq!(days_until_full(&was(2, 100), 50, now), None);
        assert_eq!(days_until_full(&was(5, 50), 60, now), None);
    }

    /// One for a year is told a month before, one for ninety days that is renewed at two thirds only when that did not happen.
    #[test]
    fn what_ends_is_told_by_how_long_it_was_good() {
        let from = Timestamp::UNIX_EPOCH;
        let told =
            |all: i32, left: i32| soon_over(from, from + DAY * all, from + DAY * (all - left), 30);
        assert!(told(365, 29) && !told(365, 31));
        assert!(told(90, 21) && !told(90, 28));
    }
}
