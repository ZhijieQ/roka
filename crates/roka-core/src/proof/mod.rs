use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use jiff::{SignedDuration, Timestamp};
use roka_guard::{ProofKey, chance};
use serde::{Deserialize, Serialize};
use tokio_postgres::Row;
use uuid::Uuid;

use crate::{Context, Kinds, Reader, Record, Refusal, Result, Topic, Tx};

mod check;
mod erased;
mod join;
mod marks;
mod outside;

pub use check::{Agrees, Faulty, Wrong, check_all, check_round};
pub use join::{Restored, join, restored};
pub(crate) use marks::{ChainKey, Marked, Said};
pub use outside::{ProofOutside, ProofPlace, has_outside};

pub const SEALED_KEY: roka_guard::Place = roka_guard::Place {
    purpose: roka_guard::Purpose::Field,
    table: "roka.audit_key",
    id: "id",
    column: "sealed",
    marked: false,
};

pub const SIGN_IN: &str = "sign_in";
pub const RIGHTS: &str = "rights";
pub const SETTINGS: &str = "settings";
pub const OTHER: &str = "other";
pub const GROUPS: [&str; 4] = [SIGN_IN, RIGHTS, SETTINGS, OTHER];

pub const CHOOSES: &str = "audit.prove";
pub const SEES: &str = "audit.seen";
pub const RESTORES: &str = "audit.restored";
const ALWAYS: [&str; 3] = [CHOOSES, SEES, RESTORES];

const BEGINS_AFTER: SignedDuration = SignedDuration::from_mins(1);
const KNOWN_FOR: Duration = Duration::from_secs(30);
const A_DAY: Duration = Duration::from_hours(24);
const CHANGED: &str = "roka.audit_proved";

const SUBJECT: &str = "CASE WHEN a.action LIKE 'permissions.%' THEN 'rights' WHEN a.action LIKE 'provider.%' THEN 'sign_in' WHEN a.kind = ANY ($11) THEN a.kind WHEN a.action LIKE 'accounts.%' THEN 'sign_in' WHEN a.action LIKE 'settings.%' THEN 'settings' ELSE 'other' END";

pub fn kinds(all: &Kinds) -> impl Iterator<Item = &'static str> {
    let written = all.all().filter(|kind| !kind.shown_only);
    written.map(|kind| kind.name)
}

pub fn is_there(all: &Kinds, what: &str) -> bool {
    GROUPS.contains(&what) || is_written(all, what)
}

fn is_written(all: &Kinds, kind: &str) -> bool {
    all.get(kind).is_some_and(|kind| !kind.shown_only)
}

