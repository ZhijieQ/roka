use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use jiff::{Timestamp, tz::TimeZone};
use roka_core::{
    Account, Action, Caller, CallersOf, Context, Due, HangsOn, Id, Params, Reader, Record, Result,
    Schema, Topic, Tx, Within, told_how,
};
use roka_tasks::{Enqueue as _, Length};
use roka_web::{Condition, InParts, Json, Reminding, ToSay};
use roka_words::{Text, To, Words};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Channels, Defaults, Shown,
    holding::Ids,
    out::{Names, Out, names},
    together::{Found, FoundIn, Together},
    watching::{Again, Has, Looking, Open},
};

/// All that the modules remind of (`Module::reminder`).
#[derive(Default)]
pub struct Reminders(
    pub Vec<Reminding>,
    pub(crate) Looking,
    pub(crate) Arc<Together>,
);

impl Reminders {
    pub(crate) fn of(&self, kind: &str) -> Option<&Reminding> {
        self.0.iter().find(|one| one.name == kind)
    }
    /// How each is worked, by what it was chosen so, and which technique: a list by reminder, as JSON.
    #[doc(hidden)]
    pub async fn chosen(&self, cx: &Context) -> Result<Value> {
        let mut all = Vec::with_capacity(self.0.len());
        for one in &self.0 {
            let its = self.1.chosen(cx, one).await?;
            let mut looks_at = looks_at(cx, one).await?;
            looks_at.extend(its.kinds.iter().map(|kind| (*kind).to_owned()));
            all.push(json!({
                "name": one.name,
                "record": one.kind,
                "asks": its.asks,
                "again": its.again,
                "by_its_row": one.hangs_on == HangsOn::ItsRow,
                "looks_at": looks_at,
                "unsaid": its.unsaid,
                "over_it": one.over_it,
                "elsewhere": one.elsewhere,
                "timed": one.is_timed,
                "covered": one.covered,
            }));
        }
        Ok(Value::Array(all))
    }
    /// Tells those who have their reminders open when to look again: a part of the program, for as long as it goes on.
    #[doc(hidden)]
    pub async fn watches(&self, cx: &Context) {
        self.1.watches(cx).await;
    }
}

pub(crate) const STANDING: &str = "reminders";
pub(crate) const ANY: &str = "reminders.any";

async fn looks_at(cx: &Context, one: &Reminding) -> Result<BTreeSet<String>> {
    let db = Reader::begin_for_many(cx, Action::new(REMIND), None).await?;
    let mut said = BTreeSet::new();
    for what in [
        Condition::Holds,
        Condition::Who,
        Condition::Later,
        Condition::Seen,
    ] {
        said.extend(one.asks(&db, what, &mut Params::default())?.names());
    }
    let said: Vec<String> = said.into_iter().collect();
    let there: Vec<String> = db
        .scalar(
            "WITH named AS (SELECT split_part(said, '.', 1) AS of, split_part(said, '.', 2) AS name FROM unnest($1::text[]) AS said)
             SELECT ARRAY(SELECT concat(n.of, '.', n.name) FROM named n JOIN pg_namespace s ON s.nspname = n.of JOIN pg_class c ON c.relnamespace = s.oid AND c.relname = n.name AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
               UNION SELECT concat(n.of, '.', n.name, '()') FROM named n JOIN pg_namespace s ON s.nspname = n.of JOIN pg_proc p ON p.pronamespace = s.oid AND p.proname = n.name)",
            &[&said],
        )
        .await?;
    let told = |table: String| db.kind_told(&table).map_or(table, str::to_owned);
    let own = |name: &String| name.starts_with("roka.") || name.starts_with("roka_");
    Ok(there
        .into_iter()
        .map(told)
        .filter(|name| !own(name))
        .collect())
}

fn standing(one: &Reminding) -> Topic {
    Topic::new(format!("{STANDING}/{}", one.name))
}
fn turned(tx: &Tx, one: &Reminding, ids: impl Iterator<Item = Uuid>) {
    let each = |id| Topic::new(format!("{STANDING}/{}:{id}", one.name));
    let ids: Vec<_> = ids.map(each).collect();
    if ids.len() > TOLD {
        tx.changed(standing(one));
    } else {
        ids.into_iter().for_each(|one| tx.changed(one));
    }
    tx.changed(Topic::new(format!("{ANY}/{}", one.name)));
}
const TOLD: usize = 100;
pub(crate) const MOST: usize = 100;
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
    version: i64,
}

