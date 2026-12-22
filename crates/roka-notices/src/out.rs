//! How a notice goes out: whether whoever it is for sees what it is about, into his inbox, and by the ways he chose.

use std::{collections::BTreeMap, sync::Arc};

use jiff::{SignedDuration, Timestamp, civil::Time, tz::TimeZone};
use roka_core::{
    Account, Action, Caller, CallersOf, Context, Id, Reader, Record, Result, Text, To, Topic, Tx,
    Words, Zone,
};
use roka_tasks::{Enqueue as _, Job, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{Channels, Defaults};

/// Of one sort, on one way out, no more than one message in so long.
const GATHERED: SignedDuration = SignedDuration::from_mins(10);

/// Looks whether he sees what he is told of, shows it, and sends it by the ways he chose.
#[derive(Serialize, Deserialize)]
pub(crate) struct Out {
    /// All of one sort.
    pub notices: Vec<Uuid>,
}

#[derive(Record)]
struct Waiting {
    id: Uuid,
    account_id: Id<Account>,
    kind: String,
    said: Value,
    link: Option<String>,
    shown: bool,
}

/// The record a notice is about.
#[derive(Record)]
struct About {
    id: Uuid,
    about_kind: String,
    about_id: Uuid,
}

const ABOUT: &str = "SELECT n.id, n.about_kind, n.about_id FROM roka_notices.notice n";

/// Those of these notices that are about something he does not see, as he is now.
async fn unseen(
    cx: &Context,
    him: &Caller,
    task: &'static str,
    all: Vec<About>,
) -> Result<Vec<Uuid>> {
    let mut by_kind: BTreeMap<String, Vec<(Uuid, Uuid)>> = BTreeMap::new();
    for one in all {
        by_kind
            .entry(one.about_kind)
            .or_default()
            .push((one.id, one.about_id));
    }
    let mut unseen = Vec::new();
    for (kind, notices) in by_kind {
        let known = cx.kinds.get(&kind).ok_or_else(|| {
            anyhow::anyhow!("a notice about {kind}, which no module has as a resource")
        })?;
        let as_him = Reader::begin(cx, him.clone(), Action::new(task)).await?;
        let seen =
            (known.which)(as_him, notices.iter().map(|(_, record)| *record).collect()).await?;
        unseen.extend(
            notices
                .iter()
                .filter(|(_, record)| !seen.contains(record))
                .map(|(notice, _)| *notice),
        );
    }
    Ok(unseen)
}

/// What he is told, in his language and by his clock.
pub(crate) fn say(said: &Value, words: &Words, to: &To<'_>) -> Result<String> {
    Ok(serde_json::from_value::<Text>(said.clone())?.say(words, to.clone()))
}

/// The clock somebody is told moments by, as the system looks it up.
async fn zone_of(cx: &Context, account: Id<Account>) -> Result<Zone> {
    let db = Reader::begin(cx, Caller::system("notices"), Action::new(Out::NAME)).await?;
    db.zone_of(Some(account)).await
}

impl Task for Out {
    const NAME: &'static str = "notices.out";

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let words: Arc<Words> = cx.shared()?;
        let (waiting, ways, mut about) = self.read(cx).await?;
        let callers: Arc<CallersOf> = cx.shared()?;
        let (mut unseen, mut told) = (Vec::new(), Vec::new());
        for one in &waiting {
            let about = about.remove(&one.id);
            let ways: Vec<&str> = ways
                .iter()
                .filter(|w| w.notice_id == one.id)
                .map(|w| w.channel.as_str())
                .collect();
            if about.is_none() && ways.is_empty() {
                continue;
            }
            let him = callers.0.caller(cx, one.account_id).await?;
            if let Some(about) = about
                && !self::unseen(cx, &him, Self::NAME, vec![about])
                    .await?
                    .is_empty()
            {
                unseen.push(one.id);
            } else if !ways.is_empty() && !him.shut {
                // Whoever is shut out is told nothing outside; it is in his inbox should he be let in again.
                let to = To {
                    language: him.language(&words),
                    zone: zone_of(cx, one.account_id).await?,
                };
                told.push((one, say(&one.said, &words, &to)?, ways));
            }
        }
        let (waiting, unseen, told) = (&waiting, &unseen, &told);
        job.transaction(|tx| async move {
            if !unseen.is_empty() {
                let sql = "DELETE FROM roka_notices.notice WHERE id = ANY ($1)";
                tx.execute(sql, &[unseen]).await?;
            }
            let now: Vec<&Waiting> = waiting
                .iter()
                .filter(|one| !one.shown && !unseen.contains(&one.id))
                .collect();
            if !now.is_empty() {
                let ids: Vec<Uuid> = now.iter().map(|one| one.id).collect();
                let sql = "UPDATE roka_notices.notice SET shown = true WHERE id = ANY ($1)";
                tx.execute(sql, &[&ids]).await?;
            }
            for one in now {
                tx.changed(Topic::of("notices", one.account_id.uuid()));
            }
            for (one, text, ways) in told {
                outside(&tx, one, text, ways).await?;
            }
            Ok(())
        })
        .await
    }
}

