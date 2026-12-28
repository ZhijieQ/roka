//! What people are reminded of for as long as it is so ([`roka_web::Reminder`]): in the list of each, worked out when he asks for it,
//! and outside of the system by the ways he chose for a notice of that sort.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use jiff::Timestamp;
use roka_core::{
    Account, Action, Caller, CallersOf, Context, Due, Id, Params, Reader, Record, Result, Schema,
    Topic, Tx, Within,
};
use roka_tasks::{Enqueue as _, Length};
use roka_web::{Condition, InParts, Json, Reminding, ToSay};
use roka_words::{Text, To, Words};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    Channels, Defaults, Shown,
    out::{Names, Out, names},
};

/// All that the modules remind of (`Module::reminder`).
#[derive(Default)]
pub struct Reminders(pub Vec<Reminding>);

impl Reminders {
    pub(crate) fn of(&self, kind: &str) -> Option<&Reminding> {
        self.0.iter().find(|one| one.name == kind)
    }
}

/// What changes when something begins to hold, holds no more, or is for others too: each reminder by its name.
pub(crate) const STANDING: &str = "reminders";

fn standing(one: &Reminding) -> Topic {
    Topic::new(format!("{STANDING}/{}", one.name))
}
/// So many of one sort are in his list, no more.
const MOST: usize = 100;
/// So many records are told of in one go.
const TOGETHER: i64 = 500;

/// Something he is reminded of, as he sees it.
#[derive(Clone, Serialize, Schema)]
#[schema(name = "ReminderShown")]
pub(crate) struct Reminded {
    /// Of what sort.
    kind: String,
    /// The record it is about.
    record_id: Uuid,
    /// In his language.
    text: String,
    link: Option<String>,
    /// Since when it is so.
    since: Timestamp,
}

#[derive(Serialize, Schema)]
#[schema(name = "RemindersShown")]
pub(crate) struct List {
    /// What has waited longest first, a hundred of a sort at most.
    data: Vec<Reminded>,
    /// Whether there are more than these.
    more: bool,
}

#[derive(Record)]
struct Since {
    id: Uuid,
    since: Option<Timestamp>,
}

/// Which records he is reminded of by it now, those that have waited longest first: all, or of these.
async fn his(db: &Reader, one: &Reminding, of: Option<&[Uuid]>) -> Result<Vec<Since>> {
    let mut params = Params::default();
    let who = one.asks(db, Condition::Who, &mut params)?;
    let later = one.asks(db, Condition::Later, &mut params)?;
    if who.is_of_none() && later.is_of_none() {
        return Ok(Vec::new());
    }
    // Of what can never be for him nothing is watched either: only when he may do something else is it asked again.
    db.watch(standing(one));
    db.watch(Topic::new(one.kind));
    let holds = one.asks(db, Condition::Holds, &mut params)?;
    let (name, now) = (params.add(one.name), params.add(db.now()));
    let (these, most) = match of {
        Some(of) => (
            format!("AND {}.id = ANY ({})", one.table, params.add(of.to_vec())),
            of.len(),
        ),
        None => (String::new(), MOST + 1),
    };
    let sql = format!(
        "SELECT {table}.id, s.since FROM {table} LEFT JOIN roka_notices.standing s ON s.reminder = {name} AND s.record_id = {table}.id
         WHERE {{visible:{kind}}} AND {{rule:holds}} AND ({{rule:who}} OR s.raises_at <= {now} AND {{rule:later}}) {these}
         ORDER BY s.since, {table}.id LIMIT {most}",
        table = one.table,
        kind = one.kind,
    );
    let rules = [("holds", &holds), ("who", &who), ("later", &later)];
    let with: Vec<_> = params.refs().collect();
    db.all_ruled(&sql, &rules, &with).await
}

/// What is said of one, and where he does it.
pub(crate) type Said = (Value, Option<String>);