pub(crate) type Mark = (i64, Option<Timestamp>);

#[derive(Record)]
pub(crate) struct For {
    pub(crate) id: Uuid,
    since: Option<Timestamp>,
    version: i64,
    pub(crate) account_id: Id<Account>,
}
impl For {
    pub(crate) fn mark(&self) -> Mark {
        (self.version, self.since)
    }
}

pub(crate) async fn held(db: &Reader, one: &Reminding, of: Option<&[Uuid]>) -> Result<Ids> {
    let mut params = Params::default();
    let holds = one.asks(db, Condition::Holds, &mut params)?;
    let table = one.table;
    let these = match of {
        Some(ids) => format!("{table}.id = ANY ({}) AND", params.add(ids.to_vec())),
        None => String::new(),
    };
    let sql = format!("SELECT array(SELECT {table}.id FROM {table} WHERE {these} {holds})");
    let with: Vec<_> = params.refs().collect();
    let whole = db.unchecked("only to ask of each of them whose it is");
    let mut ids: Vec<Uuid> = whole.scalar(&sql, &with).await?;
    ids.sort_unstable();
    Ok(Arc::new(ids))
}

pub(crate) async fn whose(
    db: &Reader,
    one: &Reminding,
    held: &[Uuid],
    is_all: bool,
) -> Result<Option<Vec<For>>> {
    let mut params = Params::default();
    let who = one.asks(db, Condition::Who, &mut params)?;
    let later = one.asks(db, Condition::Later, &mut params)?;
    if !db.fits_many() {
        return Ok(None);
    }
    if who.is_of_none() && later.is_of_none() {
        return Ok(Some(Vec::new()));
    }
    let (name, now) = (params.add(one.name), params.add(db.now()));
    let held = params.add(held.to_vec());
    let (table, kind) = (one.table, one.kind);
    let nth = match is_all {
        true => format!("row_number() OVER (PARTITION BY him.id ORDER BY s.since, {table}.id)"),
        false => "1::bigint".to_owned(),
    };
    let sql = format!(
        "SELECT id, since, version, account_id FROM (
           SELECT {table}.id, s.since, {table}.xmin::text::bigint AS version, him.id AS account_id, {nth} AS nth
           FROM unnest({held}::uuid[]) AS held (held_id) JOIN {table} ON {table}.id = held.held_id
           LEFT JOIN roka_notices.standing s ON s.reminder = {name} AND s.record_id = {table}.id CROSS JOIN {{him}}
           WHERE {{visible:{kind}}} AND ({{rule:who}} OR s.raises_at <= {now} AND {{rule:later}})
         ) AS each WHERE nth <= {most}",
        most = MOST + 1,
    );
    let rules = [("who", &who), ("later", &later)];
    db.all_of_many(&sql, &rules, params).await
}