/// One of the ways a notice goes out by.
#[derive(Record)]
struct Way {
    notice_id: Uuid,
    channel: String,
}

impl Out {
    /// The notices, by which ways each goes that it has not gone by yet, and what each is about.
    async fn read(&self, cx: &Context) -> Result<(Vec<Waiting>, Vec<Way>, BTreeMap<Uuid, About>)> {
        let db = Reader::begin(cx, Caller::system("notices"), Action::new(Self::NAME)).await?;
        let waiting: Vec<Waiting> = db
            .all(
                "SELECT id, account_id, kind, said, link, shown FROM roka_notices.notice WHERE id = ANY ($1) ORDER BY id",
                &[&self.notices],
            )
            .await?;
        // What each chose; who never chose, what the system gives this sort of thing by default.
        let kind = waiting.first().map_or("", |one| one.kind.as_str());
        let defaults = cx
            .shared::<Defaults>()
            .map(|d| d.of(kind))
            .unwrap_or_default();
        let ways = db
            .all(
                "SELECT w.notice_id, w.channel FROM (
                   SELECT n.id AS notice_id, c.channel FROM roka_notices.notice n JOIN roka_notices.choice c USING (account_id, kind) WHERE n.id = ANY ($1)
                   UNION SELECT n.id, d.channel FROM roka_notices.notice n CROSS JOIN unnest($2::text[]) AS d (channel)
                     WHERE n.id = ANY ($1) AND NOT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = n.account_id)
                 ) w WHERE NOT EXISTS (SELECT FROM roka_notices.sent s WHERE s.notice_id = w.notice_id AND s.channel = w.channel)",
                &[&self.notices, &defaults],
            )
            .await?;
        let about: Vec<About> = db
            .all(
                &format!("{ABOUT} WHERE n.id = ANY ($1) AND n.about_kind IS NOT NULL"),
                &[&self.notices],
            )
            .await?;
        Ok((
            waiting,
            ways,
            about.into_iter().map(|a| (a.id, a)).collect(),
        ))
    }
}

/// Sends one by the ways he chose. In his quiet hours it waits for their end, together with what else comes in them; the inbox has
/// it now.
async fn outside(tx: &Tx, one: &Waiting, text: &str, ways: &[&str]) -> Result<()> {
    let quiet = quiet_until(tx, one.account_id, &one.kind).await?;
    let channels: Arc<Channels> = tx.shared()?;
    for name in ways {
        let Some(channel) = channels.ways.get(name) else {
            continue;
        };
        let way = One {
            account: one.account_id,
            kind: one.kind.clone(),
            channel: (*name).to_owned(),
        };
        // In his quiet hours, within ten minutes of the last, or while others wait to go together: with them.
        let held = match quiet {
            Some(end) => Some(end),
            None => way.held_until(tx).await?,
        };
        if let Some(at) = held {
            way.hold(tx, one.id, at).await?;
            continue;
        }
        let link = channels.whole(one.link.as_deref());
        channel.send(tx, one.account_id, text, link.as_deref())?;
        way.went(tx, one.id, "sent").await?;
    }
    Ok(())
}

/// One sort of notice to one person on one way out.
#[derive(Clone, Serialize, Deserialize)]
struct One {
    account: Id<Account>,
    kind: String,
    channel: String,
}

impl One {
    /// When the last went out, where that was less than ten minutes ago.
    async fn lately(&self, tx: &Tx) -> Result<Option<Timestamp>> {
        tx.scalar(
            "SELECT max(at) FROM roka_notices.sent WHERE account_id = $1 AND kind = $2 AND channel = $3 AND outcome IN ('sent', 'gathered') AND at > $4",
            &[&self.account, &self.kind, &self.channel, &(tx.now() - GATHERED)],
        )
        .await
    }

