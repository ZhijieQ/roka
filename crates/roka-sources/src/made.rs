use std::{
    cmp::Ordering,
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use roka_core::Refusal;
use serde_json::{Value as Json, json};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::{
    Cell, InCell as _, Rows,
    error::Failure,
    kind::Kind,
    statement::{Read, Select, Set, Where, Write},
};

pub(crate) type Said = Arc<Mutex<Vec<Json>>>;

pub struct Asked<'a> {
    pub sql: &'a str,
    pub with: &'a [Cell],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Rows(Rows),
    Changed(u64),
}

impl Answer {
    pub fn rows<T: crate::Rowed>(all: impl IntoIterator<Item = T>) -> Self {
        Self::Rows(Rows::given(all))
    }
}

pub(crate) type Answers = Arc<dyn Fn(Asked<'_>) -> Option<Answer> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Table {
    pub columns: Vec<&'static str>,
    pub id: &'static str,
    pub version: Option<&'static str>,
    pub rows: Vec<Vec<Cell>>,
}

pub(crate) type Tables = BTreeMap<&'static str, Arc<Table>>;

pub(crate) struct Store {
    source: &'static str,
    kind: Kind,
    tables: Mutex<Tables>,
    turn: Arc<tokio::sync::Mutex<()>>,
    answers: Option<Answers>,
}

impl Store {
    pub(crate) fn new(
        source: &'static str,
        kind: Kind,
        tables: Tables,
        answers: Option<Answers>,
    ) -> Self {
        Self {
            source,
            kind,
            tables: Mutex::new(tables),
            turn: Arc::default(),
            answers,
        }
    }
    fn tables(&self) -> MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Trip {
    store: Arc<Store>,
    tables: Mutex<Tables>,
    _turn: Option<OwnedMutexGuard<()>>,
    said: Said,
}

fn unanswered(source: &str) -> Failure {
    Refusal::new(422, format!("{source}_not_simulated")).into()
}

impl Trip {
    pub(crate) async fn begin(store: &Arc<Store>, said: &Said, writes: bool) -> Self {
        let turn = match writes {
            true => Some(store.turn.clone().lock_owned().await),
            false => None,
        };
        let tables = store.tables().clone();
        Self {
            store: store.clone(),
            tables: Mutex::new(tables),
            _turn: turn,
            said: said.clone(),
        }
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hears(&self, sql: &str, with: &[Cell]) {
        let with: Vec<_> = with.iter().map(Cell::in_words).collect();
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        said.push(json!({"sql": sql, "with": with}));
    }

    pub(crate) fn answer(&self, sql: &str, with: &[Cell]) -> Result<Answer, Failure> {
        self.hears(sql, with);
        let answers = self.store.answers.as_ref();
        let answer = answers.and_then(|answers| answers(Asked { sql, with }));
        answer.ok_or_else(|| unanswered(self.store.source))
    }

    fn table(&self, name: &str) -> Result<Arc<Table>, Failure> {
        let there = self.tables().get(name).cloned();
        there.ok_or_else(|| unanswered(self.store.source))
    }

    pub(crate) fn read(&self, read: &Read) -> Result<Rows, Failure> {
        let text = read.text(self.store.kind);
        self.hears(&text.sql, &text.with);
        match read {
            Read::Rows(select) => Ok(self.table(select.table)?.select(select, self.store.kind)),
            Read::Count {
                table,
                wanted,
                most,
            } => {
                let table = self.table(table)?;
                let there = table.rows.iter().filter(|row| table.fits(row, wanted));
                let there = there.take(usize::try_from(*most).unwrap_or(usize::MAX));
                let there = i64::try_from(there.count()).unwrap_or(i64::MAX);
                Ok(Rows::given([(there,)]))
            }
        }
    }

    pub(crate) fn write(&self, write: &Write) -> Result<(u64, Option<Cell>), Failure> {
        let text = write.text(self.store.kind);
        self.hears(&text.sql, &text.with);
        let name = match write {
            Write::Insert { table, .. }
            | Write::Update { table, .. }
            | Write::Delete { table, .. } => *table,
        };
        let mut table = Table::clone(&*self.table(name)?);
        let done = match write {
            Write::Insert { set, .. } => (1, Some(table.insert(set)?)),
            Write::Update {
                set,
                counts,
                wanted,
                ..
            } => (table.update(set, *counts, wanted), None),
            Write::Delete { wanted, .. } => (table.delete(wanted), None),
        };
        self.tables().insert(name, Arc::new(table));
        Ok(done)
    }

    pub(crate) fn commit(&self) {
        let now = self.tables().clone();
        *self.store.tables() = now;
    }
}

impl Table {
    fn cell(&self, row: &[Cell], column: &str) -> Cell {
        let at = self.columns.iter().position(|name| *name == column);
        let cell = at.and_then(|at| row.get(at));
        cell.cloned().unwrap_or(Cell::Null)
    }
    fn fits(&self, row: &[Cell], wanted: &Where) -> bool {
        wanted.holds(&|column: &str| self.cell(row, column)) == Some(true)
    }

