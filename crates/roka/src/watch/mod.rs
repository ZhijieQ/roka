//! The system watches itself: once a minute one instance looks whether all is as it should be. Whoever looks after the system is told
//! when something is not, once a day at most, and once more when it is well again; and a site outside hears that the program lives.

mod seen;
mod sign;
mod things;
mod weigh;

use std::{
    collections::{BTreeMap, BTreeSet},
    panic::AssertUnwindSafe,
    sync::Arc,
    time::Duration,
};

use futures_util::{FutureExt as _, StreamExt as _, stream};
use jiff::{SignedDuration, Timestamp};
use roka_core::{
    Account, AtWork, Context, Due, Id, Reader, Record, Result, Round, Scope, Setting, SettingGroup,
    Topic, Tx,
};
use roka_notices::{Channels, Notice, Notify as _};
use roka_permissions::who_holds;
use roka_web::{Answered, Found, Glance, LOOK_AFTER_SYSTEM, Lookout, Module, Said, Trouble, get};
use roka_words::{Text, Words};
use serde_json::{Value, json};

pub(crate) use seen::said;
pub(crate) use sign::{SERVICE as SIGN, goes_to as sign_goes_to};
use weigh::{Kept, Plan, Seen, Tell};

const ROUND: &str = "watch.look";
const NOTICE: &str = "roka.watch";
/// Told once a round is over, and when something is wrong that was not, or is no more.
const LOOKED: &str = "roka.watch.looked";
const WRONG: &str = "roka.watch.wrong";
/// The heap the settings of what is watched stand in; those of a lookout of your own go there too.
pub const WATCHING: SettingGroup = SettingGroup::new("watch", "Watching the system")
    .always("who runs the system is told what is wrong whatever may be done to it");
const MINUTE: Duration = Duration::from_mins(1);
/// A look that takes longer is broken off.
const WITHIN: Duration = Duration::from_secs(10);
/// So many looks at once: each holds a connection.
const AT_ONCE: usize = 3;
/// What cannot be looked at for so long is told as if it were wrong.
const BLIND: Duration = Duration::from_mins(5);
/// The word by which it is known among the troubles of a thing that it cannot be looked at.
const UNSEEN: &str = "?";
/// How often each instance writes down how many requests it answered.
const COUNTED: Duration = Duration::from_secs(20);

pub const DISK_LEFT: Setting<i64> = Setting::new(
    "watch.disk_left",
    "Told when less than this is left on a disk, in percent",
    || 15,
)
.least(1)
.most(90)
.for_all()
.in_group(WATCHING);
pub const DISK_DAYS: Setting<i64> = Setting::new(
    "watch.disk_days",
    "Told when a disk is full within so many days, as it fills now",
    || 14,
)
.least(1)
.most(365)
.for_all()
.in_group(WATCHING);
pub const WAITS: Setting<i64> = Setting::new(
    "watch.waits",
    "Told when what is due has waited for so many minutes",
    || 10,
)
.least(5)
.most(1440)
.for_all()
.in_group(WATCHING);
pub const CONNECTIONS: Setting<i64> = Setting::new(
    "watch.connections",
    "Told when so much of the connections of the database is used, in percent",
    || 80,
)
.least(10)
.most(100)
.for_all()
.in_group(WATCHING);
pub const TRANSACTION: Setting<i64> = Setting::new(
    "watch.transaction",
    "Told when a transaction is open for so many minutes",
    || 10,
)
.least(1)
.most(1440)
.for_all()
.in_group(WATCHING);
pub const REPLICA: Setting<i64> = Setting::new(
    "watch.replica",
    "Told when the copy of the database is so many seconds behind",
    || 60,
)
.least(5)
.most(86_400)
.for_all()
.in_group(WATCHING);
pub const ENDS: Setting<i64> = Setting::new(
    "watch.ends",
    "Told so many days before a certificate or a credential ends",
    || 30,
)
.least(1)
.most(365)
.for_all()
.in_group(WATCHING);
pub const ERRORS_SHARE: Setting<i64> = Setting::new(
    "watch.errors_share",
    "Told when more than this of the requests of five minutes went wrong, in percent",
    || 1,
)
.least(1)
.most(100)
.for_all()
.in_group(WATCHING);
pub const ERRORS_LEAST: Setting<i64> =
    Setting::new("watch.errors_least", "And no fewer than so many", || 20)
        .least(1)
        .most(100_000)
        .for_all()
        .in_group(WATCHING);