    async fn went(&self, tx: &Tx, notice: Uuid, outcome: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO roka_notices.sent (notice_id, channel, outcome, at, account_id, kind) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (notice_id, channel) DO UPDATE SET outcome = excluded.outcome, at = excluded.at",
            &[&notice, &self.channel, &outcome, &tx.now(), &self.account, &self.kind],
        )
        .await?;
        Ok(())
    }

    /// Until when one that comes now waits: ten minutes after the last that went, or now where some wait already and nothing will
    /// send them (one that gathered them gave up). None: it goes now.
    async fn held_until(&self, tx: &Tx) -> Result<Option<Timestamp>> {
        if let Some(last) = self.lately(tx).await? {
            return Ok(Some(last + GATHERED));
        }
        let waiting: bool = tx
            .scalar(
                "SELECT EXISTS (SELECT FROM roka_notices.sent WHERE account_id = $1 AND kind = $2 AND channel = $3 AND outcome = 'held')",
                &[&self.account, &self.kind, &self.channel],
            )
            .await?;
        Ok(waiting.then(|| tx.now()))
    }

    /// Whether he still wants it: he chose this way, or never chose and it is one the system gives this sort.
    async fn wanted(&self, tx: &Tx) -> Result<bool> {
        let usual = tx.shared::<Defaults>().map(|d| d.of(&self.kind));
        let usual = usual.is_ok_and(|ways| ways.contains(&self.channel));
        tx.scalar(
            "SELECT EXISTS (SELECT FROM roka_notices.choice WHERE account_id = $1 AND kind = $2 AND channel = $3) OR $4 AND NOT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = $1)",
            &[&self.account, &self.kind, &self.channel, &usual],
        )
        .await
    }

    /// Keeps it for when what came meanwhile goes together.
    async fn hold(&self, tx: &Tx, notice: Uuid, at: Timestamp) -> Result<()> {
        self.went(tx, notice, "held").await?;
        tx.enqueue_at(Gather(self.clone()), at)
    }
}

/// Sends together what was held of one sort for one person on one way out: what he still sees of it, as he is when it goes.
#[derive(Serialize, Deserialize)]
pub(crate) struct Gather(One);

#[derive(Record)]
struct Held {
    notice_id: Uuid,
    said: Value,
    link: Option<String>,
}

impl Task for Gather {
    const NAME: &'static str = "notices.gather";

    /// One gathers for whoever waits: what is held while it runs is gathered after it, and one that gave up begins again with the
    /// next that is held.
    fn key(&self) -> Option<String> {
        let One {
            account,
            kind,
            channel,
        } = &self.0;
        Some(format!("{} {channel} {kind}", account.uuid()))
    }

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let callers: Arc<CallersOf> = cx.shared()?;
        let caller = callers.0.caller(cx, self.0.account).await?;
        let words: Arc<Words> = cx.shared()?;
        let channels: Arc<Channels> = cx.shared()?;
        let to = &To {
            language: caller.language(&words),
            zone: zone_of(cx, self.0.account).await?,
        };
        let one = &self.0;
        // Of what is held while this is looked at, it was looked just now whether he sees it.
        let about = Reader::begin(cx, Caller::system("notices"), Action::new(Self::NAME))
            .await?
            .all(
                &format!("{ABOUT} JOIN roka_notices.sent s ON s.notice_id = n.id WHERE s.account_id = $1 AND s.kind = $2 AND s.channel = $3 AND s.outcome = 'held' AND n.about_kind IS NOT NULL"),
                &[&one.account, &one.kind, &one.channel],
            )
            .await?;
        let unseen = unseen(cx, &caller, Self::NAME, about).await?;
        let shut = caller.shut;
        job.transaction(|tx| {
            let (words, channels, unseen) = (&words, channels.clone(), &unseen);
            async move {
                // What he sees no more goes nowhere, nor by a way he has given up since; to whoever is shut out nothing goes. It
                // stays in the inbox.
                let nothing = shut || !one.wanted(&tx).await?;
                tx.execute(
                    "DELETE FROM roka_notices.sent WHERE account_id = $1 AND kind = $2 AND channel = $3 AND outcome = 'held' AND ($4 OR notice_id = ANY ($5))",
                    &[&one.account, &one.kind, &one.channel, &nothing, unseen],
                )
                .await?;
                let held: Vec<Held> = tx
                    .all(
                        "SELECT s.notice_id, n.said, n.link FROM roka_notices.sent s JOIN roka_notices.notice n ON n.id = s.notice_id WHERE s.account_id = $1 AND s.kind = $2 AND s.channel = $3 AND s.outcome = 'held' ORDER BY s.notice_id FOR UPDATE OF s",
                        &[&one.account, &one.kind, &one.channel],
                    )
                    .await?;
                let (Some(first), Some(channel)) = (held.first(), channels.ways.get(one.channel.as_str())) else {
                    return Ok(());
                };
                if let Some(end) = quiet_until(&tx, one.account, &one.kind).await? {
                    return tx.enqueue_at(Gather(one.clone()), end);
                }
                let (text, link) = if held.len() == 1 {
                    (say(&first.said, words, to)?, first.link.clone())
                } else {
                    let count = serde_json::json!({"count": held.len()});
                    let mut lines = vec![Text::words("roka.notices.gathered", count).say(words, to.clone())];
                    for one in &held {
                        lines.push(format!("- {}", say(&one.said, words, to)?));
                    }
                    (lines.join("\n"), None)
                };
                let link = channels.whole(link.as_deref());
                channel.send(&tx, one.account, &text, link.as_deref())?;
                let all: Vec<Uuid> = held.iter().map(|h| h.notice_id).collect();
                tx.execute(
                    "UPDATE roka_notices.sent SET outcome = 'gathered', at = $4 WHERE notice_id = ANY ($1) AND channel = $2 AND account_id = $3",
                    &[&all, &one.channel, &one.account, &tx.now()],
                )
                .await?;
                Ok(())
            }
        })
        .await
    }
}

