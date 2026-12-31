use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use jiff::{SignedDuration, Timestamp, civil::Time, tz::TimeZone};
use roka_core::{
    Account, Action, Caller, CallersOf, Context, Id, Reader, Record, Result, Topic, Tx,
    outside::turn,
};
use roka_tasks::{Enqueue as _, Job, Task};
use roka_words::{Text, To, Words};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    Channels, Defaults, Reminders,
    standing::{Said, still},
};

const GATHERED: SignedDuration = SignedDuration::from_mins(10);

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

#[derive(Record)]
struct About {
    id: Uuid,
    about_kind: String,
    about_id: Uuid,
}

const ABOUT: &str = "SELECT n.id, n.about_kind, n.about_id FROM roka_notices.notice n";

fn known(cx: &Context, kind: &str) -> Result<roka_core::Kind> {
    let known = cx.kinds.get(kind);
    known.ok_or_else(|| {
        anyhow::anyhow!("a notice about {kind}, which no module has as a resource").into()
    })
}

pub(crate) type Names = HashMap<(String, Uuid), String>;

pub(crate) async fn names(db: &Reader, said: impl Iterator<Item = &Value>) -> Result<Names> {
    let mut all = Vec::new();
    for one in said {
        all.extend(serde_json::from_value::<Text>(one.clone())?.names());
    }
    db.called(all).await
}

pub(crate) fn say(said: &Value, words: &Words, to: &To<'_>, names: &Names) -> Result<String> {
    let text = serde_json::from_value::<Text>(said.clone())?;
    Ok(text.with_names(names).say(words, to.clone()))
}

const TELLING: i32 = 7206;

async fn in_turn(tx: &Tx, accounts: &[Id<Account>]) -> Result<()> {
    let sql = "SELECT pg_advisory_xact_lock($1, k) FROM (SELECT DISTINCT hashtext(id::text) AS k FROM unnest($2::uuid[]) AS t (id) ORDER BY k) k";
    tx.execute(sql, &[&TELLING, &accounts]).await?;
    Ok(())
}

impl Task for Out {
    const NAME: &'static str = "notices.out";

    async fn run(self, job: Job) -> Result<()> {
        let Found {
            waiting,
            unseen,
            told,
        } = &self.look(job.context()).await?;
        job.transaction(|tx| async move {
            if !unseen.is_empty() {
                let sql = "DELETE FROM roka_notices.notice WHERE id = ANY ($1)";
                tx.execute(sql, &[unseen]).await?;
            }
            let reminders: Arc<Reminders> = tx.shared()?;
            let now = waiting.iter().filter(|one| {
                !one.shown && !unseen.contains(&one.id) && reminders.of(&one.kind).is_none()
            });
            let (ids, whose): (Vec<Uuid>, Vec<_>) = now.map(|one| (one.id, one.account_id)).unzip();
            if !ids.is_empty() {
                let sql = "UPDATE roka_notices.notice SET shown = true WHERE id = ANY ($1)";
                tx.execute(sql, &[&ids]).await?;
            }
            for account in whose {
                tx.changed(Topic::of("notices", account.uuid()));
            }
            outside(&tx, told).await
        })
        .await
    }
}

struct Found {
    waiting: Vec<Waiting>,
    unseen: Vec<Uuid>,
    told: Vec<Told>,
}

struct Told {
    id: Uuid,
    account: Id<Account>,
    kind: String,
    text: String,
    link: Option<String>,
    ways: Vec<String>,
}

#[derive(Record)]
struct Way {
    notice_id: Uuid,
    channel: String,
}