/// What is said of those of these he is still reminded of, as he is and as they are now, by their ids; and what is called how that these
/// name.
pub(crate) async fn still(
    cx: &Context,
    him: &Caller,
    one: &Reminding,
    of: &[Uuid],
) -> Result<(BTreeMap<Uuid, Said>, Names)> {
    let db = Reader::begin(cx, him.clone(), Action::new(REMIND)).await?;
    let ids = his(&db, one, Some(of)).await?;
    let ids = ids.into_iter().map(|one| one.id).collect();
    let said = said(&db, one, ids).await?;
    let names = names(&db, said.iter().map(|(_, (said, _))| said)).await?;
    Ok((said.into_iter().collect(), names))
}

async fn said(db: &Reader, one: &Reminding, ids: Vec<Uuid>) -> Result<Vec<(Uuid, Said)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let each = one.says(db, ids).await?.into_iter().map(|it| {
        let said = serde_json::to_value(text(db, one, it.with)?)?;
        Ok((it.id, (said, it.link)))
    });
    each.collect()
}

fn text(db: &Reader, one: &Reminding, with: Value) -> Result<Text> {
    let text = Text::words(one.name, with);
    if db.context().strict {
        text.is_whole(&*db.shared::<Words>()?)?;
    }
    Ok(text)
}

/// What he has of one reminder, and what that hangs on.
struct Sort {
    name: &'static str,
    said: Vec<Reminded>,
    more: bool,
    watched: BTreeSet<Topic>,
}

/// Its module is closed: nobody is reminded of what he could not go to.
fn is_closed(reminder: &str, within: &Within) -> bool {
    let module = reminder.split('.').next().unwrap_or_default();
    within.lets(module, true).is_err()
}

/// All that he is reminded of now. Sent again live when any of it changes, and then only the reminders that hang on that are asked for
/// again: there may be hundreds, and most have nothing for him.
pub(crate) async fn mine(parts: InParts) -> Result<Json<List>> {
    let db = parts.0.reader().await?;
    db.account()?;
    let mut sorts = parts.before(|sort: &Sort| &sort.watched);
    let reminders = db.shared::<Reminders>()?;
    let within = db.within().await?;
    sorts.retain(|sort| !is_closed(sort.name, &within));
    let words: Arc<Words> = db.shared()?;
    let mut to = None;
    for one in &reminders.0 {
        if is_closed(one.name, &within) || sorts.iter().any(|sort| sort.name == one.name) {
            continue;
        }
        let (came, watched) = db.watched_by(of_one(&db, one, &words, &mut to)).await;
        let (said, more) = came?;
        sorts.push(Sort {
            name: one.name,
            said,
            more,
            watched,
        });
    }
    parts.watch(db.hangs_on()?);
    parts.watch(sorts.iter().flat_map(|sort| sort.watched.iter().cloned()));
    let mut data: Vec<_> = sorts.iter().flat_map(|sort| sort.said.clone()).collect();
    data.sort_by_key(|one| (one.since, one.record_id));
    let more = sorts.iter().any(|sort| sort.more);
    parts.keeps(sorts);
    Ok(Json(List { data, more }))
}

/// What he has of this one, and whether there is more. `to`: how it is said to him, once anything is.
async fn of_one<'a>(
    db: &'a Reader,
    one: &Reminding,
    words: &'a Words,
    to: &mut Option<To<'a>>,
) -> Result<(Vec<Reminded>, bool)> {
    let mut all = his(db, one, None).await?;
    let more = all.len() > MOST;
    all.truncate(MOST);
    if all.is_empty() {
        return Ok((Vec::new(), more));
    }
    let to = match to {
        Some(to) => to,
        None => to.insert(To {
            language: words.for_caller(db.caller()),
            zone: db.zone_here().await?,
        }),
    };
    let ids = all.iter().map(|one| one.id).collect();
    let mut data = Vec::with_capacity(all.len());
    let mut texts = Vec::with_capacity(all.len());
    for ToSay { id, with, link } in one.says(db, ids).await? {
        texts.push((id, text(db, one, with)?, link));
    }
    let named = texts.iter().flat_map(|(_, text, _)| text.names());
    let named = db.called(named).await?;
    for (id, text, link) in texts {
        let since = all.iter().find(|one| one.id == id);
        data.push(Reminded {
            kind: one.name.to_owned(),
            record_id: id,
            text: text.with_names(&named).say(words, to.clone()),
            link,
            // Not looked at by the round yet: since just now.
            since: since.and_then(|one| one.since).unwrap_or(db.now()),
        });
    }
    Ok((data, more))
}

