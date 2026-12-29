//! How the system is, for whoever looks after it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use jiff::{SignedDuration, Timestamp};
use roka_core::{Account, Id, Permission, Reader, Result, Schema, Scope};
use roka_notices::{WayTo, ways_to};
use roka_permissions::who_holds;
use roka_web::{Json, LOOK_AFTER_SYSTEM, Lookout};
use roka_words::{Text, To, Words};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    FIRST, LOOKED, Look, MEANS, NOTICE, SIGN_TO, Shown, WRONG, Watching, beside, looks, sign,
    troubles, weigh::Kept,
};

/// Looked at each minute, it has come to a stop after so long.
const STILL: SignedDuration = SignedDuration::from_mins(3);

#[derive(Serialize, Schema)]
#[schema(name = "SystemWatched")]
pub(crate) struct Watched {
    /// When it was last looked; none: not yet.
    looked_at: Option<Timestamp>,
    /// Nobody has looked for minutes, though it is done each minute: nothing that goes wrong now is told.
    stands_still: bool,
    things: Vec<Thing>,
    tells: Vec<Told>,
    sign: SignOfLife,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, roka_core::Choice)]
pub(crate) enum ThingState {
    Well,
    Wrong,
    /// There is nothing to be looked at, or it cannot be seen from here.
    Nothing,
    /// It could not be looked at the last time.
    Unseen,
    /// It was not looked at yet.
    NotYet,
}

#[derive(Serialize, Schema)]
#[schema(name = "ThingWatched")]
struct Thing {
    name: String,
    /// In the language of who asks, as all that is said here.
    called: String,
    state: ThingState,
    /// How it stands, or why there is nothing to be looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    now: Option<String>,
    /// The numbers in `now`, by name, for whoever draws them: `percent` that is left, `used` of `most`, `failed` of `all`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    figures: BTreeMap<String, f64>,
    /// Where there is more of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
    troubles: Vec<TroubleSeen>,
}

#[derive(Serialize, Schema)]
#[schema(name = "TroubleSeen")]
struct TroubleSeen {
    /// What sort of trouble it is, by the key of its words.
    kind: String,
    which: String,
    says: String,
    means: String,
    first: String,
    since: Timestamp,
    /// When somebody was told of it last; none: it is told once it has been so for some minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    told_at: Option<Timestamp>,
    /// It is not seen any more since then: it is told that all is well once it stays so.
    #[serde(skip_serializing_if = "Option::is_none")]
    calm_since: Option<Timestamp>,
    /// In the words of the program.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// It is the simulated side of a service outside that does not go well.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    simulated: bool,
}

/// Somebody who is told, in his inbox and by these ways.
#[derive(Serialize, Schema)]
#[schema(name = "WhoIsTold")]
struct Told {
    account_id: Id<Account>,
    ways: Vec<WayTo>,
    /// Of nothing but these; none: of all that has no others to be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    only: Option<Vec<String>>,
}