#[derive(Clone, Copy)]
enum Of<'a> {
    These(&'a [Uuid]),
    Held(&'a [Uuid]),
}

async fn his(db: &Reader, one: &Reminding, of: Option<Of<'_>>) -> Result<Vec<Since>> {
    let mut params = Params::default();
    let who = one.asks(db, Condition::Who, &mut params)?;
    let later = one.asks(db, Condition::Later, &mut params)?;
    if who.is_of_none() && later.is_of_none() {
        return Ok(Vec::new());
    }
    db.watch(Topic::new(format!("{ANY}/{}", one.name)));
    db.watch(Topic::new(one.kind));
    let ids = match of {
        Some(Of::These(ids) | Of::Held(ids)) => {
            format!("AND {}.id = ANY ({})", one.table, params.add(ids.to_vec()))
        }
        None => String::new(),
    };
    let most = match of {
        Some(Of::These(ids)) => ids.len(),
        _ => MOST + 1,
    };
    let (holds, rule) = match of {
        Some(Of::Held(_)) => ("true", None),
        _ => {
            let rule = one.asks(db, Condition::Holds, &mut params)?;
            ("{rule:holds}", Some(rule))
        }
    };
    let (name, now) = (params.add(one.name), params.add(db.now()));
    let sql = format!(
        "SELECT {table}.id, s.since, {table}.xmin::text::bigint AS version FROM {table} LEFT JOIN roka_notices.standing s ON s.reminder = {name} AND s.record_id = {table}.id
         WHERE {{visible:{kind}}} AND {holds} AND ({{rule:who}} OR s.raises_at <= {now} AND {{rule:later}}) {ids}
         ORDER BY s.since, {table}.id LIMIT {most}",
        table = one.table,
        kind = one.kind,
    );
    let mut rules = vec![("who", &who), ("later", &later)];
    rules.extend(rule.iter().map(|holds| ("holds", holds)));
    let with: Vec<_> = params.refs().collect();
    db.all_ruled(&sql, &rules, &with).await
}

pub(crate) type Said = (Value, Option<String>);

pub(crate) async fn still(
    cx: &Context,
    him: &Caller,
    one: &Reminding,
    of: &[Uuid],
) -> Result<(BTreeMap<Uuid, Said>, Names)> {
    let db = Reader::begin(cx, him.clone(), Action::new(REMIND)).await?;
    let ids = his(&db, one, Some(Of::These(of))).await?;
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

struct Sort {
    name: &'static str,
    said: Vec<(Mark, Reminded)>,
    more: bool,
    watched: BTreeSet<Topic>,
}
impl Sort {
    fn ids(&self) -> BTreeSet<Uuid> {
        self.said.iter().map(|(_, one)| one.record_id).collect()
    }
}

struct Kept {
    open: Option<Open>,
    sorts: Vec<Sort>,
    zone: Option<TimeZone>,
}

fn is_closed(reminder: &str, within: &Within) -> bool {
    let module = reminder.split('.').next().unwrap_or_default();
    within.lets(module, true).is_err()
}

pub(crate) async fn mine(parts: InParts) -> Result<Json<List>> {
    let (cx, him) = (parts.0.context().clone(), parts.0.caller().clone());
    let account = him.account()?;
    let reminders = cx.shared::<Reminders>()?;
    let (kept, said) = parts.kept::<Kept>().unwrap_or_default();
    let is_one = him.is_himself();
    let mut kept = kept.into_iter().next().unwrap_or_else(|| Kept {
        open: (parts.is_live() && is_one).then(|| reminders.1.open(&cx, account)),
        sorts: Vec::new(),
        zone: None,
    });
    let mut again = kept.open.as_ref().map(Open::begins).unwrap_or_default();
    let within = cx.within().await?;
    let mut looks = Vec::new();
    for one in &reminders.0 {
        let at = kept.sorts.iter().position(|sort| sort.name == one.name);
        let before = at.map(|at| kept.sorts.swap_remove(at));
        if is_closed(one.name, &within) {
            continue;
        }
        let is_told = is_one && reminders.1.tells_of(&cx, one).await?;
        let mut again = again.remove(one.name);
        if let Some(sort) = &before
            && said.iter().any(|said| said.is_about(&sort.watched))
        {
            let these = match is_told {
                true => Again::These(sort.ids()),
                false => Again::All,
            };
            match &mut again {
                Some(again) => again.and(these),
                None => again = Some(these),
            }
        }
        looks.push((one, is_told, before, again));
    }
    let whole = looks.iter().filter(|(_, is_told, before, again)| {
        *is_told && (before.is_none() || matches!(again, Some(Again::All)))
    });
    let whole = whole.map(|(one, ..)| one.name).collect();
    let mut found: FoundIn = reminders
        .2
        .asks(&cx, account, whole, kept.open.is_some())
        .await;
    let db = parts.0.reader().await?;
    let words: Arc<Words> = db.shared()?;
    let mut asks = Asks {
        db: &db,
        words: &words,
        looking: &reminders.1,
        to: None,
    };
    let mut sorts = Vec::with_capacity(looks.len());
    let mut said_before = Vec::new();
    for (one, is_told, mut before, again) in looks {
        let all = match (&mut before, again) {
            (None, _) | (_, Some(Again::All)) => true,
            (Some(_), None) => false,
            (Some(sort), Some(Again::These(ids))) => !asks.these(one, is_told, sort, &ids).await?,
        };
        sorts.push(match before {
            Some(sort) if !all => {
                said_before.push((sorts.len(), one, is_told));
                sort
            }
            _ => asks.all(one, is_told, found.remove(one.name)).await?,
        });
    }
    let zone = asks.to.as_ref().map(|to| to.zone.zone.clone());
    let zone = zone.or_else(|| kept.zone.clone());
    if kept.zone.is_some() && kept.zone != zone {
        for (nth, one, is_told) in said_before {
            let ids = sorts[nth].ids();
            if !asks.these(one, is_told, &mut sorts[nth], &ids).await? {
                sorts[nth] = asks.all(one, is_told, None).await?;
            }
        }
    }
    kept.zone = zone.clone();
    if let Some(open) = &kept.open {
        let has = sorts.iter().map(|sort| {
            let ids = sort.said.iter().map(|(mark, one)| (one.record_id, *mark));
            let (ids, more) = (ids.collect(), sort.more);
            (sort.name, Has { ids, more })
        });
        open.has(has.collect::<HashMap<_, _>>(), zone);
        parts.watch([open.topic()]);
    }
    parts.watch(sorts.iter().flat_map(|sort| sort.watched.iter().cloned()));
    let all = sorts.iter().flat_map(|sort| sort.said.iter());
    let mut data: Vec<_> = all.map(|(_, one)| one.clone()).collect();
    data.sort_by_key(|one| (one.since, one.record_id));
    let more = sorts.iter().any(|sort| sort.more);
    kept.sorts = sorts;
    parts.keeps(vec![kept]);
    Ok(Json(List { data, more }))
}

struct Asks<'a> {
    db: &'a Reader,
    words: &'a Words,
    looking: &'a Looking,
    to: Option<To<'a>>,
}
impl Asks<'_> {
    async fn all(&mut self, one: &Reminding, is_told: bool, found: Option<Found>) -> Result<Sort> {
        let ids = match &found {
            Some(Found::His(ids)) => Some(Of::These(ids)),
            Some(Found::Among(ids)) => Some(Of::Held(ids)),
            None => None,
        };
        let (all, whose) = match ids {
            Some(Of::These([]) | Of::Held([])) => (Ok(Vec::new()), BTreeSet::new()),
            of => self.db.watched_by(his(self.db, one, of)).await,
        };
        let mut all = all?;
        let more = all.len() > MOST;
        all.truncate(MOST);
        let (said, words) = self.says(one, is_told, all).await?;
        let watched = match is_told {
            true => words,
            false => whose.into_iter().chain(words).collect(),
        };
        Ok(Sort {
            name: one.name,
            said,
            more,
            watched,
        })
    }

    async fn these(
        &mut self,
        one: &Reminding,
        is_told: bool,
        sort: &mut Sort,
        ids: &BTreeSet<Uuid>,
    ) -> Result<bool> {
        if ids.is_empty() {
            return Ok(true);
        }
        let ids: Vec<Uuid> = ids.iter().copied().collect();
        let (now, _) = self
            .db
            .watched_by(his(self.db, one, Some(Of::These(&ids))))
            .await;
        let now = now?;
        let still: BTreeSet<Uuid> = now.iter().map(|one| one.id).collect();
        let had = sort.said.len();
        sort.said.retain(|(_, one)| !ids.contains(&one.record_id));
        if sort.more && had > sort.said.len() + still.len() {
            return Ok(false);
        }
        let (said, words) = self.says(one, is_told, now).await?;
        sort.said.extend(said);
        let order = |(mark, one): &(Mark, Reminded)| (mark.1.is_none(), mark.1, one.record_id);
        sort.said.sort_by_key(order);
        sort.more |= sort.said.len() > MOST;
        sort.said.truncate(MOST);
        sort.watched.extend(words);
        Ok(true)
    }

    async fn says(
        &mut self,
        one: &Reminding,
        is_told: bool,
        all: Vec<Since>,
    ) -> Result<(Vec<(Mark, Reminded)>, BTreeSet<Topic>)> {
        if all.is_empty() {
            return Ok(Default::default());
        }
        let db = self.db;
        let to = match &mut self.to {
            Some(to) => to,
            None => self.to.insert(To {
                language: self.words.for_caller(db.caller()),
                zone: db.zone_here().await?,
            }),
        };
        let ids = all.iter().map(|one| one.id).collect();
        let (each, seen) = db.watched_by(one.says(db, ids)).await;
        let mut hangs_on = match is_told {
            true => self.looking.untold(one, seen),
            false => seen,
        };
        hangs_on.extend(db.caller().account.map(told_how));
        let mut texts = Vec::with_capacity(all.len());
        for ToSay { id, with, link } in each? {
            texts.push((id, text(db, one, with)?, link));
        }
        let named: Vec<_> = texts.iter().flat_map(|(_, text, _)| text.names()).collect();
        let (named, called) = db.watched_by(db.called(named)).await;
        hangs_on.extend(called);
        let named = named?;
        let mut said = Vec::with_capacity(texts.len());
        for (id, text, link) in texts {
            let Some(its) = all.iter().find(|one| one.id == id) else {
                continue;
            };
            let one = Reminded {
                kind: one.name.to_owned(),
                record_id: id,
                text: text.with_names(&named).say(self.words, to.clone()),
                link,
                since: its.since.unwrap_or(db.now()),
            };
            said.push(((its.version, its.since), one));
        }
        Ok((said, hangs_on))
    }
}