/// The round that looks what holds.
pub(crate) const REMIND: &str = "notices.remind";

/// Notes what holds since when, lets go of what does not any more, and tells outside of the system what is to be told there. One that
/// goes wrong leaves the others as they are.
pub(crate) async fn remind(due: Due) -> Result<()> {
    let mut wrong = Ok(());
    let within = due.context().within().await?;
    for one in &due.shared::<Reminders>()?.0 {
        if is_closed(one.name, &within) {
            continue;
        }
        let done = async {
            note(&due, one).await?;
            while tell(&due, one).await? {}
            Ok(())
        };
        if let Err(error) = done.await {
            if wrong.is_ok() {
                wrong = Err(error);
            } else {
                tracing::error!(reminder = one.name, ?error, "a reminder went wrong");
            }
        }
    }
    wrong
}

/// One that has begun to hold, or holds no more.
#[derive(Record)]
struct Turned {
    record_id: Uuid,
    holds: bool,
}

async fn note(due: &Due, one: &Reminding) -> Result<()> {
    due.transaction(|tx| async move {
        let mut params = Params::default();
        let holds = one.asks(&tx, Condition::Holds, &mut params)?;
        let name = params.add(one.name);
        let sql = format!(
            "SELECT s.record_id, false AS holds FROM roka_notices.standing s WHERE s.reminder = {name} AND NOT EXISTS (SELECT FROM {table} WHERE {table}.id = s.record_id AND ({holds}))
             UNION ALL SELECT {table}.id, true FROM {table} WHERE ({holds}) AND NOT EXISTS (SELECT FROM roka_notices.standing s WHERE s.reminder = {name} AND s.record_id = {table}.id)",
            table = one.table,
        );
        let with: Vec<_> = params.refs().collect();
        let whole = tx.unchecked("since when it holds is noted by its id alone, whoever sees it");
        let turned: Vec<Turned> = whole.all(&sql, &with).await?;
        if turned.is_empty() {
            return Ok(());
        }
        let (new, gone): (Vec<_>, Vec<_>) = turned.into_iter().partition(|one| one.holds);
        let ids = |all: Vec<Turned>| all.into_iter().map(|one| one.record_id).collect::<Vec<_>>();
        let raises = match one.after {
            Some(long) if !new.is_empty() => Some(long.after(&tx, tx.now()).await?),
            _ => None,
        };
        tx.execute(
            "DELETE FROM roka_notices.standing WHERE reminder = $1 AND record_id = ANY ($2)",
            &[&one.name, &ids(gone)],
        )
        .await?;
        tx.execute(
            "INSERT INTO roka_notices.standing (reminder, record_id, since, raises_at) SELECT $1, id, $3, $4 FROM unnest($2::uuid[]) AS t (id)",
            &[&one.name, &ids(new), &tx.now(), &raises],
        )
        .await?;
        tx.changed(standing(one));
        Ok(())
    })
    .await
}

/// One that is to be told outside.
#[derive(Record)]
struct ToTell {
    record_id: Uuid,
    since: Timestamp,
    again_at: Option<Timestamp>,
    /// To all it is for; else it is for others too since it was told last, and to these alone.
    to_all: bool,
    raised: bool,
}

