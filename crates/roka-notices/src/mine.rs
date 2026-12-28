//! What somebody sees and chooses of his own: his inbox, the ways out, his quiet hours.

use std::sync::Arc;

use jiff::{Timestamp, civil::Time, tz::TimeZone};
use roka_core::{
    Account, Cut, Id, PartAsked, Reader, Record, Result, RowsOf, Schema, Topic, Tx,
    outside::Outside, refuse,
};
use roka_web::{Json, Query};
use roka_words::{To, Words};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Channel, Channels, Defaults, Kinds,
    out::{names, say},
};

/// A notice, as its owner sees it in his inbox.
#[derive(Clone, Debug, Serialize, Schema)]
#[schema(name = "NoticeShown")]
pub struct Shown {
    id: Id<Shown>,
    kind: String,
    /// In his language.
    text: String,
    link: Option<String>,
    at: Timestamp,
    read_at: Option<Timestamp>,
}

#[derive(Record)]
struct Kept {
    id: Id<Shown>,
    kind: String,
    said: Value,
    link: Option<String>,
    at: Timestamp,
    read_at: Option<Timestamp>,
}

#[derive(Serialize, Schema)]
pub(crate) struct Inbox {
    data: Vec<Shown>,
    /// How many he has not read, up to a hundred: that is so many or more.
    unread: i64,
    /// Asked around a place: which of these it is, from 0 on; as many as there are where nothing comes after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<usize>,
    /// What comes right before these, in the same order; left out at the beginning.
    #[serde(skip_serializing_if = "Option::is_none")]
    prev_cursor: Option<String>,
    /// Where it goes on; left out at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

/// So many unread are counted, no more: each look counts them.
const MANY: i64 = 100;

/// The newest first; sent again live whenever there is another.
pub(crate) async fn inbox(db: Reader, Query(part): Query<PartAsked>) -> Result<Json<Inbox>> {
    let me = db.account()?;
    db.watch(Topic::of("notices", me.uuid()));
    let words: Arc<Words> = db.shared()?;
    let to = To {
        language: words.for_caller(db.caller()),
        zone: db.zone_here().await?,
    };
    let rows = RowsOf {
        list: "notices",
        kind: "notices",
        of: Some(me.uuid()),
        sql: "SELECT id, kind, said, link, at, read_at FROM roka_notices.notice WHERE account_id = $1 AND shown",
        with: &[&me],
    };
    let Cut {
        data: kept,
        at,
        prev_cursor,
        next_cursor,
    } = db.part_of(rows, &part, |one: &Kept| one.id.uuid()).await?;
    let named = names(&db, kept.iter().map(|one| &one.said)).await?;
    let data = kept
        .into_iter()
        .map(|one| {
            Ok(Shown {
                text: say(&one.said, &words, &to, &named)?,
                id: one.id,
                kind: one.kind,
                link: one.link,
                at: one.at,
                read_at: one.read_at,
            })
        })
        .collect::<Result<_>>()?;
    let unread = db
        .scalar("SELECT count(*) FROM (SELECT FROM roka_notices.notice WHERE account_id = $1 AND shown AND read_at IS NULL LIMIT $2) n", &[&me, &MANY])
        .await?;
    Ok(Json(Inbox {
        data,
        unread,
        at,
        prev_cursor,
        next_cursor,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "NoticesRead")]
pub(crate) struct Read {
    /// Those; all of them where none are said.
    #[check(items = ..=500)]
    ids: Option<Vec<Id<Shown>>>,
}

pub(crate) async fn read(tx: Tx, Json(input): Json<Read>) -> Result<()> {
    let me = tx.account()?;
    tx.execute(
        "UPDATE roka_notices.notice SET read_at = $3 WHERE account_id = $1 AND read_at IS NULL AND ($2::uuid[] IS NULL OR id = ANY ($2))",
        &[&me, &input.ids, &tx.now()],
    )
    .await?;
    tx.changed(Topic::of("notices", me.uuid()));
    Ok(())
}

#[derive(Serialize, Deserialize, Schema, Record)]
#[schema(name = "NoticeChoice")]
struct Choice {
    kind: String,
    channel: String,
}

#[derive(Serialize, Schema)]
#[schema(name = "NoticeChoices")]
pub(crate) struct Choices {
    /// The sorts of notices there are.
    kinds: Vec<String>,
    /// The ways out there are, beside the inbox.
    channels: Vec<Way>,
    chosen: Vec<Choice>,
}

#[derive(Serialize, Schema)]
#[schema(name = "NoticeWay")]
struct Way {
    name: String,
    /// He has an address there; without one nothing goes out by it, whatever he chose.
    reaches: bool,
}

pub(crate) async fn choices(db: Reader) -> Result<Json<Choices>> {
    let channels: Arc<Channels> = db.shared()?;
    let me = db.account()?;
    let chose: bool = db
        .scalar(
            "SELECT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = $1)",
            &[&me],
        )
        .await?;
    // Who never chose has what the system gives by default.
    let mut chosen: Vec<Choice> = if chose {
        db.all(
            "SELECT kind, channel FROM roka_notices.choice WHERE account_id = $1 ORDER BY kind, channel",
            &[&me],
        )
        .await?
    } else {
        let defaults = db.shared::<Defaults>().ok();
        defaults
            .iter()
            .flat_map(|d| d.ways.iter())
            .flat_map(|(kind, ways)| {
                ways.iter().map(move |c| Choice {
                    kind: (*kind).to_owned(),
                    channel: (*c).to_owned(),
                })
            })
            .collect()
    };
    let kinds: Arc<Kinds> = db.shared()?;
    // Of a sort, or by a way, there is no more he chose nothing.
    chosen.retain(|c: &Choice| {
        kinds.0.contains(c.kind.as_str()) && channels.ways.contains_key(c.channel.as_str())
    });
    let mut ways = Vec::new();
    for (name, channel) in &channels.ways {
        ways.push(Way {
            name: (*name).to_owned(),
            reaches: channel.reaches(&db, me).await?,
        });
    }
    Ok(Json(Choices {
        kinds: kinds.0.iter().map(|k| (*k).to_owned()).collect(),
        channels: ways,
        chosen,
    }))
}

#[derive(Deserialize, Schema)]
#[schema(name = "NoticesWanted")]
pub(crate) struct Choose {
    /// All he chooses, instead of what he chose before.
    #[check(items = ..=200)]
    chosen: Vec<Choice>,
}

pub(crate) async fn choose(tx: Tx, Json(input): Json<Choose>) -> Result<()> {
    let channels: Arc<Channels> = tx.shared()?;
    if input
        .chosen
        .iter()
        .any(|c| !channels.ways.contains_key(c.channel.as_str()))
    {
        return Err(refuse("channel_unknown"));
    }
    let known: Arc<Kinds> = tx.shared()?;
    let mut all = input.chosen.iter();
    if all.any(|c| !known.0.contains(c.kind.as_str())) {
        return Err(refuse("notice_unknown"));
    }
    let me = tx.account()?;
    let (kinds, ways): (Vec<&str>, Vec<&str>) = input
        .chosen
        .iter()
        .map(|c| (c.kind.as_str(), c.channel.as_str()))
        .unzip();
    tx.execute(
        "DELETE FROM roka_notices.choice WHERE account_id = $1",
        &[&me],
    )
    .await?;
    tx.execute(
        "INSERT INTO roka_notices.choice (account_id, kind, channel) SELECT $1, * FROM unnest($2::text[], $3::text[]) ON CONFLICT DO NOTHING",
        &[&me, &kinds, &ways],
    )
    .await?;
    // From now on what he chose is all: the defaults are no more his.
    tx.execute(
        "INSERT INTO roka_notices.chose (account_id) VALUES ($1) ON CONFLICT DO NOTHING",
        &[&me],
    )
    .await?;
    Ok(())
}

/// Hours in which nothing but the inbox tells him anything: from `starts` to `ends` of each day where he is, over midnight where
/// `ends` is earlier.
#[derive(Serialize, Deserialize, Schema, Record)]
pub(crate) struct QuietHours {
    starts: Time,
    ends: Time,
    /// Where he is: `Europe/Berlin`.
    #[check(length = 1..=64)]
    zone: String,
}

#[derive(Serialize, Schema)]
pub(crate) struct QuietNow {
    /// None: he has none.
    quiet: Option<QuietHours>,
}

pub(crate) async fn quiet(db: Reader) -> Result<Json<QuietNow>> {
    let quiet = db
        .maybe(
            "SELECT starts, ends, zone FROM roka_notices.quiet WHERE account_id = $1",
            &[&db.account()?],
        )
        .await?;
    Ok(Json(QuietNow { quiet }))
}

pub(crate) async fn be_quiet(tx: Tx, Json(input): Json<QuietHours>) -> Result<()> {
    if TimeZone::get(&input.zone).is_err() {
        return Err(refuse("zone_unknown"));
    }
    if input.starts == input.ends {
        return Err(refuse("quiet_empty"));
    }
    tx.execute(
        "INSERT INTO roka_notices.quiet (account_id, starts, ends, zone) VALUES ($1, $2, $3, $4) ON CONFLICT (account_id) DO UPDATE SET starts = $2, ends = $3, zone = $4",
        &[&tx.account()?, &input.starts, &input.ends, &input.zone],
    )
    .await?;
    Ok(())
}

pub(crate) async fn no_quiet(tx: Tx) -> Result<()> {
    tx.execute(
        "DELETE FROM roka_notices.quiet WHERE account_id = $1",
        &[&tx.account()?],
    )
    .await?;
    Ok(())
}

/// A way somebody is told of a sort of thing besides his inbox, and whether anything reaches him by it.
#[derive(Clone, Debug, Serialize, Schema)]
#[schema(name = "NoticeWayTo")]
pub struct WayTo {
    pub name: String,
    pub reaches: bool,
    /// What goes this way is answered within the program and reaches nobody.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub simulated: bool,
}

#[derive(Record)]
struct WayOf {
    account_id: Id<Account>,
    channel: String,
}

/// By which ways each of these is told of this sort of thing besides his inbox.
pub async fn ways_to(db: &Reader, kind: &str, accounts: &[Id<Account>]) -> Result<Vec<Vec<WayTo>>> {
    let usual = db.shared::<Defaults>().map(|all| all.of(kind));
    let usual = usual.unwrap_or_default();
    let sql = "SELECT a.id AS account_id, w.channel FROM unnest($1::uuid[]) AS a (id) CROSS JOIN LATERAL (
        SELECT c.channel FROM roka_notices.choice c WHERE c.account_id = a.id AND c.kind = $2
        UNION SELECT d.channel FROM unnest($3::text[]) AS d (channel) WHERE NOT EXISTS (SELECT FROM roka_notices.chose WHERE account_id = a.id)) w ORDER BY w.channel";
    let chosen: Vec<WayOf> = db.all(sql, &[&accounts, &kind, &usual]).await?;
    let channels: Arc<Channels> = db.shared()?;
    let outside = db.shared::<Outside>()?.all_in(db).await?;
    let simulated = |channel: &dyn Channel| {
        let mut by = outside
            .iter()
            .filter(|one| Some(one.name) == channel.service());
        by.any(|one| one.simulated.is_some())
    };
    let mut all = Vec::with_capacity(accounts.len());
    for account in accounts {
        let mut his = Vec::new();
        for way in chosen.iter().filter(|way| way.account_id == *account) {
            if let Some(channel) = channels.ways.get(way.channel.as_str()) {
                his.push(WayTo {
                    name: way.channel.clone(),
                    reaches: channel.reaches(db, *account).await?,
                    simulated: simulated(channel.as_ref()),
                });
            }
        }
        all.push(his);
    }
    Ok(all)
}