impl Out {
    async fn look(&self, cx: &Context) -> Result<Found> {
        let db = Reader::begin(cx, Caller::system("notices"), Action::new(Self::NAME)).await?;
        let (waiting, ways, about) = self.read(&db).await?;
        let concerned = |id: &Uuid| about.contains_key(id) || ways.contains_key(id);
        let concerned: Vec<&Waiting> = waiting.iter().filter(|one| concerned(&one.id)).collect();
        let accounts: Vec<Id<Account>> = concerned.iter().map(|one| one.account_id).collect();
        let callers: Arc<CallersOf> = cx.shared()?;
        let callers = callers.0.callers(&db, &accounts).await?;
        let mut unseen = Vec::new();
        let reminders: Arc<Reminders> = cx.shared()?;
        let mut by_record: BTreeMap<(&str, Uuid), Vec<usize>> = BTreeMap::new();
        for (at, one) in concerned.iter().enumerate() {
            if reminders.of(&one.kind).is_some() {
                continue;
            }
            if let Some(about) = about.get(&one.id) {
                let record = (about.about_kind.as_str(), about.about_id);
                by_record.entry(record).or_default().push(at);
            }
        }
        for ((kind, record), whom) in by_record {
            let each = whom.iter().map(|&at| callers[at].clone()).collect();
            let sees = (known(cx, kind)?.seen_by_each)(db.clone(), record, each).await?;
            let not = whom.iter().zip(sees).filter(|(_, sees)| !sees);
            unseen.extend(not.map(|(&at, _)| concerned[at].id));
        }
        let outside: Vec<_> = concerned
            .into_iter()
            .zip(&callers)
            .filter(|(one, him)| !him.shut && !unseen.contains(&one.id))
            .filter_map(|(one, him)| Some((one, him, ways.get(&one.id)?)))
            .collect();
        let accounts: Vec<Id<Account>> = outside.iter().map(|(one, ..)| one.account_id).collect();
        let zones = db.zones_of(&accounts).await?;
        let mut named = names(&db, outside.iter().map(|(one, ..)| &one.said)).await?;
        drop(db);
        let mut anew: BTreeMap<Uuid, Said> = BTreeMap::new();
        let reminder = waiting.first().and_then(|one| reminders.of(&one.kind));
        if let (Some(one), Some(him)) = (reminder, callers.first()) {
            let of: Vec<Uuid> = about.values().map(|about| about.about_id).collect();
            let (still, now) = still(cx, him, one, &of).await?;
            named.extend(now);
            for about in about.values() {
                match still.get(&about.about_id) {
                    Some(said) => drop(anew.insert(about.id, said.clone())),
                    None => unseen.push(about.id),
                }
            }
        }
        let words: Arc<Words> = cx.shared()?;
        let told = outside
            .into_iter()
            .zip(zones)
            .filter(|((one, ..), _)| !unseen.contains(&one.id))
            .map(|((one, him, ways), zone)| {
                let language = words.for_caller(him);
                let (said, link) = match anew.get(&one.id) {
                    Some((said, link)) => (said, link),
                    None => (&one.said, &one.link),
                };
                Ok(Told {
                    id: one.id,
                    account: one.account_id,
                    kind: one.kind.clone(),
                    text: say(said, &words, &To { language, zone }, &named)?,
                    link: link.clone(),
                    ways: ways.clone(),
                })
            });
        let told = told.collect::<Result<_>>()?;
        Ok(Found {
            waiting,
            unseen,
            told,
        })
    }

    async fn read(
        &self,
        db: &Reader,
    ) -> Result<(
        Vec<Waiting>,
        BTreeMap<Uuid, Vec<String>>,
        BTreeMap<Uuid, About>,
    )> {
        let waiting: Vec<Waiting> = db
            .all(
                "SELECT id, account_id, kind, said, link, shown FROM roka_notices.notice WHERE id = ANY ($1) ORDER BY id",
                &[&self.notices],
            )
            .await?;
        let kind = waiting.first().map_or("", |one| one.kind.as_str());
        let defaults = db
            .shared::<Defaults>()
            .map(|d| d.of(kind))
            .unwrap_or_default();
        let ways: Vec<Way> = db
            .all(
                "SELECT w.notice_id, w.channel FROM (
                   SELECT n.id AS notice_id, c.channel FROM roka_notices.notice n JOIN roka_notices.choice c USING (account_id, kind) WHERE n.id = ANY ($1)
                   UNION SELECT n.id, d.channel FROM roka_notices.notice n CROSS JOIN unnest($2::text[]) AS d (channel)
                     WHERE n.id = ANY ($1) AND NOT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = n.account_id)
                 ) w WHERE NOT EXISTS (SELECT FROM roka_notices.sent s WHERE s.notice_id = w.notice_id AND s.channel = w.channel)",
                &[&self.notices, &defaults],
            )
            .await?;
        let mut by_notice: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
        for way in ways {
            by_notice
                .entry(way.notice_id)
                .or_default()
                .push(way.channel);
        }
        let about: Vec<About> = db
            .all(
                &format!("{ABOUT} WHERE n.id = ANY ($1) AND n.about_kind IS NOT NULL"),
                &[&self.notices],
            )
            .await?;
        let about = about.into_iter().map(|a| (a.id, a)).collect();
        Ok((waiting, by_notice, about))
    }
}

#[derive(Record)]
struct Lately {
    account_id: Id<Account>,
    channel: String,
    last: Option<Timestamp>,
    held: bool,
}

