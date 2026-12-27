//! What goes on by itself the moment a condition begins to hold of a record, in the transaction that made it hold: said once, and
//! not behind each thing that may make it so.

use std::{collections::BTreeSet, sync::Arc};

use futures_util::future::BoxFuture;
use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Asked, Caller, Code, Column, Kinds, Origin, Params, Places, Refusal, Resource, Result, Rule,
    Tx, anyone, rule::Here, which::Sight,
};

type Does<T> = Arc<dyn Fn(Tx, T) -> BoxFuture<'static, Result<()>> + Send + Sync>;
type OrElse<T> = Arc<dyn Fn(Tx, T, Refusal) -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// The moment `holds` begins to hold of a record of this kind, `does` goes on with it: before the transaction that made it so is
/// committed, as whoever made it so, with the record locked. Of any kind there is, also another module's, which need not know.
///
/// It begins to hold where it did not before what this transaction did to the record, and does by the end; of one made here, where
/// it does by the end. It is asked of the record and its parts ([`crate::having`]), and of the records of other kinds that point to it
/// where that is said: [`Whenever::by`]. Who is calling, what he may and what time it is are not asked: for a time that is over there
/// are deadlines. What a statement of one's own changes past Roka ([`Tx::unchecked`]) is not noticed.
///
/// ```ignore
/// Module::new("shop").whenever(
///     Whenever::new("orders.paid", having(Line::open.is(false)).and(Order::paid_at.is_missing()), |tx, mut order: Order| async move {
///         order.paid_at = Some(tx.now());
///         tx.save(&mut order).await
///     })
/// )
/// ```
pub struct Whenever<T> {
    name: &'static str,
    holds: Arc<Rule<T>>,
    by: Vec<By>,
    refuses: Vec<Code>,
    does: Does<T>,
    or_else: Option<OrElse<T>>,
}

/// Records of another kind whose `column` names the one it is about.
#[derive(Clone, Copy)]
struct By {
    kind: &'static str,
    table: &'static str,
    column: &'static str,
}

impl<T: Resource> Whenever<T> {
    /// `name` is what stands in the audit of what `does` does: `orders.release_paid`. Where `does` refuses, all of the transaction
    /// is refused so: neither side has changed.
    pub fn new<F, Fut>(name: &'static str, holds: Rule<T>, does: F) -> Self
    where
        F: Fn(Tx, T) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            name,
            holds: Arc::new(holds),
            by: Vec::new(),
            refuses: Vec::new(),
            does: Arc::new(move |tx, it| Box::pin(does(tx, it))),
            or_else: None,
        }
    }

    /// The condition looks at the records of another kind too, whose `column` names this one ([`crate::named_by`]): it is asked again
    /// where one of them comes, changes or goes. Whoever changes one has the one it names locked before he does, so that of two at once
    /// the second sees what the first did.
    #[must_use]
    pub fn by<O: Resource, V: Into<Option<Uuid>>>(mut self, column: Column<O, V>) -> Self {
        self.by.push(By {
            kind: O::NAME,
            table: O::TABLE,
            column: column.name,
        });
        self
    }

    /// The codes `does` refuses with: whatever makes the condition hold may be refused with them, and the description of the interface
    /// says so. Of what is not said, as of a route, a 500 is made outside of production.
    #[must_use]
    pub fn refuses(mut self, codes: &[impl Into<Code> + Clone]) -> Self {
        self.refuses.extend(codes.iter().cloned().map(Into::into));
        self
    }

    /// Where `does` refuses, nothing of what it did stays, and what made the condition hold does: this puts the record where the
    /// refusal is told, in the same transaction. It is given the record as it is then, locked.
    #[must_use]
    pub fn or_else<F, Fut>(mut self, says: F) -> Self
    where
        F: Fn(Tx, T, Refusal) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.or_else = Some(Arc::new(move |tx, it, no| Box::pin(says(tx, it, no))));
        self
    }

    async fn goes_on(&self, tx: Tx, id: Uuid) -> Result<bool> {
        let Some(it) = self.locked(&tx, id).await? else {
            return Ok(false);
        };
        let Some(or_else) = &self.or_else else {
            (self.does)(tx, it).await?;
            return Ok(true);
        };
        let done = tx.apart((self.does)(tx.clone(), it)).await?;
        if let Err(no) = done
            && let Some(it) = self.locked(&tx, id).await?
        {
            or_else(tx, it, no).await?;
        }
        Ok(true)
    }

    /// The record, if the condition still holds of it.
    async fn locked(&self, tx: &Tx, id: Uuid) -> Result<Option<T>> {
        let holds = self.holds.clone();
        let it = Rule::new(Vec::new(), move |asked| {
            let (id, its) = (asked.params.add(id), holds.sql(asked));
            format!("{}id = {id} AND {its}", asked.prefix)
        });
        // It goes on by itself, whatever he may: the audit says by which condition.
        let (all, why) = (anyone().into(), Some(self.name));
        let its = tx.lock_them(it.into(), &all, Sight::Whole, why).await?;
        let it = its.into_iter().next();
        if let Some(it) = &it {
            tx.handed_on(it);
        }
        Ok(it)
    }
}