fn subject<'a>(action: &str, kind: Option<&'a str>) -> &'a str {
    let module = action.split_once('.').map_or("", |(module, _)| module);
    match (module, kind) {
        ("permissions", _) => RIGHTS,
        ("provider", _) => SIGN_IN,
        (_, Some(kind)) => kind,
        ("accounts", None) => SIGN_IN,
        ("settings", None) => SETTINGS,
        (_, None) => OTHER,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Period {
    pub what: String,
    pub since: Timestamp,
    pub until: Option<Timestamp>,
}

impl Period {
    fn said(&self) -> Vec<u8> {
        let until = self.until.map(Timestamp::as_microsecond);
        format!(
            "{}|{}|{}",
            self.since.as_microsecond(),
            until.map(|at| at.to_string()).unwrap_or_default(),
            self.what
        )
        .into_bytes()
    }
    fn has(&self, what: &str, at: Timestamp) -> bool {
        self.what == what && self.until.is_none_or(|until| at < until)
    }
}

#[derive(Default)]
pub struct Proves {
    key: Option<Arc<ChainKey>>,
    periods: Vec<Period>,
    kinds: Arc<Kinds>,
}

impl Proves {
    pub(crate) fn key(&self, action: &str, kind: Option<&str>, at: Timestamp) -> Option<&ChainKey> {
        let key = self.key.as_deref()?;
        let what = subject(action, kind.filter(|kind| is_written(&self.kinds, kind)));
        let proved = ALWAYS.contains(&action) || self.periods.iter().any(|one| one.has(what, at));
        proved.then_some(key)
    }

    fn read(cx: &Context, rows: &[Row]) -> Result<Self> {
        let mut it = Self {
            kinds: cx.kinds.clone(),
            ..Self::default()
        };
        for row in rows {
            let Some(what) = row.try_get(0)? else {
                it.key = opened(cx, row)?;
                continue;
            };
            it.periods.push(Period {
                what,
                since: row.try_get(1)?,
                until: row.try_get(2)?,
            });
        }
        Ok(it)
    }
}

fn opened(cx: &Context, row: &Row) -> Result<Option<Arc<ChainKey>>> {
    let (id, nth, sealed): (Uuid, i32, Vec<u8>) = (
        row.try_get("id")?,
        row.try_get("nth")?,
        row.try_get("sealed")?,
    );
    Ok(match cx.keys.open(&SEALED_KEY, id, &sealed) {
        Ok(key) => Some(Arc::new(ChainKey {
            nth,
            key: ProofKey::of(&key),
        })),
        Err(error) => {
            tracing::error!(%error, nth, "the audit is written without a mark: its key cannot be opened");
            None
        }
    })
}

const KNOWN: &str = "SELECT NULL::text AS what, NULL::timestamptz AS since, NULL::timestamptz AS until, k.id, k.nth, k.sealed FROM (SELECT id, nth, sealed FROM roka.audit_key ORDER BY nth DESC LIMIT 1) k
     UNION ALL SELECT what, since, until, NULL, NULL, NULL FROM roka.audit_proved";

#[derive(Default)]
pub(crate) struct Kept(
    Mutex<Option<(Instant, Arc<Proves>)>>,
    Mutex<Option<Instant>>,
);

impl Kept {
    fn get(&self) -> Option<Arc<Proves>> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, it) = kept.as_ref()?;
        (since.elapsed() < KNOWN_FOR).then(|| it.clone())
    }
    fn keep(&self, since: Instant, it: Arc<Proves>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((since, it));
    }
    fn is_sought_lately(&self) -> bool {
        let last = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        last.is_some_and(|last| last.elapsed() < A_DAY)
    }
    fn sought_now(&self) {
        *self.1.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }
    fn forget(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl Context {
    pub async fn proves(&self) -> Result<Arc<Proves>> {
        if let Some(it) = self.proving().get() {
            return Ok(it);
        }
        let since = Instant::now();
        let db = self.write.get().await?;
        let rows = roka_database::rows(&db, KNOWN, &[]).await?;
        drop(db);
        let it = Arc::new(Proves::read(self, &rows)?);
        self.proving().keep(since, it.clone());
        Ok(it)
    }
}

impl Tx {
    pub async fn proves(&self) -> Result<Arc<Proves>> {
        let cx = self.context();
        let own = self.has_changed(|| Topic::from(CHANGED));
        if let Some(it) = cx.proving().get().filter(|_| !own) {
            return Ok(it);
        }
        let since = Instant::now();
        let it = Arc::new(Proves::read(cx, &self.rows_of(KNOWN, &[]).await?)?);
        if !own {
            cx.proving().keep(since, it.clone());
        }
        Ok(it)
    }
}

async fn keys(db: &Reader) -> Result<BTreeMap<i32, Arc<ChainKey>>> {
    let sql = "SELECT id, nth, sealed FROM roka.audit_key ORDER BY nth";
    let mut all = BTreeMap::new();
    for row in db.rows_of(sql, &[]).await? {
        if let Some(key) = opened(db.context(), &row)? {
            all.insert(key.nth, key);
        }
    }
    Ok(all)
}

async fn key_in_use(tx: &Tx) -> Result<Arc<ChainKey>> {
    let cx = tx.context();
    tx.one_at_a_time("the keys of the audit").await?;
    let sql = "SELECT id, nth, sealed, under FROM roka.audit_key ORDER BY nth DESC LIMIT 1";
    let last = tx.rows_of(sql, &[]).await?;
    let mut nth = 1;
    if let Some(row) = last.first() {
        let under: String = row.try_get("under")?;
        if let Some(key) = opened(cx, row)?.filter(|_| under == cx.keys.first()) {
            return Ok(key);
        }
        nth = row.try_get::<_, i32>("nth")? + 1;
    }
    let bytes = chance::<32>().ok_or_else(|| anyhow::anyhow!("no chance is to be had"))?;
    let id = roka_values::made(tx.now());
    let sealed = cx.keys.seal(&SEALED_KEY, id, &bytes);
    let sealed = sealed.map_err(anyhow::Error::from)?;
    let sql = "INSERT INTO roka.audit_key (id, nth, under, sealed, at) VALUES ($1, $2, $3, $4, $5)";
    tx.execute_of(sql, &[&id, &nth, &cx.keys.first(), &sealed, &tx.now()])
        .await?;
    tx.changed(Topic::from(CHANGED));
    let cx = cx.clone();
    tx.after_commit(move || cx.proving().forget());
    Ok(Arc::new(ChainKey {
        nth,
        key: ProofKey::of(&bytes),
    }))
}

pub(crate) async fn periods(db: &Reader) -> Result<Vec<(Period, Vec<u8>)>> {
    let sql = "SELECT what, since, until, signed FROM roka.audit_proved ORDER BY what, since";
    let rows = db.rows_of(sql, &[]).await?;
    let each = rows.iter().map(|row| {
        let period = Period {
            what: row.try_get(0)?,
            since: row.try_get(1)?,
            until: row.try_get(2)?,
        };
        Ok((period, row.try_get(3)?))
    });
    each.collect()
}

async fn write_period(tx: &Tx, key: &ChainKey, one: &Period) -> Result<()> {
    let signed = key.sign("period", &one.said());
    let sql = "INSERT INTO roka.audit_proved (what, since, until, signed) VALUES ($1, $2, $3, $4) ON CONFLICT (what, since) DO UPDATE SET until = $3, signed = $4";
    tx.execute_of(sql, &[&one.what, &one.since, &one.until, &signed])
        .await?;
    Ok(())
}

pub async fn choose(tx: &Tx, chosen: &BTreeSet<String>) -> Result<()> {
    if tx.context().keys.first().is_empty() {
        return Err(Refusal::new(422, "no_keys").into());
    }
    let key = key_in_use(tx).await?;
    tx.one_at_a_time("what of the audit is proved").await?;
    let whole = |at: Timestamp| Timestamp::from_millisecond(at.as_millisecond());
    let now = whole(tx.now()).map_err(anyhow::Error::from)?;
    let (mut begins, mut ends) = (chosen.clone(), Vec::new());
    for (mut one, _) in periods(tx).await? {
        if one.until.is_some() || begins.remove(&one.what) {
            continue;
        }
        one.until = Some(now.max(one.since));
        write_period(tx, &key, &one).await?;
        ends.push(one.what);
    }
    for what in &begins {
        let one = Period {
            what: what.clone(),
            since: now + BEGINS_AFTER,
            until: None,
        };
        write_period(tx, &key, &one).await?;
    }
    tx.note("begins", begins.iter().cloned().collect::<Vec<_>>());
    tx.note("ends", ends);
    tx.changed(Topic::from(CHANGED));
    let cx = tx.context().clone();
    tx.after_commit(move || cx.proving().forget());
    Ok(())
}

pub async fn see(tx: &Tx, id: Uuid, why: &str) -> Result<()> {
    let sql = "UPDATE roka.audit_fault SET seen_at = $2, seen_by = $3, seen_why = $4 WHERE id = $1 AND seen_at IS NULL";
    let by = tx.account()?.uuid();
    if tx.execute_of(sql, &[&id, &tx.now(), &by, &why]).await? == 0 {
        return Err(Refusal::not_found().into());
    }
    tx.note("fault", id.to_string());
    tx.note("why", why);
    Ok(())
}

#[derive(Debug, Record)]
pub struct Stands {
    pub sections: bool,
    pub ended_at: Option<Timestamp>,
    pub agrees_until: Option<Timestamp>,
    pub sent_until: Option<Timestamp>,
    pub unsent_since: Option<Timestamp>,
    pub wrong: i64,
}

pub async fn stands(db: &Reader) -> Result<Stands> {
    let sql = "WITH ends AS (SELECT least(coalesce(c.upto, 0), (SELECT min(n) - 1 FROM roka.audit_fault)) AS n, c.ended_at FROM (SELECT) one LEFT JOIN roka.audit_checked c ON true)
         SELECT EXISTS (SELECT FROM roka.audit_section) AS sections, ended_at,
           (SELECT s.at FROM roka.audit_section s WHERE s.n <= ends.n ORDER BY s.n DESC LIMIT 1) AS agrees_until,
           (SELECT max(sent_at) FROM (SELECT sent_at FROM roka.audit_section WHERE sent_at IS NOT NULL ORDER BY n DESC LIMIT 1) l) AS sent_until,
           (SELECT s.at FROM roka.audit_section s WHERE s.sent_at IS NULL AND NOT s.refused ORDER BY s.n LIMIT 1) AS unsent_since,
           (SELECT count(*) FROM roka.audit_fault) AS wrong
         FROM ends";
    let mut all = db.all_of::<Stands>(sql, &[]).await?;
    all.pop()
        .ok_or_else(|| anyhow::anyhow!("nothing was answered").into())
}

pub async fn chosen(db: &Reader) -> Result<Vec<Period>> {
    let all = periods(db).await?.into_iter().map(|(one, _)| one);
    Ok(all.collect())
}

pub async fn faults(db: &Reader, unseen: bool, most: i64) -> Result<Vec<Faulty>> {
    let sql = "SELECT id, fault, n, entry, at, action, kind, record_id, account_id, acting_id, found_at, seen_at, seen_by, seen_why FROM roka.audit_fault WHERE NOT $1 OR seen_at IS NULL ORDER BY n, at, id LIMIT $2";
    db.all_of(sql, &[&unseen, &most]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_is_of_one_subject() {
        let all = [
            ("orders.edit", Some("order"), "order"),
            ("permissions.post_grants", Some("account"), RIGHTS),
            ("permissions.post_roles", None, RIGHTS),
            ("accounts.login", None, SIGN_IN),
            ("provider.sign_in", Some("system"), SIGN_IN),
            ("settings.put_settings_name", None, SETTINGS),
            ("audit.search", None, OTHER),
        ];
        for (action, kind, what) in all {
            assert_eq!(subject(action, kind), what);
        }
    }
}
