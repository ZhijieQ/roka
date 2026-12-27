//! What is done with for long is put aside: into a table beside its own, in the same database, where it is found and read as ever and
//! only looked at. Nothing of it is ever lost: `roka.warm_move` is the one way there and back.

use std::{collections::BTreeMap, sync::Arc};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use uuid::Uuid;

use crate::{
    Action, Caller, Column, Context, Kinds, Moment, Params, Permission, Reader, Refusal, Resource,
    Result, Rule, Setting, Topic, Tx,
};

/// To look after what is old: whether and when it is put aside, and to bring it back.
pub const MANAGE_OLD: Permission = Permission::new("old.manage", "Look after what is old");

/// So many are moved in one transaction: what else is done to them waits no longer than these take.
pub const TOGETHER: usize = 200;

/// A table without what was put aside of it. The one place that says so: a statement of one's own that reads only what is not old asks
/// here, and whoever wants to know which do finds them by this name.
pub fn hot_side(table: &str) -> String {
    format!("ONLY {table}")
}

/// The table beside it with what was put aside; it is there only once something was.
pub fn warm_side(table: &str) -> String {
    format!("roka_warm.\"{table}\"")
}

/// Whether the row at hand is one that was put aside.
pub(crate) fn is_old(table: &str) -> String {
    format!("{table}.tableoid <> '{table}'::regclass")
}

type MayGo = Arc<dyn Fn(&Reader, &mut Params) -> String + Send + Sync>;

/// Of what kind what is old is put aside, from when it counts, and which of it may go.
#[derive(Clone)]
pub struct GoesWarm {
    pub kind: &'static str,
    pub table: &'static str,
    pub among: Option<(&'static str, &'static str)>,
    /// The column with the moment it was done with; where that is empty it is not.
    pub moment: &'static str,
    /// After how many days; none: never.
    pub days: &'static Setting<Option<i64>>,
    /// Rows are only added to it, and none is changed: their ids are in the order of their moments, and by them it is read, for there
    /// is no index of the moment.
    pub only_added: bool,
    /// Tables whose rows go with it by this column, beside its parts and what goes with it.
    pub with: &'static [(&'static str, &'static str)],
    /// Others may name it by its id: a deadline, a reminder.
    named: bool,
    may_go: MayGo,
}

impl std::fmt::Debug for GoesWarm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoesWarm")
            .field("kind", &self.kind)
            .field("moment", &self.moment)
            .field("days", &self.days.name)
            .finish_non_exhaustive()
    }
}

impl GoesWarm {
    pub fn of<T: Resource, V: Moment>(
        moment: Column<T, V>,
        days: &'static Setting<Option<i64>>,
        may_go: fn() -> Rule<T>,
    ) -> Self {
        Self {
            kind: T::NAME,
            table: T::TABLE,
            among: T::AMONG,
            moment: moment.name,
            days,
            only_added: false,
            with: &[],
            named: true,
            may_go: Arc::new(move |db, params| db.rule(&may_go(), params)),
        }
    }
    /// Of a table that is no record's, with an `id`; `may_go` is SQL over it.
    pub fn rows(
        (kind, table): (&'static str, &'static str),
        moment: &'static str,
        days: &'static Setting<Option<i64>>,
        may_go: impl Into<String>,
    ) -> Self {
        let may_go = may_go.into();
        Self {
            kind,
            table,
            among: None,
            moment,
            days,
            only_added: false,
            with: &[],
            named: false,
            may_go: Arc::new(move |_, _| may_go.clone()),
        }
    }
    #[must_use]
    pub fn only_added(mut self) -> Self {
        self.only_added = true;
        self
    }
    /// The rows of another table go with these by this column.
    #[must_use]
    pub fn with(mut self, with: &'static [(&'static str, &'static str)]) -> Self {
        self.with = with;
        self
    }
}

/// A table some rows of which move with a record, as `migrate` writes it down and the database goes by it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WarmLink {
    pub kind: String,
    pub nth: i32,
    pub table: String,
    /// Which one its rows belong to, and by which column.
    pub under: Option<i32>,
    pub via: Option<String>,
    pub among: Option<Vec<String>>,
    pub moment: Option<String>,
    /// Its rows are pressed once they are older still.
    pub cold: bool,
    pub usual: Option<String>,
    pub by: Option<String>,
}