#[derive(Serialize, Schema)]
#[schema(name = "SignOfLife")]
struct SignOfLife {
    /// There is an address that hears it.
    is_set: bool,
    /// The address hears nothing: it is answered within the program.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    simulated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    went_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failing_since: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

pub(super) async fn show(db: Reader) -> Result<Json<Watched>> {
    db.require_everywhere(LOOK_AFTER_SYSTEM)?;
    db.watch(LOOKED);
    let watched = watched(&db).await?;
    if let Some(at) = watched.looked_at.filter(|_| !watched.stands_still) {
        db.holds_until(at + STILL + SignedDuration::from_secs(1));
    }
    Ok(Json(watched))
}

/// Something that is wrong now.
#[derive(Serialize, Schema)]
#[schema(name = "WrongNow")]
pub(super) struct Wrong {
    /// Which of the things that are watched it is of.
    name: String,
    kind: String,
    which: String,
    says: String,
    since: Timestamp,
    /// Somebody was told of it: it has been so for some minutes.
    told: bool,
    simulated: bool,
}

pub(super) async fn wrong(db: Reader) -> Result<Vec<Wrong>> {
    db.require_everywhere(LOOK_AFTER_SYSTEM)?;
    db.watch(WRONG);
    let mut all = troubles(&db).await?;
    all.retain(|one| one.over_at.is_none() && one.calm_at.is_none());
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let watching = db.shared::<Watching>()?.open(db.context()).await?;
    all.retain(|one| watching.iter().any(|it| it.name == one.name));
    let says = Says::of(&db).await?;
    let each = all.into_iter().map(|one| {
        let text: Text = serde_json::from_value(one.says)?;
        Ok(Wrong {
            kind: kind_of(&text),
            says: says.say(&text),
            name: one.name,
            which: one.which,
            since: one.since,
            told: one.told_at.is_some(),
            simulated: one.simulated,
        })
    });
    each.collect()
}

fn kind_of(text: &Text) -> String {
    match text {
        Text::Words { key, .. } => key.clone(),
        Text::Plain(_) => String::new(),
    }
}

struct Says {
    words: Arc<Words>,
    language: String,
    zone: roka_core::Zone,
}

impl Says {
    async fn of(db: &Reader) -> Result<Self> {
        let words: Arc<Words> = db.shared()?;
        Ok(Self {
            language: words.for_caller(db.caller()).to_owned(),
            zone: db.zone_here().await?,
            words,
        })
    }
    fn say(&self, text: &Text) -> String {
        let to = To {
            language: &self.language,
            zone: self.zone.clone(),
        };
        text.say(&self.words, to)
    }
    fn kept(&self, says: &Value) -> Result<String> {
        Ok(self.say(&serde_json::from_value(says.clone())?))
    }
}

async fn watched(db: &Reader) -> Result<Watched> {
    let says = Says::of(db).await?;
    let shown: Arc<Shown> = db.shared()?;
    let watching = db.shared::<Watching>()?.open(db.context()).await?;
    let (looks, troubles) = (looks(db).await?, troubles(db).await?);
    let looked_at = looks.iter().map(|one| one.at).max();
    let mut things = Vec::with_capacity(watching.len());
    for one in &watching {
        let look = looks.iter().find(|look| look.name == one.name);
        let its = troubles.iter().filter(|it| it.name == one.name);
        things.push(thing(&says, one, look, its, shown.link(one))?);
    }
    let sign = sign::last(db).await?;
    let is_set = db.setting(&SIGN_TO, None).await?.is_some();
    let (went_at, failing_since, why) = sign.map_or((None, None, None), |sign| {
        (sign.went, sign.failing, sign.why)
    });
    Ok(Watched {
        looked_at,
        stands_still: looked_at.is_some_and(|at| db.now().duration_since(at) > STILL),
        things,
        tells: tells(db, &says, &watching).await?,
        sign: SignOfLife {
            is_set,
            simulated: sign::is_simulated(db).await?,
            went_at,
            failing_since,
            why,
        },
    })
}

fn thing<'a>(
    says: &Says,
    lookout: &Lookout,
    look: Option<&Look>,
    troubles: impl Iterator<Item = &'a Kept>,
    link: Option<String>,
) -> Result<Thing> {
    let state = match look.map(|look| look.state.as_str()) {
        None => ThingState::NotYet,
        Some("well") => ThingState::Well,
        Some("wrong") => ThingState::Wrong,
        Some("nothing") => ThingState::Nothing,
        Some(_) => ThingState::Unseen,
    };
    let now = look.and_then(|look| look.says.as_ref());
    let seen = troubles.filter(|one| one.over_at.is_none()).map(|one| {
        let text: Text = serde_json::from_value(one.says.clone())?;
        Ok(TroubleSeen {
            kind: kind_of(&text),
            which: one.which.clone(),
            says: says.say(&text),
            means: says.say(&beside(&text, MEANS)),
            first: says.say(&beside(&text, FIRST)),
            since: one.since,
            told_at: one.told_at,
            calm_since: one.calm_at,
            why: one.why.clone(),
            simulated: one.simulated,
        })
    });
    Ok(Thing {
        name: lookout.name.to_owned(),
        called: says.say(&Text::words(lookout.name, json!({}))),
        state,
        now: now.map(|now| says.kept(now)).transpose()?,
        figures: now.map(figures).transpose()?.unwrap_or_default(),
        link,
        troubles: seen.collect::<Result<_>>()?,
    })
}