/// Tells outside what is to be told there, so many at a time. False: that was all.
async fn tell(due: &Due, one: &Reminding) -> Result<bool> {
    let (all, whom) = {
        let db = due.read().await?;
        let all: Vec<ToTell> = db
            .all(
                "SELECT record_id, since, again_at, told_at IS NULL OR coalesce(again_at <= $2, false) AS to_all, coalesce(raises_at <= $2, false) AS raised FROM roka_notices.standing
                 WHERE reminder = $1 AND (told_at IS NULL OR again_at <= $2 OR raises_at <= $2 AND told_at < raises_at) ORDER BY since, record_id LIMIT $3",
                &[&one.name, &db.now(), &TOGETHER],
            )
            .await?;
        if all.is_empty() {
            return Ok(false);
        }
        let whom = whom(&db, one, &all).await?;
        (all, whom)
    };
    let mut to_say = Vec::new();
    for him in whom {
        let Some(account) = him.account else {
            continue;
        };
        let db = Reader::begin(due.context(), him, Action::new(REMIND)).await?;
        let each = said(&db, one, told_now(&db, one, &all).await?).await?;
        if !each.is_empty() {
            to_say.push((account, each));
        }
    }
    let (all, to_say) = (&all, &to_say);
    due.transaction(|tx| async move {
        for (account, each) in to_say {
            send(&tx, one, *account, each).await?;
        }
        let ids: Vec<Uuid> = all.iter().map(|one| one.record_id).collect();
        let again = match one.again {
            Some(every) => again(&tx, every, all).await?,
            None => vec![None; ids.len()],
        };
        tx.execute(
            "UPDATE roka_notices.standing s SET told_at = $4, again_at = t.again_at FROM unnest($2::uuid[], $3::timestamptz[]) AS t (id, again_at) WHERE s.reminder = $1 AND s.record_id = t.id",
            &[&one.name, &ids, &again, &tx.now()],
        )
        .await?;
        if all.iter().any(|one| one.raised) {
            tx.changed(standing(one));
        }
        Ok(())
    })
    .await?;
    Ok(true)
}

/// When each is to be told again: so long after it was to be told last, not after it was, which is up to a minute later each time. So
/// "every day" and "after three days for others too" come to one moment, and all are told once. Where only others were told of it, it
/// stays as it was for those who were told before.
async fn again(tx: &Tx, every: Length, all: &[ToTell]) -> Result<Vec<Option<Timestamp>>> {
    // Those that began together are told together: mostly there are few moments.
    let mut next = BTreeMap::new();
    let mut each = Vec::with_capacity(all.len());
    for one in all {
        if !one.to_all {
            each.push(one.again_at);
            continue;
        }
        let from = one.again_at.unwrap_or(one.since);
        let at = if let Some(at) = next.get(&from) {
            *at
        } else {
            let mut at = every.after(tx, from).await?;
            // The system was down for longer: once is enough for all that was missed.
            if at <= tx.now() {
                at = every.after(tx, tx.now()).await?;
            }
            next.insert(from, at);
            at
        };
        each.push(Some(at));
    }
    Ok(each)
}