impl Kinds {
    /// All tables of what is put aside: its own, and those of all that is nothing without it.
    pub fn warm_links(&self) -> Vec<WarmLink> {
        let mut all = Vec::new();
        for one in self.warm() {
            let among = |it: Option<(&str, &str)>| {
                it.map(|(column, word)| vec![column.to_owned(), word.to_owned()])
            };
            let mut links = vec![WarmLink {
                kind: one.kind.to_owned(),
                nth: 0,
                table: one.table.to_owned(),
                under: None,
                via: None,
                among: among(one.among),
                moment: Some(one.moment.to_owned()),
                cold: false,
                usual: None,
                by: None,
            }];
            let mut add = |under: i32, table: &str, via: &str, of: Option<(&str, &str)>| {
                let nth = i32::try_from(links.len()).unwrap_or(i32::MAX);
                links.push(WarmLink {
                    kind: one.kind.to_owned(),
                    nth,
                    table: table.to_owned(),
                    under: Some(under),
                    via: Some(via.to_owned()),
                    among: among(of),
                    moment: None,
                    cold: false,
                    usual: None,
                    by: None,
                });
                nth
            };
            for (table, via) in one.with {
                add(0, table, via, None);
            }
            let mut next = vec![(0, one.kind)];
            while let Some((under, kind)) = next.pop() {
                let mut parts: Vec<_> = self.parts().filter(|part| part.of == kind).collect();
                parts.sort_by_key(|part| part.table);
                for part in parts {
                    add(under, part.table, part.by, None);
                }
                let mut with: Vec<_> = self.with(kind).collect();
                with.sort_by_key(|it| it.kind);
                for it in with {
                    next.push((add(under, it.table, it.by, it.among), it.kind));
                }
            }
            all.append(&mut links);
        }
        self.with_cold(&mut all);
        all.sort();
        all
    }

    /// What of this table is put aside by itself; not what goes with another.
    pub(crate) fn warm_of(&self, table: &str) -> Option<&GoesWarm> {
        self.warm().find(|one| one.table == table)
    }
}

/// Which of a kind are looked at, one page after the other.
#[derive(Clone, Copy, Debug)]
pub struct Before {
    /// Done with before this: they may go, or stay where they are.
    pub at: Timestamp,
    /// Behind this one.
    pub after: Option<(Timestamp, Uuid)>,
}

/// What became of some that were to be put aside.
#[derive(Debug, Default)]
pub struct PutAway {
    pub moved: i64,
    /// Those that something else still points to, by its table.
    pub held: BTreeMap<String, i64>,
    /// Where it goes on; none: there are no others.
    pub after: Option<(Timestamp, Uuid)>,
}

/// One of a page.
#[derive(crate::Record)]
struct One {
    id: Uuid,
    at: Timestamp,
}

#[derive(crate::Record)]
struct Moved {
    moved: i64,
    held: Json,
}

/// What another names that has to come back first.
#[derive(crate::Record)]
struct Needed {
    needed_kind: String,
    id: Uuid,
}

/// A kind that has something old.
#[derive(crate::Record, Clone, Debug)]
pub struct HasOld {
    pub kind: String,
    /// The table beside which it is.
    pub beside: String,
    pub moment: String,
}

/// Above every id made up to this moment.
fn first_id_after(at: Timestamp) -> Uuid {
    let after = u128::try_from(at.as_millisecond() + 1).unwrap_or_default();
    Uuid::from_u128(after << 80)
}

fn action(kind: &str) -> Action {
    Action::new(format!("old.{kind}"))
}