fn figures(says: &Value) -> Result<BTreeMap<String, f64>> {
    let Text::Words { with, .. } = serde_json::from_value(says.clone())? else {
        return Ok(BTreeMap::new());
    };
    let numbers = with.into_iter();
    Ok(numbers
        .filter_map(|(name, is)| is.as_f64().map(|is| (name, is)))
        .collect())
}

/// Who is told of what: whoever looks after the system, and those some things are for.
async fn tells(db: &Reader, says: &Says, all: &[Lookout]) -> Result<Vec<Told>> {
    let mut by: BTreeMap<&str, (Permission, Vec<String>)> = BTreeMap::new();
    for one in all {
        let to = one.told_to.unwrap_or(LOOK_AFTER_SYSTEM);
        let called = says.say(&Text::words(one.name, json!({})));
        by.entry(to.name).or_insert((to, Vec::new())).1.push(called);
    }
    let mut whom: BTreeMap<Id<Account>, Option<Vec<String>>> = BTreeMap::new();
    for (to, things) in by.into_values() {
        let of_all = to.name == LOOK_AFTER_SYSTEM.name;
        for account in who_holds(db, to, Scope::Everything).await? {
            let only = whom.entry(account).or_insert_with(|| Some(Vec::new()));
            if of_all {
                *only = None;
            } else if let Some(only) = only {
                only.extend(things.iter().cloned());
            }
        }
    }
    let accounts: Vec<Id<Account>> = whom.keys().copied().collect();
    let ways = ways_to(db, NOTICE, &accounts).await?;
    let each = whom.into_iter().zip(ways);
    let each = each.map(|((account_id, only), ways)| Told {
        account_id,
        ways,
        only,
    });
    Ok(each.collect())
}

/// The same for whoever sits at the machine, and whether something is wrong.
pub(crate) async fn said(db: &Reader) -> Result<(Vec<String>, bool)> {
    let all = watched(db).await?;
    let mut lines = Vec::new();
    lines.push(match all.looked_at {
        None => "--   nobody has looked yet".to_owned(),
        Some(at) if all.stands_still => {
            format!("--   nobody has looked since {at}: nothing that goes wrong is told")
        }
        Some(at) => format!("ok   looked at {at}"),
    });
    let mut wrong = all.stands_still;
    for one in &all.things {
        let mark = match one.state {
            ThingState::Well => "ok  ",
            ThingState::Wrong | ThingState::Unseen | ThingState::Nothing | ThingState::NotYet => {
                "--  "
            }
        };
        let now = one.now.as_ref().map(|now| format!(": {now}"));
        lines.push(format!("{mark} {}{}", one.called, now.unwrap_or_default()));
        for it in one.troubles.iter().filter(|it| it.calm_since.is_none()) {
            wrong = true;
            let why = it.why.as_ref().map(|why| format!("\n       ({why})"));
            lines.push(format!(
                "     {}{}\n       since {}. {} {}{}",
                if it.simulated { "(simulated) " } else { "" },
                it.says,
                it.since,
                it.means,
                it.first,
                why.unwrap_or_default()
            ));
        }
    }
    lines.push(match (all.sign.is_set, all.sign.went_at) {
        (true, _) if all.sign.simulated => "--   the sign of life is simulated: the address hears nothing, and should the program be gone altogether, nobody is told".to_owned(),
        (false, _) => "--   no sign of life is given (watch.sign_to): should the program be gone altogether, nobody is told".to_owned(),
        (true, Some(at)) => format!("ok   the last sign of life got through at {at}"),
        (true, None) => "--   no sign of life has got through yet".to_owned(),
    });
    let ways = all.tells.iter().flat_map(|one| &one.ways);
    let simulated: BTreeSet<&str> = ways
        .filter(|way| way.simulated)
        .map(|way| way.name.as_str())
        .collect();
    for way in simulated {
        lines.push(format!(
            "--   {way} is simulated: nobody is told by it, only in the system itself"
        ));
    }
    if all.tells.is_empty() {
        lines.push(format!(
            "--   nobody is told: nobody holds {}",
            LOOK_AFTER_SYSTEM.name
        ));
    }
    Ok((lines, wrong))
}