    fn select(&self, select: &Select, kind: Kind) -> Rows {
        let all = self
            .rows
            .iter()
            .filter(|row| self.fits(row, &select.wanted));
        let mut all: Vec<_> = all.collect();
        all.sort_by(|a, b| {
            let by = select.order.iter().map(|(column, down)| {
                let (a, b) = (self.cell(a, column), self.cell(b, column));
                let empty_last = kind.empty_comes_last(*down);
                match (a.is_null(), b.is_null()) {
                    (true, true) => Ordering::Equal,
                    (true, false) if empty_last => Ordering::Greater,
                    (true, false) => Ordering::Less,
                    (false, true) if empty_last => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    (false, false) => {
                        let by = a.against(&b).unwrap_or(Ordering::Equal);
                        if *down { by.reverse() } else { by }
                    }
                }
            });
            by.fold(Ordering::Equal, Ordering::then)
        });
        let from = usize::try_from(select.offset).unwrap_or(0);
        let most = select.limit.and_then(|most| usize::try_from(most).ok());
        let some = all.into_iter().skip(from).take(most.unwrap_or(usize::MAX));
        let fields = select.columns.iter().map(|(field, _)| (*field).to_owned());
        let tells = (0..select.tells.len()).map(|nth| format!("tells{nth}"));
        Rows {
            columns: fields.chain(tells).collect(),
            rows: some
                .map(|row| {
                    let cells = select
                        .columns
                        .iter()
                        .map(|(_, column)| self.cell(row, column));
                    let tells = select.tells.iter();
                    let tells = tells.map(|tells| Cell::Truth(self.fits(row, tells)));
                    cells.chain(tells).collect()
                })
                .collect(),
        }
    }

    fn insert(&mut self, set: &[Set]) -> Result<Cell, Failure> {
        let given = |column: &str| {
            let there = set.iter().find(|(name, _)| *name == column);
            there.map(|(_, value)| value.clone())
        };
        let id = given(self.id).unwrap_or_else(|| self.next_id());
        let is_there = |row: &Vec<Cell>| self.cell(row, self.id) == id;
        if self.rows.iter().any(is_there) {
            return Err(Refusal::conflict("already_exists").into());
        }
        let row = self.columns.iter().map(|column| {
            if *column == self.id {
                id.clone()
            } else if self.version == Some(*column) {
                given(column).unwrap_or(Cell::Int(1))
            } else {
                given(column).unwrap_or(Cell::Null)
            }
        });
        let row = row.collect();
        self.rows.push(row);
        Ok(id)
    }

    fn next_id(&self) -> Cell {
        let ids = self.rows.iter().map(|row| self.cell(row, self.id));
        let ids: Vec<_> = ids.collect();
        if let Some(Cell::Uuid(_)) = ids.first() {
            return Cell::Uuid(Uuid::new_v4());
        }
        if let Some(Cell::Text(_)) = ids.first() {
            return Cell::Text(Uuid::new_v4().to_string());
        }
        let last = ids.iter().filter_map(i64::out_of).max();
        Cell::Int(last.unwrap_or(0) + 1)
    }

    fn update(&mut self, set: &[Set], counts: Option<&str>, wanted: &Where) -> u64 {
        let there = std::mem::take(&mut self.rows);
        let mut changed = 0;
        for mut row in there {
            if self.fits(&row, wanted) {
                changed += 1;
                let version = counts.map(|column| (column, self.cell(&row, column)));
                let counted = version.map(|(column, was)| {
                    let next = i64::out_of(&was).map(|n| Cell::Int(n + 1));
                    (column, next.unwrap_or(was))
                });
                let all = set.iter().map(|(column, value)| (*column, value.clone()));
                for (column, value) in all.chain(counted) {
                    let at = self.columns.iter().position(|name| *name == column);
                    if let Some(there) = at.and_then(|at| row.get_mut(at)) {
                        *there = value;
                    }
                }
            }
            self.rows.push(row);
        }
        changed
    }

    fn delete(&mut self, wanted: &Where) -> u64 {
        let there = std::mem::take(&mut self.rows);
        let before = there.len();
        let stays = there.into_iter().filter(|row| !self.fits(row, wanted));
        let stays: Vec<_> = stays.collect();
        self.rows = stays;
        (before - self.rows.len()) as u64
    }
}