impl GoesWarm {
    /// What is said of those that may go: how old, what the rule says, and that nothing waits for them.
    fn which(&self, db: &Reader, before: Timestamp, params: &mut Params) -> String {
        let (table, moment) = (self.table, self.moment);
        let first = first_id_after(before);
        let before = params.add(before);
        let mut all = vec![format!("{table}.{moment} < {before}")];
        if self.only_added {
            all.push(format!("{table}.id < {}", params.add(first)));
        }
        if let Some((column, word)) = self.among {
            all.push(format!("{table}.{column} = {}", params.add(word)));
        }
        all.push(format!("({})", (self.may_go)(db, params)));
        let kind = params.add(self.kind);
        all.push(format!(
            "NOT EXISTS (SELECT FROM roka.warm_brought_back AS b WHERE b.kind = {kind} AND b.record_id = {table}.id AND b.at >= {before})"
        ));
        let waits = db.context().kinds.keeping_hot().filter(|_| self.named);
        all.extend(waits.map(|sql| {
            format!(
                "NOT EXISTS (SELECT {})",
                sql.replace("{id}", &format!("{table}.id"))
            )
        }));
        all.join(" AND ")
    }

    /// How many are to be put aside, counted no further than one more than `most`.
    pub async fn count_due(&self, db: &Reader, before: Timestamp, most: i64) -> Result<i64> {
        let mut params = Params::default();
        let which = self.which(db, before, &mut params);
        let sql = format!(
            "SELECT count(*) FROM (SELECT FROM {} WHERE {which} LIMIT {}) AS counted",
            hot_side(self.table),
            most + 1
        );
        db.scalar_of(&sql, &params.refs().collect::<Vec<_>>()).await
    }

    /// Puts the next of them aside, so many at most, each with all that is its own.
    pub async fn put_away(&self, cx: &Context, page: Before) -> Result<PutAway> {
        let caller = Caller::system("roka.warm");
        let found: Vec<One> = {
            let db = Reader::begin(cx, caller.clone(), action(self.kind)).await?;
            let mut params = Params::default();
            let which = self.which(&db, page.at, &mut params);
            let after = page.after.map(|(at, id)| {
                if self.only_added {
                    return format!(" AND id > {}", params.add(id));
                }
                let (at, id) = (params.add(at), params.add(id));
                format!(" AND ({}, id) > ({at}, {id})", self.moment)
            });
            let by = if self.only_added {
                String::new()
            } else {
                format!("{}, ", self.moment)
            };
            let sql = format!(
                "SELECT id, {moment} AS at FROM {} WHERE {which}{} ORDER BY {by}id LIMIT {TOGETHER}",
                hot_side(self.table),
                after.unwrap_or_default(),
                moment = self.moment,
            );
            db.all_of(&sql, &params.refs().collect::<Vec<_>>()).await?
        };
        let mut all = PutAway {
            after: found.last().map(|one| (one.at, one.id)),
            ..PutAway::default()
        };
        if found.is_empty() {
            return Ok(all);
        }
        self.make(cx).await?;
        let mut wrong = None;
        // Where not all of them can go they are tried in halves: one that cannot is found by itself, and holds up none of the others.
        let mut some: Vec<Vec<Uuid>> = vec![found.into_iter().map(|one| one.id).collect()];
        while let Some(mut ids) = some.pop() {
            match self.go(cx, &caller, page.at, &ids).await {
                Ok(done) => {
                    all.moved += done.moved;
                    for (table, its) in done.held.as_object().into_iter().flatten() {
                        let n = its.as_array().map_or(0, Vec::len);
                        *all.held.entry(table.clone()).or_default() +=
                            i64::try_from(n).unwrap_or(i64::MAX);
                    }
                }
                Err(error) if error.is_database_away() || error.is_out_of_room() => {
                    return Err(error);
                }
                Err(_) if ids.len() > 1 => {
                    let more = ids.split_off(ids.len() / 2);
                    some.extend([more, ids]);
                }
                Err(error) => wrong = wrong.or(Some(error)),
            }
        }
        wrong.map_or(Ok(all), Err)
    }

    async fn make(&self, cx: &Context) -> Result<()> {
        let db = cx.write.get().await?;
        db.query_one("SELECT roka.warm_make($1)", &[&self.kind])
            .await?;
        Ok(())
    }