/// Whom any of these might be for, of those who are told outside of this sort of thing at all, with what each holds.
async fn whom(db: &Reader, one: &Reminding, all: &[ToTell]) -> Result<Vec<Caller>> {
    let channels: Arc<Channels> = db.shared()?;
    let ways: Vec<&str> = channels.ways.keys().copied().collect();
    let usual = db.shared::<Defaults>().map(|d| d.of(one.name));
    let usual = usual.is_ok_and(|usual| usual.iter().any(|way| ways.contains(&way.as_str())));
    if ways.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = all.iter().map(|one| one.record_id).collect();
    let callers: Arc<CallersOf> = db.shared()?;
    let mut whom = callers
        .0
        .who_might(db, &one.permissions, one.kind, &ids)
        .await?;
    if !one.owners.is_empty() {
        let each = one.owners.iter().map(|column| {
            let table = one.table;
            format!(
                "SELECT {column} AS id FROM {table} WHERE id = ANY ($1) AND {column} IS NOT NULL"
            )
        });
        let each = each.collect::<Vec<_>>().join(" UNION ");
        let sql = format!("SELECT ARRAY({each})");
        let whole = db.unchecked("whose it is: what he is told of it is asked as he himself then");
        let owners: Vec<Id<Account>> = whole.scalar(&sql, &[&ids]).await?;
        let there: BTreeSet<_> = whom.iter().filter_map(|one| one.account).collect();
        let owners: Vec<_> = owners
            .into_iter()
            .filter(|id| !there.contains(id))
            .collect();
        whom.extend(callers.0.callers(db, &owners).await?);
    }
    let accounts: Vec<Id<Account>> = whom.iter().filter_map(|one| one.account).collect();
    let wants: Vec<Id<Account>> = db
        .scalar(
            "SELECT ARRAY(SELECT a.id FROM roka_accounts.account a WHERE a.id = ANY ($1) AND a.state = 'active' AND a.kind = 'person' AND (
               EXISTS (SELECT FROM roka_notices.choice c WHERE c.account_id = a.id AND c.kind = $2 AND c.channel = ANY ($3))
               OR $4 AND NOT EXISTS (SELECT FROM roka_notices.chose c WHERE c.account_id = a.id)))",
            &[&accounts, &one.name, &ways, &usual],
        )
        .await?;
    whom.retain(|one| one.account.is_some_and(|id| wants.contains(&id)));
    Ok(whom)
}

#[derive(Record)]
struct Its {
    record_id: Uuid,
}

/// Which of these he is told of now.
async fn told_now(db: &Reader, one: &Reminding, all: &[ToTell]) -> Result<Vec<Uuid>> {
    let ids: Vec<Uuid> = all.iter().map(|one| one.record_id).collect();
    let his: BTreeSet<Uuid> = his(db, one, Some(&ids))
        .await?
        .into_iter()
        .map(|one| one.id)
        .collect();
    let (to_all, to_others): (Vec<_>, Vec<_>) = all
        .iter()
        .filter(|one| his.contains(&one.record_id))
        .partition(|one| one.to_all);
    let mut told: Vec<Uuid> = to_all.into_iter().map(|one| one.record_id).collect();
    if !to_others.is_empty() {
        // Of those whom it was for from the first each was told already.
        let others: Vec<Uuid> = to_others.into_iter().map(|one| one.record_id).collect();
        let mut params = Params::default();
        let who = one.asks(db, Condition::Who, &mut params)?;
        let sql = format!(
            "SELECT id AS record_id FROM {table} WHERE {{visible:{kind}}} AND id = ANY ({these}) AND {{rule:who}} IS NOT TRUE",
            table = one.table,
            kind = one.kind,
            these = params.add(others),
        );
        let with: Vec<_> = params.refs().collect();
        let new: Vec<Its> = db.all_ruled(&sql, &[("who", &who)], &with).await?;
        told.extend(new.into_iter().map(|one| one.record_id));
    }
    Ok(told)
}

/// Has it go out to him by the ways of a notice. It is no notice of his inbox: his list has it, for as long as it is so.
async fn send(tx: &Tx, one: &Reminding, to: Id<Account>, each: &[(Uuid, Said)]) -> Result<()> {
    let notices: Vec<Uuid> = each.iter().map(|_| tx.new_id::<Shown>().uuid()).collect();
    let about: Vec<Uuid> = each.iter().map(|(id, _)| *id).collect();
    let said: Vec<&Value> = each.iter().map(|(_, (said, _))| said).collect();
    let links: Vec<Option<&str>> = each.iter().map(|(_, (_, link))| link.as_deref()).collect();
    tx.execute(
        "INSERT INTO roka_notices.notice (id, account_id, kind, said, link, about_kind, about_id, at)
         SELECT id, $1, $2, said, link, $3, about_id, $4 FROM unnest($5::uuid[], $6::jsonb[], $7::text[], $8::uuid[]) AS t (id, said, link, about_id)",
        &[&to, &one.name, &one.kind, &tx.now(), &notices, &said, &links, &about],
    )
    .await?;
    tx.enqueue(Out { notices })?;
    Ok(())
}