#[derive(Record)]
struct Quiet {
    starts: Time,
    ends: Time,
    zone: String,
}

/// Where it is his quiet hours now, when they end: his own where he set them, else those the system keeps for this sort.
async fn quiet_until(tx: &Tx, account: Id<Account>, kind: &str) -> Result<Option<Timestamp>> {
    let quiet: Option<Quiet> = tx
        .maybe(
            "SELECT starts, ends, zone FROM roka_notices.quiet WHERE account_id = $1",
            &[&account],
        )
        .await?;
    if let Some(quiet) = quiet {
        let Ok(zone) = TimeZone::get(&quiet.zone) else {
            return Ok(None);
        };
        return Ok(quiet_end(tx.now(), quiet.starts, quiet.ends, &zone));
    }
    let usual = tx
        .shared::<Defaults>()
        .ok()
        .and_then(|d| d.quiet.get(kind).copied());
    let Some((starts, ends)) = usual else {
        return Ok(None);
    };
    let his = tx.zone_of(Some(account)).await?.zone;
    Ok(quiet_end(tx.now(), starts, ends, &his))
}

/// When quiet hours from `starts` to `ends` (over midnight where `ends` is earlier) are over, where `now` is within them.
fn quiet_end(now: Timestamp, starts: Time, ends: Time, zone: &TimeZone) -> Option<Timestamp> {
    let here = now.to_zoned_datetime(zone.clone());
    let time = here.time();
    let within = if starts <= ends {
        starts <= time && time < ends
    } else {
        time >= starts || time < ends
    };
    if !within {
        return None;
    }
    let day = if time >= ends {
        here.date().tomorrow().ok()?
    } else {
        here.date()
    };
    day.to_datetime(ends)
        .to_zoned_datetime(zone.clone())
        .ok()
        .map(|z| z.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_over_midnight_and_within_a_day() {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        let at = |s: &str| s.parse::<jiff::ZonedDateTime>().unwrap().timestamp();
        let (night, morning) = (Time::constant(22, 0, 0, 0), Time::constant(7, 0, 0, 0));
        let end = quiet_end(at("2026-12-21T23:30[Europe/Berlin]"), night, morning, &zone);
        assert_eq!(end, Some(at("2026-12-22T07:00[Europe/Berlin]")));
        let end = quiet_end(at("2026-12-22T06:59[Europe/Berlin]"), night, morning, &zone);
        assert_eq!(end, Some(at("2026-12-22T07:00[Europe/Berlin]")));
        assert_eq!(
            quiet_end(at("2026-12-22T07:00[Europe/Berlin]"), night, morning, &zone),
            None
        );
        let (noon, two) = (Time::constant(12, 0, 0, 0), Time::constant(14, 0, 0, 0));
        assert_eq!(
            quiet_end(at("2026-12-22T13:00[Europe/Berlin]"), noon, two, &zone),
            Some(at("2026-12-22T14:00[Europe/Berlin]"))
        );
        assert_eq!(
            quiet_end(at("2026-12-22T11:00[Europe/Berlin]"), noon, two, &zone),
            None
        );
    }
}