    async fn go(
        &self,
        cx: &Context,
        caller: &Caller,
        at: Timestamp,
        ids: &[Uuid],
    ) -> Result<Moved> {
        let work = |tx: Tx| async move {
            tx.has_the_turn(true).await?;
            let mut params = Params::default();
            let which = self.which(&tx, at, &mut params);
            let sql = format!(
                "SELECT id FROM {table} WHERE id = ANY ({}) AND {which} ORDER BY id{lock}",
                params.add(ids.to_vec()),
                lock = if self.only_added {
                    ""
                } else {
                    " FOR UPDATE SKIP LOCKED"
                },
                table = hot_side(self.table),
            );
            let rows = tx.rows_of(&sql, &params.refs().collect::<Vec<_>>()).await?;
            let still: Vec<Uuid> = rows
                .iter()
                .map(|row| row.try_get(0))
                .collect::<Result<_, _>>()?;
            let done: Moved = tx
                .one(
                    "SELECT moved, held FROM roka.warm_move($1, $2, true, $3)",
                    &[&self.kind, &still, &tx.now()],
                )
                .await?;
            if done.moved > 0 && self.named {
                tx.changed(Topic::new(self.kind));
            }
            Ok(done)
        };
        cx.transaction(caller, &action(self.kind), work).await
    }
}

impl Reader {
    /// The kinds of which something is old, in this database.
    #[doc(hidden)]
    pub async fn have_old(&self) -> Result<Vec<HasOld>> {
        let sql = "SELECT kind, \"table\" AS beside, moment FROM roka.warm_link WHERE nth = 0 AND to_regclass(roka.warm_of(\"table\")) IS NOT NULL ORDER BY kind";
        self.all(sql, &[]).await
    }

    /// How many rows a table has beside what is old; counted no further than one more than `most`.
    #[doc(hidden)]
    pub async fn count_not_old(&self, table: &str, most: i64) -> Result<i64> {
        let sql = format!(
            "SELECT count(*) FROM (SELECT FROM {} LIMIT {}) AS counted",
            hot_side(table),
            most + 1
        );
        self.scalar_of(&sql, &[]).await
    }

    /// How many of a kind are old: all, or those done with since then; counted no further than one more than `most`.
    #[doc(hidden)]
    pub async fn count_old(&self, of: &HasOld, since: Option<Timestamp>, most: i64) -> Result<i64> {
        let sql = format!(
            "SELECT count(*) FROM (SELECT FROM {} WHERE $1::timestamptz IS NULL OR {} >= $1 LIMIT {}) AS counted",
            warm_side(&of.beside),
            of.moment,
            most + 1
        );
        self.scalar_of(&sql, &[&since]).await
    }