type GoesOn = dyn Fn(Tx, Uuid) -> BoxFuture<'static, Result<bool>> + Send + Sync;

/// One without its type.
#[derive(Clone)]
pub struct Watched {
    name: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) table: &'static str,
    says: Arc<dyn Fn(&mut Asked<'_>) -> String + Send + Sync>,
    broken: Option<String>,
    searched: Vec<(&'static str, &'static str)>,
    by: Vec<By>,
    refuses: Vec<Code>,
    pub(crate) goes_on: Arc<GoesOn>,
}

impl<T: Resource> From<Whenever<T>> for Watched {
    fn from(one: Whenever<T>) -> Self {
        let holds = one.holds.clone();
        Self {
            name: one.name,
            kind: T::NAME,
            table: T::TABLE,
            broken: holds.broken().map(str::to_owned),
            searched: holds.searched().to_vec(),
            by: one.by.clone(),
            refuses: one.refuses.clone(),
            says: Arc::new(move |asked| holds.sql(asked)),
            goes_on: {
                let one = Arc::new(one);
                Arc::new(move |tx, id| {
                    let one = one.clone();
                    Box::pin(async move { one.goes_on(tx, id).await })
                })
            },
        }
    }
}

impl Watched {
    /// What it is called.
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// The codes it refuses with.
    pub fn refuses(&self) -> &[Code] {
        &self.refuses
    }
    /// The columns it looks rows up by: (table, column).
    pub fn searched(&self) -> &[(&'static str, &'static str)] {
        &self.searched
    }

    pub(crate) fn asked(&self, here: Here<'_>, params: &mut Params) -> String {
        (self.says)(&mut Asked {
            caller: here.caller,
            now: here.now,
            params,
            prefix: &format!("{}.", self.table),
            places: here.places,
            turn: None,
            denied: false,
            somebody: None,
            unshared: false,
        })
    }

    /// What is wrong with it, where there are these kinds of records.
    pub fn wrong(&self, kinds: &Kinds) -> Option<String> {
        if let Some(said) = &self.broken {
            return Some(said.clone());
        }
        if kinds.get(self.kind).is_none() {
            return Some(format!(
                "it is over a {}, which is no kind of record known here (Module::resource)",
                self.kind
            ));
        }
        if let Some(by) = self.by.iter().find(|by| kinds.get(by.kind).is_none()) {
            return Some(format!(
                "it looks at a {}, which is no kind of record known here (Module::resource)",
                by.kind
            ));
        }
        let places = Places::default();
        let said = |caller: &Caller, now| {
            let here = Here {
                caller,
                now,
                places: &places,
            };
            let mut params = Params::default();
            let sql = self.asked(here, &mut params);
            format!("{sql} {:?}", params.refs().collect::<Vec<_>>())
        };
        let (system, nobody) = (
            Caller::system("a start"),
            Caller::anonymous(Origin::default()),
        );
        let (once, later) = (Timestamp::UNIX_EPOCH, Timestamp::MAX);
        let its = said(&system, once);
        if its != said(&nobody, once) {
            return Some("its condition asks who is calling or what he may".to_owned());
        }
        if its != said(&system, later) {
            return Some("its condition asks what time it is: take a deadline".to_owned());
        }
        let own = |table: &str| {
            let part = |part: &crate::PartKind| part.table == table && part.of == self.kind;
            table == self.table || kinds.parts().any(part)
        };
        let unseen = kinds
            .tables_in(&its)
            .into_iter()
            .find(|table| !own(table) && !self.by.iter().any(|by| by.table == table));
        unseen.map(|table| {
            format!("its condition looks at {table}, whose changes it does not see: Whenever::by")
        })
    }
}

impl Kinds {
    pub fn add_whenever(&mut self, one: Watched) {
        self.whenever.push(one);
    }
    pub fn whenever(&self) -> &[Watched] {
        &self.whenever
    }
    pub(crate) fn is_watched(&self, kind: &str) -> bool {
        self.whenever.iter().any(|one| one.kind == kind)
    }
    /// The kinds conditions are over that look at the records of this kind too, each with the column that names them.
    pub(crate) fn looked_at_by(
        &self,
        kind: &str,
    ) -> BTreeSet<(&'static str, &'static str, &'static str)> {
        let each = self.whenever.iter().flat_map(|one| {
            let by = one.by.iter().filter(|by| by.kind == kind);
            by.map(|by| (one.kind, one.table, by.column))
        });
        each.collect()
    }
}