pub(crate) const REMIND: &str = "notices.remind";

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

#[derive(Record)]
struct Turned {
    pub(crate) record_id: Uuid,
    holds: bool,
}

pub(crate) async fn noted(db: &Reader) -> Result<HashMap<String, Vec<Uuid>>> {
    let sql = "SELECT reminder, array_agg(record_id ORDER BY record_id) AS ids FROM roka_notices.standing GROUP BY reminder";
    let all: Vec<Noted> = db.all(sql, &[]).await?;
    Ok(all.into_iter().map(|one| (one.reminder, one.ids)).collect())
}
#[derive(Record)]
struct Noted {
    reminder: String,
    ids: Vec<Uuid>,
}

async fn unnoted(db: &Reader, one: &Reminding) -> Result<Vec<Turned>> {
    let mut params = Params::default();
    let holds = one.asks(db, Condition::Holds, &mut params)?;
    let name = params.add(one.name);
    let sql = format!(
        "WITH held AS MATERIALIZED (SELECT {table}.id FROM {table} WHERE {holds}),
           noted AS MATERIALIZED (SELECT record_id AS id FROM roka_notices.standing WHERE reminder = {name})
         SELECT id AS record_id, false AS holds FROM noted WHERE id NOT IN (SELECT id FROM held)
         UNION ALL SELECT id, true FROM held WHERE id NOT IN (SELECT id FROM noted)",
        table = one.table,
    );
    let with: Vec<_> = params.refs().collect();
    let whole = db.unchecked("since when it holds is noted by its id alone, whoever sees it");
    whole.all(&sql, &with).await
}

