use uuid::Uuid;

use crate::{
    Column, Field, Id, Params, Reader, Resource, Result, Rule, Topic, field::not_by_ruled,
};

/// Which records of a kind: an [`Id`], several, or a [`Rule`], as
/// `Order::status.is(Status::Placed).sort_down(Order::placed_at).first(20)`. Without an order they come in that of their ids,
/// which is that in which they were made.
pub struct Which<T> {
    by: By<T>,
    sorts: Vec<Sort>,
    most: Option<u32>,
}

enum By<T> {
    One(Id<T>),
    These(Vec<Id<T>>),
    Those(Box<Rule<T>>),
}

struct Sort {
    name: &'static str,
    columns: Vec<String>,
    down: bool,
}

impl<T> From<By<T>> for Which<T> {
    fn from(by: By<T>) -> Self {
        Self {
            by,
            sorts: Vec::new(),
            most: None,
        }
    }
}
impl<T> From<Id<T>> for Which<T> {
    fn from(id: Id<T>) -> Self {
        By::One(id).into()
    }
}
impl<T> From<Vec<Id<T>>> for Which<T> {
    fn from(mut ids: Vec<Id<T>>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        By::These(ids).into()
    }
}
impl<T> From<&[Id<T>]> for Which<T> {
    fn from(ids: &[Id<T>]) -> Self {
        ids.to_vec().into()
    }
}
impl<T> From<&Vec<Id<T>>> for Which<T> {
    fn from(ids: &Vec<Id<T>>) -> Self {
        ids.clone().into()
    }
}
impl<T> From<Rule<T>> for Which<T> {
    fn from(rule: Rule<T>) -> Self {
        By::Those(Box::new(rule)).into()
    }
}

impl<T> Which<T> {
    /// In the order of a field, the smallest first, those without it last; of several, by the first said first. An index that
    /// begins with the field serves it.
    #[must_use]
    pub fn sort<V: Field>(self, by: Column<T, V>) -> Self {
        self.sorted(by, false)
    }
    /// The same, the largest first, and those without it before them.
    #[must_use]
    pub fn sort_down<V: Field>(self, by: Column<T, V>) -> Self {
        self.sorted(by, true)
    }
    fn sorted<V: Field>(mut self, by: Column<T, V>, down: bool) -> Self {
        self.sorts.push(Sort {
            name: by.name,
            columns: by.ordered_by(),
            down,
        });
        self
    }
    /// So many of them and no more, the first in their order.
    #[must_use]
    pub fn first(mut self, most: u32) -> Self {
        self.most = Some(most);
        self
    }

    pub(crate) fn only_one(mut self) -> Self {
        self.most = match (&self.by, self.sorts.is_empty()) {
            (By::One(_), _) => None,
            (_, true) => Some(2),
            (_, false) => Some(1),
        };
        self
    }
    pub(crate) fn is_sorted(&self) -> bool {
        !self.sorts.is_empty()
    }
    pub(crate) fn is_limited(&self) -> bool {
        self.most.is_some()
    }
    pub(crate) fn named(&self) -> Option<usize> {
        match &self.by {
            By::One(_) => Some(1),
            By::These(ids) => Some(ids.len()),
            By::Those(_) => None,
        }
    }
    pub(crate) fn one(&self) -> Option<Uuid> {
        match &self.by {
            By::One(id) => Some(Uuid::from(*id)),
            By::These(_) | By::Those(_) => None,
        }
    }
    pub(crate) fn ids(&self) -> Option<Vec<Uuid>> {
        match &self.by {
            By::One(id) => Some(vec![Uuid::from(*id)]),
            By::These(ids) => Some(ids.iter().map(|id| Uuid::from(*id)).collect()),
            By::Those(_) => None,
        }
    }
    fn reads(&self) -> impl Iterator<Item = &'static str> {
        let by = match &self.by {
            By::Those(rule) => rule.reads(),
            By::One(_) | By::These(_) => &[],
        };
        by.iter().copied().chain(self.sorts.iter().map(|s| s.name))
    }

    pub(crate) fn order(&self) -> String {
        let way = |down: bool| if down { " DESC" } else { "" };
        let mut all: Vec<_> = self
            .sorts
            .iter()
            .flat_map(|s| s.columns.iter().map(|c| format!("{c}{}", way(s.down))))
            .collect();
        all.push(format!(
            "id{}",
            way(self.sorts.last().is_some_and(|s| s.down))
        ));
        all.join(", ")
    }
    pub(crate) fn tail(&self) -> String {
        let order = match &self.by {
            By::One(_) => String::new(),
            By::These(_) | By::Those(_) => format!(" ORDER BY {}", self.order()),
        };
        match self.most {
            None => order,
            Some(most) => format!("{order} LIMIT {most}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sight {
    His,
    Whole,
}

impl Reader {
    pub(crate) async fn undo_those<T: Resource>(&self, which: &Which<T>) -> Result<bool> {
        match &which.by {
            By::Those(rule) => self.undo_by(rule).await,
            By::One(_) | By::These(_) => Ok(false),
        }
    }

    pub(crate) fn meant<T: Resource>(
        &self,
        which: &Which<T>,
        sight: Sight,
        params: &mut Params,
    ) -> Result<String> {
        self.known::<T>()?;
        if sight == Sight::His {
            not_by_ruled::<T>(which.reads())?;
        }
        let those = match &which.by {
            By::One(id) => {
                self.hears(*id);
                format!("id = {}", params.add(*id))
            }
            By::These(ids) => {
                let ids: Vec<Uuid> = ids.iter().map(|id| Uuid::from(*id)).collect();
                self.watch_these::<T>(ids.iter().copied());
                format!("id = ANY ({})", params.add(ids))
            }
            By::Those(rule) => {
                self.hears(Topic::new(T::NAME));
                self.rule(rule, params)
            }
        };
        Ok(match sight {
            Sight::Whole => match T::AMONG {
                Some((column, word)) => format!("{those} AND {column} = {}", params.add(word)),
                None => those,
            },
            Sight::His => format!("{those} AND {}", self.rule(&T::visible(), params)),
        })
    }

    pub(crate) fn watch_table(&self, table: &str) {
        let kinds = &self.context().kinds;
        if let Some(part) = kinds.parts().find(|part| part.table == table) {
            return self.hears(Topic::new(part.of));
        }
        for kind in kinds
            .all()
            .filter(|kind| kind.table == table && !kind.shown_only)
        {
            self.hears(Topic::new(kind.name));
        }
    }
    pub(crate) fn watch_called(&self, table: &str, ids: &[Uuid]) {
        match self.kind_told(table) {
            Some(kind) if ids.len() <= 100 => {
                ids.iter().for_each(|id| self.hears(Topic::of(kind, *id)));
            }
            _ => self.watch_table(table),
        }
    }
    /// The kind that what is changed in this table is told of: of two that look at one table, the one that is written.
    #[doc(hidden)]
    pub fn kind_told(&self, table: &str) -> Option<&'static str> {
        let kinds = &self.context().kinds;
        let part = kinds.parts().find(|part| part.table == table);
        let mut all = kinds.all().filter(|kind| kind.table == table);
        let kind = all.find(|kind| !kind.shown_only);
        part.map(|part| part.of).or(kind.map(|kind| kind.name))
    }

    pub(crate) fn watch_these<T: Resource>(&self, ids: impl ExactSizeIterator<Item = Uuid>) {
        if ids.len() > 100 {
            self.hears(Topic::new(T::NAME));
        } else {
            ids.for_each(|id| self.hears(Topic::of(T::NAME, id)));
        }
    }
}