/// Asked once a minute, so that whoever keeps it tells when the program is gone altogether; none: nobody would.
pub const SIGN_TO: Setting<Option<String>> = Setting::new(
    "watch.sign_to",
    "The address that hears each minute that the system lives",
    || None,
)
.fits(|to| {
    to.as_ref().is_none_or(|to: &String| {
        (to.starts_with("https://") || to.starts_with("http://"))
            && to.len() <= 2000
            && !to.contains(char::is_whitespace)
    })
})
.for_all()
.in_group(WATCHING);

/// All that is watched, in the order it is shown, each with its module.
pub(crate) struct Watching(pub Vec<(&'static str, Lookout)>);

impl Watching {
    /// Those of the modules that are not closed.
    async fn open(&self, cx: &Context) -> Result<Vec<Lookout>> {
        let within = cx.within().await?;
        let open = self.0.iter();
        let open = open.filter(|(module, _)| within.lets(module, true).is_ok());
        Ok(open.map(|(_, one)| one.clone()).collect())
    }
}

/// Where the pages of the system show how it is, and where they show more of some of what is watched ([`crate::App::troubles_at`]).
#[derive(Clone, Default)]
pub(crate) struct Shown {
    pub at: Option<String>,
    pub of: BTreeMap<&'static str, String>,
}

impl Shown {
    fn link(&self, lookout: &Lookout) -> Option<String> {
        let own = lookout.shown_at.map(str::to_owned);
        let said = self.of.get(lookout.name).cloned();
        said.or(own).or_else(|| self.at.clone())
    }
}

pub(crate) fn module() -> Module {
    let module = Module::new("watch")
        .permissions(&[LOOK_AFTER_SYSTEM])
        .setting(&DISK_LEFT)
        .setting(&DISK_DAYS)
        .setting(&WAITS)
        .setting(&CONNECTIONS)
        .setting(&TRANSACTION)
        .setting(&REPLICA)
        .setting(&ENDS)
        .setting(&ERRORS_SHARE)
        .setting(&ERRORS_LEAST)
        .setting(&SIGN_TO)
        .notices(&[NOTICE])
        .topics(&[LOOKED, WRONG])
        .glance(Glance::new("watch.wrong", LOOK_AFTER_SYSTEM, seen::wrong))
        .round(
            Round::every(MINUTE, ROUND, round)
                .never_waits("without it nobody is told of anything that goes wrong"),
        )
        .routes([get("/api/watch", LOOK_AFTER_SYSTEM, seen::show).live()]);
    things::all().into_iter().fold(module, Module::looks_out)
}

/// Whoever looks after the system is told by mail too, where the system does not say otherwise.
pub(crate) fn by_mail(defaults: &mut roka_notices::Defaults) {
    defaults.ways.entry(NOTICE).or_insert_with(|| vec!["mail"]);
}

/// What the words lack of what is watched: its name, and of each trouble what is wrong, what that means and what is to be done first.
pub(crate) fn wordless(watching: &Watching, words: &Words) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut names = BTreeSet::new();
    for (_, one) in &watching.0 {
        if !names.insert(one.name) {
            wrong.push(format!("{} is watched twice", one.name));
        }
        let of_troubles = one
            .troubles
            .iter()
            .flat_map(|key| ["", MEANS, FIRST].map(|part| format!("{key}{part}")));
        for key in [one.name.to_owned()].into_iter().chain(of_troubles) {
            let lacks = words.lacking(&key);
            if !words.knows_key(&key) {
                wrong.push(format!(
                    "{} is watched, and {key} has no text: App::words",
                    one.name
                ));
            } else if !lacks.is_empty() {
                let lacks = lacks.join(", ");
                wrong.push(format!(
                    "{} is watched, and {key} has no text in {lacks}: App::words",
                    one.name
                ));
            }
        }
    }
    wrong
}

const MEANS: &str = ".means";
const FIRST: &str = ".first";

/// The text beside that of a trouble: what it means, or what is to be done first.
fn beside(says: &Text, part: &str) -> Text {
    match says {
        Text::Words { key, with } => Text::Words {
            key: format!("{key}{part}"),
            with: with.clone(),
        },
        Text::Plain(_) => says.clone(),
    }
}

fn text(said: &Said) -> Text {
    Text::words(said.key, said.with.clone())
}

/// A look at one thing, that came to this or was not to be had.
struct Looked {
    lookout: Lookout,
    found: std::result::Result<Found, String>,
}

async fn look_at(lookout: Lookout, at: AtWork) -> Looked {
    let look = AssertUnwindSafe(lookout.look(at)).catch_unwind();
    let found = match tokio::time::timeout(WITHIN, look).await {
        Ok(Ok(found)) => found.map_err(|error| error.to_string()),
        Ok(Err(_)) => Err("it panicked".to_owned()),
        Err(_) => Err("it took too long".to_owned()),
    };
    if let Err(why) = &found {
        tracing::warn!(what = lookout.name, why, "this cannot be looked at");
    }
    Looked { lookout, found }
}

async fn round(due: Due) -> Result<()> {
    let cx = due.context();
    count(cx).await?;
    let watching = due.shared::<Watching>()?.open(cx).await?;
    let before = last_looks(&due.read().await?).await?;
    let now = cx.now();
    let is_time = |one: &&Lookout| {
        one.every <= MINUTE
            || before.get(one.name).is_none_or(|last| {
                let slack = MINUTE / 2;
                last.unseen
                    || now.duration_since(last.at) + slack.try_into().unwrap_or_default()
                        >= SignedDuration::try_from(one.every).unwrap_or_default()
            })
    };
    let looks = watching.iter().filter(is_time);
    let looks: Vec<_> = looks
        .map(|one| look_at(one.clone(), AtWork::clone(&due)))
        .collect();
    let looked: Arc<Vec<Looked>> = Arc::new(
        stream::iter(looks)
            .buffer_unordered(AT_ONCE)
            .collect()
            .await,
    );
    write_looks(cx, &looked).await?;
    settle(&due, &looked).await?;
    forget(cx, &watching).await?;
    let gave = sign::give(&due).await;
    cx.events.tell([Topic::new(LOOKED)]);
    gave
}

/// How one thing was when it was last looked at.
struct LastLook {
    at: Timestamp,
    unseen: bool,
}

#[derive(Record)]
struct Look {
    name: String,
    at: Timestamp,
    state: String,
    says: Option<Value>,
}

async fn looks(db: &Reader) -> Result<Vec<Look>> {
    db.all("SELECT name, at, state, says FROM roka.watched", &[])
        .await
}

async fn last_looks(db: &Reader) -> Result<BTreeMap<String, LastLook>> {
    let all = looks(db).await?.into_iter().map(|one| {
        let last = LastLook {
            at: one.at,
            unseen: one.state == "unseen",
        };
        (one.name, last)
    });
    Ok(all.collect())
}

async fn write_looks(cx: &Context, looked: &[Looked]) -> Result<()> {
    let rows = looked.iter().map(|one| {
        let (state, says) = match &one.found {
            Ok(Found::Well(said)) => ("well", said.as_ref()),
            Ok(Found::Nothing(why)) => ("nothing", Some(why)),
            Ok(Found::Wrong(_)) => ("wrong", None),
            Err(_) => ("unseen", None),
        };
        json!({"name": one.lookout.name, "at": cx.now(), "state": state, "says": says.map(text)})
    });
    let sql = "INSERT INTO roka.watched SELECT * FROM jsonb_populate_recordset(NULL::roka.watched, $1) ON CONFLICT (name) DO UPDATE SET at = excluded.at, state = excluded.state, says = excluded.says";
    let rows = Value::Array(rows.collect());
    cx.write.get().await?.execute(sql, &[&rows]).await?;
    Ok(())
}

/// Writes down what is wrong and what is so no more, and tells of it.
async fn settle(due: &Due, looked: &Arc<Vec<Looked>>) -> Result<()> {
    let cx = due.context();
    let plan = planned(&due.read().await?, looked, cx.now()).await?;
    if plan.tells.is_empty() {
        let db = cx.write.get().await?;
        if !plan.kept.is_empty() {
            db.execute(KEEP, &[&serde_json::to_value(&plan.kept)?])
                .await?;
        }
        if !plan.gone.is_empty() {
            let (names, which) = plan.gone_by();
            db.execute(LET_GO, &[&names, &which]).await?;
        }
        if !plan.kept.is_empty() || !plan.gone.is_empty() {
            cx.events.tell([Topic::new(WRONG)]);
        }
        return Ok(());
    }
    let looked = looked.clone();
    due.transaction(move |tx| tell(tx, looked.clone())).await?;
    for tell in &plan.tells {
        let one = tell.of();
        match tell {
            Tell::Wrong(_) => {
                tracing::warn!(what = one.name, which = one.which, why = one.why, says = %one.says, "something is wrong with the system")
            }
            Tell::Over(_) => {
                tracing::info!(what = one.name, which = one.which, "this is well again")
            }
        }
    }
    Ok(())
}

/// Should two instances look at once, the later finds what the earlier has told already.
async fn tell(tx: Tx, looked: Arc<Vec<Looked>>) -> Result<()> {
    tx.one_at_a_time(ROUND).await?;
    let plan = planned(&tx, &looked, tx.now()).await?;
    if !plan.kept.is_empty() {
        tx.execute(KEEP, &[&serde_json::to_value(&plan.kept)?])
            .await?;
    }
    if !plan.gone.is_empty() {
        let (names, which) = plan.gone_by();
        tx.execute(LET_GO, &[&names, &which]).await?;
    }
    tx.changed(WRONG);
    let shown: Arc<Shown> = tx.shared()?;
    let mut whom: BTreeMap<&str, Vec<Id<Account>>> = BTreeMap::new();
    for tell in &plan.tells {
        let one = tell.of();
        let lookout = looked.iter().find(|it| it.lookout.name == one.name);
        let to = lookout.and_then(|it| it.lookout.told_to);
        let to = to.unwrap_or(LOOK_AFTER_SYSTEM);
        if !whom.contains_key(to.name) {
            let all = who_holds(&tx, to, Scope::Everything).await?;
            if all.is_empty() {
                tracing::warn!(
                    right = to.name,
                    "nobody holds what it takes to be told that something is wrong"
                );
            }
            whom.insert(to.name, all);
        }
        let mut notice = Notice::new(NOTICE, words_of(tell)?);
        notice.link = lookout.and_then(|it| shown.link(&it.lookout));
        tx.notify_all(whom.get(to.name).map_or(&[], Vec::as_slice), notice)?;
    }
    Ok(())
}

fn words_of(tell: &Tell) -> Result<Text> {
    let one = tell.of();
    let what: Text = serde_json::from_value(one.says.clone())?;
    let marked = match one.simulated {
        true => Text::words("roka.watch.simulated", json!({"what": Text::within(&what)})),
        false => what.clone(),
    };
    let key = match tell {
        Tell::Wrong(_) => "roka.watch.wrong",
        Tell::Over(_) => "roka.watch.over",
    };
    let with = json!({
        "what": Text::within(&marked),
        "since": Text::moment(one.since),
        "means": Text::within(&beside(&what, MEANS)),
        "first": Text::within(&beside(&what, FIRST)),
    });
    Ok(Text::words(key, with))
}

const KEEP: &str = "INSERT INTO roka.trouble SELECT * FROM jsonb_populate_recordset(NULL::roka.trouble, $1) ON CONFLICT (name, which) DO UPDATE SET says = excluded.says, why = excluded.why, since = excluded.since, first = excluded.first, told_at = excluded.told_at, calm_at = excluded.calm_at, over_at = excluded.over_at, again = excluded.again, unsaid = excluded.unsaid, simulated = excluded.simulated, anew = excluded.anew";
const LET_GO: &str = "DELETE FROM roka.trouble t USING unnest($1::text[], $2::text[]) AS g (name, which) WHERE t.name = g.name AND t.which = g.which";

async fn troubles(db: &Reader) -> Result<Vec<Kept>> {
    let sql = "SELECT name, which, says, why, since, first, told_at, calm_at, over_at, again, unsaid, simulated, anew FROM roka.trouble ORDER BY since, name, which";
    db.all(sql, &[]).await
}

/// What becomes of the troubles that are known, by what was seen now.
async fn planned(db: &Reader, looked: &[Looked], now: Timestamp) -> Result<Plan> {
    let known = troubles(db).await?;
    let mut plan = Plan::default();
    for one in looked {
        let name = one.lookout.name;
        let its = known.iter().filter(|it| it.name == name);
        match &one.found {
            Ok(Found::Nothing(_)) => plan.let_go(its),
            Ok(Found::Well(_)) => plan.weigh(name, its, &[], now),
            Ok(Found::Wrong(all)) => {
                let all: Vec<Seen> = all.iter().map(seen_now).collect::<Result<_>>()?;
                plan.weigh(name, its, &all, now);
            }
            // What was wrong before stays as it was: nothing is known of it.
            Err(why) => {
                let unseen = Trouble::new("roka.watch.unseen")
                    .which(UNSEEN)
                    .with(json!({"what": Text::within(&Text::words(name, json!({})))}))
                    .once_it_lasts(BLIND)
                    .why(why);
                plan.weigh(
                    name,
                    its.filter(|it| it.which == UNSEEN),
                    &[seen_now(&unseen)?],
                    now,
                );
            }
        }
    }
    Ok(plan)
}

fn seen_now(trouble: &Trouble) -> Result<Seen> {
    Ok(Seen {
        which: trouble.which.clone(),
        says: serde_json::to_value(text(&trouble.says))?,
        why: trouble.why.clone(),
        since: trouble.since,
        lasts: trouble.lasts.try_into().unwrap_or(SignedDuration::MAX),
        unsaid: trouble.ends_unsaid,
        simulated: trouble.simulated,
    })
}

pub(crate) async fn told_anew(tx: &Tx, service: &str) -> Result<()> {
    let channels: Arc<Channels> = tx.shared()?;
    let mut ways = channels.ways.values();
    if ways.any(|way| way.service() == Some(service)) {
        let sql = "UPDATE roka.trouble SET anew = true WHERE told_at IS NOT NULL AND over_at IS NULL AND NOT anew";
        tx.execute(sql, &[]).await?;
    }
    Ok(())
}

/// What is watched no more, since another version runs or its module is closed, leaves nothing behind.
async fn forget(cx: &Context, watching: &[Lookout]) -> Result<()> {
    let names: Vec<&str> = watching.iter().map(|one| one.name).collect();
    let db = cx.write.get().await?;
    for table in ["roka.watched", "roka.trouble"] {
        let sql = format!("DELETE FROM {table} WHERE name <> ALL ($1)");
        db.execute(&sql, &[&names]).await?;
    }
    Ok(())
}

/// Writes down how many requests this instance answered since it did so last.
async fn count(cx: &Context) -> Result<()> {
    let (all, failed) = cx.shared::<Answered>()?.take();
    if all > 0 {
        let sql = "INSERT INTO roka.answered (at, n, failed) VALUES ($1, $2, $3)";
        let db = cx.write.get().await?;
        db.execute(sql, &[&cx.now(), &i64::from(all), &i64::from(failed)])
            .await?;
    }
    Ok(())
}

/// Every instance writes down what it answered, whichever of them looks.
pub(crate) async fn counts(cx: Context) {
    loop {
        tokio::time::sleep(COUNTED).await;
        if let Err(error) = count(&cx).await {
            tracing::warn!(%error, "how many requests were answered is not written down");
        }
    }
}