async fn note(due: &Due, one: &Reminding) -> Result<()> {
    due.transaction(|tx| async move {
        let turned_now = unnoted(&tx, one).await?;
        if turned_now.is_empty() {
            return Ok(());
        }
        let both: Vec<Uuid> = turned_now.iter().map(|one| one.record_id).collect();
        let (new, gone): (Vec<_>, Vec<_>) = turned_now.into_iter().partition(|one| one.holds);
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
        turned(&tx, one, both.into_iter());
        Ok(())
    })
    .await
}

#[derive(Record)]
struct ToTell {
    record_id: Uuid,
    since: Timestamp,
    again_at: Option<Timestamp>,
    to_all: bool,
    raised: bool,
}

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
        let raised = all.iter().filter(|one| one.raised);
        let raised: Vec<_> = raised.map(|one| one.record_id).collect();
        if !raised.is_empty() {
            turned(&tx, one, raised.into_iter());
        }
        Ok(())
    })
    .await?;
    Ok(true)
}

async fn again(tx: &Tx, every: Length, all: &[ToTell]) -> Result<Vec<Option<Timestamp>>> {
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
    if !one.named.is_empty() {
        let sql = format!("SELECT ARRAY({})", one.named.join(" UNION "));
        let whole = db.unchecked("whose it is: what he is told of it is asked as he himself then");
        let named: Vec<Id<Account>> = whole.scalar(&sql, &[&ids]).await?;
        let there: BTreeSet<_> = whom.iter().filter_map(|one| one.account).collect();
        let named: Vec<_> = named.into_iter().filter(|id| !there.contains(id)).collect();
        whom.extend(callers.0.callers(db, &named).await?);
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

async fn told_now(db: &Reader, one: &Reminding, all: &[ToTell]) -> Result<Vec<Uuid>> {
    let ids: Vec<Uuid> = all.iter().map(|one| one.record_id).collect();
    let his: BTreeSet<Uuid> = his(db, one, Some(Of::These(&ids)))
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
