use std::sync::Arc;

use crate::{Cell, InCell, error::Unfit};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub(crate) columns: Arc<[String]>,
    pub(crate) rows: Vec<Vec<Cell>>,
}

impl Rows {
    pub(crate) fn read<T: Rowed>(&self) -> Result<Vec<T>, Unfit> {
        let each = self.rows.iter().map(|cells| {
            T::read(&Row {
                columns: &self.columns,
                cells,
            })
        });
        each.collect()
    }
    pub fn given<T: Rowed>(all: impl IntoIterator<Item = T>) -> Self {
        Self {
            columns: T::names().iter().map(|name| (*name).to_owned()).collect(),
            rows: all.into_iter().map(|one| one.cells()).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub(crate) columns: &'a [String],
    pub(crate) cells: &'a [Cell],
}

impl Row<'_> {
    pub fn named<V: InCell>(&self, nth: usize, name: &str) -> Result<V, Unfit> {
        let is_it = |at: &usize| self.columns.get(*at).is_some_and(|there| there == name);
        let at = Some(nth).filter(is_it);
        let at = at.or_else(|| self.columns.iter().position(|there| there == name));
        let cell = at.and_then(|at| self.cells.get(at));
        let cell = cell.ok_or_else(|| Unfit(format!("there is no column {name}")))?;
        V::out_of(cell).ok_or_else(|| Unfit(format!("the column {name} holds another kind")))
    }
    pub fn nth<V: InCell>(&self, nth: usize) -> Result<V, Unfit> {
        let cell = self.cells.get(nth);
        let cell = cell.ok_or_else(|| Unfit(format!("there are only {nth} columns")))?;
        V::out_of(cell).ok_or_else(|| Unfit(format!("column {} holds another kind", nth + 1)))
    }
}

pub trait Rowed: Sized + Send + 'static {
    fn names() -> &'static [&'static str];
    fn read(row: &Row<'_>) -> Result<Self, Unfit>;
    fn cells(&self) -> Vec<Cell>;
}

macro_rules! tuples {
    ($(($($v:ident $nth:tt),+)),*) => {$(
        impl<$($v: InCell),+> Rowed for ($($v,)+) {
            fn names() -> &'static [&'static str] {
                &[$(stringify!($v)),+]
            }
            fn read(row: &Row<'_>) -> Result<Self, Unfit> {
                Ok(($(row.nth::<$v>($nth)?,)+))
            }
            fn cells(&self) -> Vec<Cell> {
                vec![$(self.$nth.cell()),+]
            }
        }
    )*};
}
tuples!((A 0), (A 0, B 1), (A 0, B 1, C 2), (A 0, B 1, C 2, D 3));