    /// The next of a kind that are to come back: all, or those done with since then.
    #[doc(hidden)]
    pub async fn next_to_come_back(
        &self,
        of: &HasOld,
        since: Option<Timestamp>,
    ) -> Result<Vec<Uuid>> {
        let which = match since {
            Some(_) => format!("{} >= $1", of.moment),
            None => "$1::timestamptz IS NULL".to_owned(),
        };
        let sql = format!(
            "SELECT id FROM {} WHERE {which} LIMIT {TOGETHER}",
            warm_side(&of.beside)
        );
        let rows = self.rows_of(&sql, &[&since]).await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// How many of a kind lie in blocks, and how many are not pressed because what came out was not what went in.
    #[doc(hidden)]
    pub async fn count_pressed(&self, kind: &str) -> Result<(i64, i64)> {
        let sql = "SELECT coalesce((SELECT sum(b.records)::bigint - (SELECT count(*) FROM roka_cold.void v JOIN roka_cold.block o ON o.id = v.block WHERE o.kind = $1) FROM roka_cold.block b WHERE b.kind = $1), 0), (SELECT count(*) FROM roka_cold.stays s WHERE s.kind = $1)";
        let rows = self.rows_of(sql, &[&kind]).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        Ok((row.try_get(0)?, row.try_get(1)?))
    }

    /// Since when one of a kind has been old, and whether the caller may bring it back.
    pub(crate) async fn old<T: Resource>(&self, id: Uuid) -> Result<Option<Old>> {
        let since: Option<Timestamp> = self
            .scalar_of("SELECT roka.warm_since($1, $2)", &[&T::TABLE, &id])
            .await?;
        Ok(since.map(|since| Old {
            since,
            may_bring_back: self.reach(MANAGE_OLD).everything,
        }))
    }
}

/// As [`Tx::nothing_moves`], for what sends its statements by itself.
pub const NOTHING_MOVES: &str =
    "SELECT pg_advisory_xact_lock_shared(hashtextextended('roka.old', 0))";

/// How deep what one names names another in its turn.
const DEEPEST: usize = 20;

impl Tx {
    /// Brings back some of a kind with all that is theirs, and before them what they point to that is old too; how many records.
    /// Kept: from now on it is counted anew how long they are done with.
    #[doc(hidden)]
    pub async fn bring_back(&self, kind: &str, ids: Vec<Uuid>, kept: bool) -> Result<i64> {
        self.has_the_turn(true).await?;
        let mut layers = vec![BTreeMap::from([(kind.to_owned(), ids)])];
        while let Some(last) = layers.last() {
            let mut next: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
            for (kind, ids) in last {
                self.out_of_blocks(kind, ids).await?;
                let sql = "SELECT needed_kind, id FROM roka.warm_needed($1, $2)";
                let needed: Vec<Needed> = self.all(sql, &[kind, ids]).await?;
                for one in needed {
                    let its = next.entry(one.needed_kind).or_default();
                    if !its.contains(&one.id) {
                        its.push(one.id);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            if layers.len() == DEEPEST {
                return Err(
                    anyhow::anyhow!("what is old points to itself in a circle: {kind}").into(),
                );
            }
            layers.push(next);
        }
        let mut back = 0;
        for (kind, ids) in layers.into_iter().rev().flatten() {
            if kept {
                let sql = "INSERT INTO roka.warm_brought_back (kind, record_id, at) SELECT $1, id, $3 FROM unnest($2::uuid[]) AS id ON CONFLICT (kind, record_id) DO UPDATE SET at = excluded.at";
                self.execute(sql, &[&kind, &ids, &self.now()]).await?;
            }
            let sql = "SELECT moved, held FROM roka.warm_move($1, $2, false, $3)";
            let done: Moved = self.one(sql, &[&kind, &ids, &self.now()]).await?;
            if done.moved > 0 && self.context().kinds.get(&kind).is_some() {
                self.changed(Topic::new(kind.clone()));
                for id in ids {
                    self.changed(Topic::of(&kind, id));
                }
            }
            back += done.moved;
        }
        Ok(back)
    }

    /// From here until this is over nothing is put aside or brought back, so that what follows meets each row where it is. Before all
    /// else: a row that is waited for while it moves is found on neither side.
    #[doc(hidden)]
    pub async fn nothing_moves(&self) -> Result<()> {
        self.has_the_turn(false).await
    }
    pub(crate) async fn has_the_turn(&self, moves: bool) -> Result<()> {
        let sql = if moves {
            "SELECT pg_advisory_xact_lock(hashtextextended('roka.old', 0))"
        } else {
            NOTHING_MOVES
        };
        self.rows_of(sql, &[]).await?;
        Ok(())
    }

    /// The records of a kind that something is put under are none that is old, and stay so until this is over.
    pub(crate) async fn not_under_old(&self, table: &'static str, ids: Vec<Uuid>) -> Result<()> {
        if ids.is_empty() || !self.context().kinds.may_be_old(table) {
            return Ok(());
        }
        let sql = format!(
            "SELECT id FROM {} WHERE id = ANY ($1) ORDER BY id FOR KEY SHARE",
            hot_side(table)
        );
        let hot = self.rows_of(&sql, &[&ids]).await?.len();
        if hot == ids.len() {
            return Ok(());
        }
        let sql = format!(
            "SELECT EXISTS (SELECT FROM {table} WHERE id = ANY ($1) AND {})",
            is_old(table)
        );
        let old = self.rows_about(table, &ids, &sql, &[&ids]).await?;
        match old.first().map(|row| row.try_get(0)).transpose()? {
            Some(true) => Err(record_is_old().into()),
            Some(false) | None => Ok(()),
        }
    }
}

pub(crate) fn record_is_old() -> Refusal {
    Refusal::new(422, "record_is_old")
}

/// That a record is old: since when, and whether the caller may bring it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, crate::Schema)]
pub struct Old {
    pub since: Timestamp,
    pub may_bring_back: bool,
}