async fn outside(tx: &Tx, told: &[Told]) -> Result<()> {
    let Some(Told { kind, .. }) = told.first() else {
        return Ok(());
    };
    let accounts: Vec<Id<Account>> = told.iter().map(|one| one.account).collect();
    in_turn(tx, &accounts).await?;
    let quiet = quiet_until(tx, &accounts, kind).await?;
    let of = turn().unwrap_or_default();
    let lately: Vec<Lately> = tx
        .all(
            "SELECT account_id, channel, max(at) FILTER (WHERE outcome <> 'held') AS last, bool_or(outcome = 'held' AND turn = $4) AS held FROM roka_notices.sent WHERE account_id = ANY ($1) AND kind = $2 AND (outcome = 'held' OR at > $3) GROUP BY account_id, channel",
            &[&accounts, kind, &(tx.now() - GATHERED), &of],
        )
        .await?;
    let lately: BTreeMap<(Uuid, &str), &Lately> = lately
        .iter()
        .map(|l| ((l.account_id.uuid(), l.channel.as_str()), l))
        .collect();
    let channels: Arc<Channels> = tx.shared()?;
    let several = |one: &Told| accounts.iter().filter(|id| **id == one.account).count() > 1;
    let (mut ids, mut whose, mut ways, mut outcomes) = (vec![], vec![], vec![], vec![]);
    for (one, quiet) in told.iter().zip(quiet) {
        for name in &one.ways {
            let Some(channel) = channels.ways.get(name.as_str()) else {
                continue;
            };
            let before = lately.get(&(one.account.uuid(), name.as_str()));
            let held = quiet.or_else(|| {
                let before = before?;
                let last = before.last.map(|last| last + GATHERED);
                last.or_else(|| before.held.then(|| tx.now()))
            });
            let held = held.or_else(|| several(one).then(|| tx.now()));
            if let Some(at) = held {
                let way = One {
                    account: one.account,
                    kind: one.kind.clone(),
                    channel: name.clone(),
                    turn: of,
                };
                tx.enqueue_at(Gather(way), at)?;
            } else {
                let link = channels.whole(one.link.as_deref());
                channel.send(tx, one.account, &one.text, link.as_deref())?;
            }
            ids.push(one.id);
            whose.push(one.account);
            ways.push(name);
            outcomes.push(if held.is_some() { "held" } else { "sent" });
        }
    }
    tx.execute(
        "INSERT INTO roka_notices.sent (notice_id, account_id, channel, outcome, at, kind, turn) SELECT *, $5, $6, $7 FROM unnest($1::uuid[], $2::uuid[], $3::text[], $4::text[]) ON CONFLICT (notice_id, channel) DO UPDATE SET outcome = excluded.outcome, at = excluded.at",
        &[&ids, &whose, &ways, &outcomes, &tx.now(), kind, &of],
    )
    .await?;
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
struct One {
    account: Id<Account>,
    kind: String,
    channel: String,
    #[serde(default)]
    turn: i64,
}

impl One {
    async fn wanted(&self, tx: &Tx) -> Result<bool> {
        let usual = tx.shared::<Defaults>().map(|d| d.of(&self.kind));
        let usual = usual.is_ok_and(|ways| ways.contains(&self.channel));
        tx.scalar(
            "SELECT EXISTS (SELECT FROM roka_notices.choice WHERE account_id = $1 AND kind = $2 AND channel = $3) OR $4 AND NOT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = $1)",
            &[&self.account, &self.kind, &self.channel, &usual],
        )
        .await
    }
}

const TOLD: usize = 20;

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

    fn key(&self) -> Option<String> {
        let One {
            account,
            kind,
            channel,
            turn,
        } = &self.0;
        Some(format!("{} {channel} {kind} {turn}", account.uuid()))
    }

    async fn run(self, job: Job) -> Result<()> {
        let cx = job.context();
        let one = &self.0;
        let db = Reader::begin(cx, Caller::system("notices"), Action::new(Self::NAME)).await?;
        let callers: Arc<CallersOf> = cx.shared()?;
        let caller = callers.0.callers(&db, &[one.account]).await?;
        let caller = caller.into_iter().next().unwrap_or_default();
        let words: Arc<Words> = cx.shared()?;
        let channels: Arc<Channels> = cx.shared()?;
        let to = &To {
            language: words.for_caller(&caller),
            zone: db.zone_of(Some(one.account)).await?,
        };
        let about: Vec<About> = db
            .all(
                &format!("{ABOUT} JOIN roka_notices.sent s ON s.notice_id = n.id WHERE s.account_id = $1 AND s.kind = $2 AND s.channel = $3 AND s.outcome = 'held' AND s.turn = $4 AND n.about_kind IS NOT NULL"),
                &[&one.account, &one.kind, &one.channel, &one.turn],
            )
            .await?;
        drop(db);
        let mut unseen = Vec::new();
        let reminders: Arc<Reminders> = cx.shared()?;
        let reminder = reminders.of(&one.kind);
        let mut about = about;
        let (mut anew, mut called): (BTreeMap<Uuid, Said>, Names) = Default::default();
        if let Some(one) = reminder {
            let of: Vec<Uuid> = about.iter().map(|about| about.about_id).collect();
            let (mut still, now) = still(cx, &caller, one, &of).await?;
            called = now;
            about.sort_by_key(|about| std::cmp::Reverse(about.id));
            for about in about.drain(..) {
                match still.remove(&about.about_id) {
                    Some(said) => drop(anew.insert(about.id, said)),
                    None => unseen.push(about.id),
                }
            }
        }
        let mut by_kind: BTreeMap<String, Vec<About>> = BTreeMap::new();
        for about in about {
            by_kind
                .entry(about.about_kind.clone())
                .or_default()
                .push(about);
        }
        for (kind, about) in by_kind {
            let as_him = Reader::begin(cx, caller.clone(), Action::new(Self::NAME)).await?;
            let records = about.iter().map(|a| a.about_id).collect();
            let seen = (known(cx, &kind)?.which)(as_him, records).await?;
            let not = about.iter().filter(|a| !seen.contains(&a.about_id));
            unseen.extend(not.map(|a| a.id));
        }
        let shut = caller.shut;
        job.transaction(|tx| {
            let (words, channels, unseen) = (&words, channels.clone(), &unseen);
            let (anew, called) = (&anew, &called);
            async move {
                in_turn(&tx, &[one.account]).await?;
                let nothing = shut || !one.wanted(&tx).await?;
                tx.execute(
                    "DELETE FROM roka_notices.sent WHERE account_id = $1 AND kind = $2 AND channel = $3 AND outcome = 'held' AND turn = $6 AND ($4 OR notice_id = ANY ($5))",
                    &[&one.account, &one.kind, &one.channel, &nothing, unseen, &one.turn],
                )
                .await?;
                let held: Vec<Held> = tx
                    .all(
                        "SELECT s.notice_id, n.said, n.link FROM roka_notices.sent s JOIN roka_notices.notice n ON n.id = s.notice_id WHERE s.account_id = $1 AND s.kind = $2 AND s.channel = $3 AND s.outcome = 'held' AND s.turn = $4 ORDER BY s.notice_id FOR UPDATE OF s",
                        &[&one.account, &one.kind, &one.channel, &one.turn],
                    )
                    .await?;
                let (Some(first), Some(channel)) = (held.first(), channels.ways.get(one.channel.as_str())) else {
                    return Ok(());
                };
                let quiet = quiet_until(&tx, &[one.account], &one.kind).await?;
                if let Some(end) = quiet.into_iter().next().flatten() {
                    return tx.enqueue_at(Gather(one.clone()), end);
                }
                let mut named = names(&tx, held.iter().map(|one| &one.said)).await?;
                named.extend(called.clone());
                let said = |one: &Held| say(anew.get(&one.notice_id).map_or(&one.said, |(said, _)| said), words, to, &named);
                let (text, link) = if held.len() == 1 {
                    let link = anew.get(&first.notice_id).map_or(&first.link, |(_, link)| link);
                    (said(first)?, link.clone())
                } else {
                    let count = serde_json::json!({"count": held.len()});
                    let (first, rest) = if reminder.is_some() { ("roka.reminders.gathered", "roka.reminders.more") } else { ("roka.notices.gathered", "roka.notices.more") };
                    let mut lines = vec![Text::words(first, count).say(words, to.clone())];
                    for one in held.iter().take(TOLD) {
                        lines.push(format!("- {}", said(one)?));
                    }
                    if held.len() > TOLD {
                        let count = serde_json::json!({"count": held.len() - TOLD});
                        lines.push(Text::words(rest, count).say(words, to.clone()));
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
    account_id: Id<Account>,
    starts: Time,
    ends: Time,
    zone: String,
}

async fn quiet_until(
    tx: &Tx,
    accounts: &[Id<Account>],
    kind: &str,
) -> Result<Vec<Option<Timestamp>>> {
    let own: Vec<Quiet> = tx
        .all(
            "SELECT account_id, starts, ends, zone FROM roka_notices.quiet WHERE account_id = ANY ($1)",
            &[&accounts],
        )
        .await?;
    let own: BTreeMap<Uuid, Quiet> = own
        .into_iter()
        .map(|quiet| (quiet.account_id.uuid(), quiet))
        .collect();
    let usual = tx.shared::<Defaults>().ok();
    let usual = usual.and_then(|d| d.quiet.get(kind).copied());
    let zones = match usual {
        Some(_) => tx.zones_of(accounts).await?,
        None => Vec::new(),
    };
    let ends = |(at, account): (usize, &Id<Account>)| {
        if let Some(his) = own.get(&account.uuid()) {
            let zone = TimeZone::get(&his.zone).ok()?;
            return quiet_end(tx.now(), his.starts, his.ends, &zone);
        }
        let ((starts, ends), zone) = (usual?, &zones.get(at)?.zone);
        quiet_end(tx.now(), starts, ends, zone)
    };
    Ok(accounts.iter().enumerate().map(ends).collect())
}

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
