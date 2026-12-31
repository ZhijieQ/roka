use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    sync::Arc,
};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Account, Caller, Callers, Column, Field, Held, Id, IsAccount, Params, Part, Permission, Place,
    Places, Reach, Record, Sits, StandsFor, Which, crowd::Seat, record::Ordered, rights::Known,
};

/// A table of which each row is something by itself, with an `id`: it is opened, locked, listed and shared by its rule.
pub trait Resource: Record + serde::Serialize {
    /// What it is called in the audit and where changes are told: `order`.
    const NAME: &'static str;
    /// With its schema: `shop.orders`.
    const TABLE: &'static str;
    /// One of them can be shared with somebody by itself; its module says so too, with `shareable`.
    const SHAREABLE: bool = false;
    /// Another look at the rows of another kind, for those who see less of them: a person by name only. Nothing is ever done to it,
    /// so nothing is told of it either; what writes one does not compile.
    const SHOWN_ONLY: bool = false;
    /// Guests have the files of those they see, too: accounts that are let in only where a route says so
    /// (`Route::for_guests`). Else the files of these are not there for a guest, whatever the rule says.
    const FOR_GUESTS: bool = false;

    /// Several kinds lie in its table, alike in every column, each beside another kind of its own ([`crate::GoesWith`]): the
    /// column that says of which kind a row is, and what it says of this one. [`Resource::visible`] holds it to that.
    const AMONG: Option<(&'static str, &'static str)> = None;

    /// Why what is deleted of it is gone for good. None: it goes into the bin whole, with all that goes with it, and can be taken back by
    /// whoever may delete it.
    const NO_BIN: Option<&'static str> = None;

    /// Whose it is: what a role with the scope [`crate::Scope::Own`] is over.
    fn owner() -> Option<OwnerColumn<Self>> {
        None
    }
    /// The places it belongs to; a role held in any of them is held over it.
    fn places() -> Vec<PlaceColumn<Self>> {
        Vec::new()
    }
    /// Whose personal data it holds: the person it is about (a customer of an order), who is not always its owner (who made it,
    /// who looks after it). His `#[record(personal)]` fields are emptied when he goes, and he is given it when he asks for what is
    /// known of him. None: it is about nobody.
    fn subject() -> Option<OwnerColumn<Self>> {
        None
    }
    /// Who sees it. For all others it is not there.
    fn visible() -> Rule<Self>;
    /// What one is called where another record names it ([`crate::Ref`]): `Some(Store::name.into())`. None: it is named by nothing
    /// that is answered.
    fn label() -> Option<crate::Label<Self>> {
        None
    }
    /// Fields that not everybody who sees it sees whole: `hidden`, `covered`.
    fn fields_seen() -> Vec<crate::FieldRule<Self>> {
        Vec::new()
    }
    /// What can be done with it, by whom and when: told with it where it is opened ([`crate::Reader::open`]). Each is written as a
    /// function of its own, which [`crate::Tx::lock`] takes too.
    fn operations() -> Vec<crate::Operation<Self>> {
        Vec::new()
    }
    /// Steps that one person does not both do with the same record: `&[("payment", "refund"), (MADE, "approve")]`. Whoever did the one
    /// is refused the other (403 `done_by_the_same`), whichever came first, and a page shows it him as what he cannot do. Each is the
    /// name of one of its [`Resource::operations`], or [`crate::MADE`]. Who does it for somebody he stands in for did it as both; what the
    /// system does nobody did.
    fn apart() -> &'static [(&'static str, &'static str)] {
        &[]
    }
    /// Who sees what was done to it, and by whom (`GET /api/history`), of those who see it. None: nobody.
    fn history() -> Option<Rule<Self>> {
        None
    }
    /// What else belongs to that story: done to a record of another kind that has the same id, by operations whose names begin so. A
    /// person is his account: `&[("account", "permissions.")]` tells which roles he was given.
    fn history_with() -> &'static [(&'static str, &'static str)] {
        &[]
    }
    /// A number that goes up by one each time it is saved: whoever changes it says which he saw (`If-Match`), and is refused
    /// (409 `changed_meanwhile`) where somebody else saved it since.
    fn version() -> Option<Column<Self, i64>> {
        None
    }
}

/// The column that says whose something is.
pub struct OwnerColumn<T> {
    pub name: &'static str,
    of: std::marker::PhantomData<fn() -> T>,
}
impl<T, V: NamesAccount> From<Column<T, V>> for OwnerColumn<T> {
    fn from(column: Column<T, V>) -> Self {
        Self {
            name: column.name,
            of: std::marker::PhantomData,
        }
    }
}

/// What a field may hold to say whose something is: the id of an account, or of one who is an account ([`IsAccount`]); or none.
pub trait NamesAccount {}
impl NamesAccount for Id<Account> {}
impl<O: IsAccount> NamesAccount for Id<O> {}
impl<V: NamesAccount> NamesAccount for Option<V> {}

/// The column that says in which place of a kind something is.
pub struct PlaceColumn<T> {
    pub place: Place,
    pub name: &'static str,
    of: std::marker::PhantomData<fn() -> T>,
}

impl Place {
    /// `STORE.in_column(Order::store_id)`.
    pub fn in_column<T, V: Into<Option<Uuid>>>(self, column: Column<T, V>) -> PlaceColumn<T> {
        PlaceColumn {
            place: self,
            name: column.name,
            of: std::marker::PhantomData,
        }
    }
}
impl<T> From<Id<T>> for Option<Uuid> {
    fn from(id: Id<T>) -> Self {
        Some(id.uuid())
    }
}

pub(crate) type Names = (BTreeSet<&'static str>, BTreeSet<&'static str>);
type Says = dyn Fn(&mut Asked<'_>) -> String + Send + Sync;

/// A condition on the rows of `T`, put together of small ones. It becomes SQL and nothing else, so one row and many are
/// always judged the same.
pub struct Rule<T> {
    says: Box<Says>,
    needs: Vec<Permission>,
    via: Vec<Permission>,
    searched: Vec<(&'static str, &'static str)>,
    found: Vec<(&'static str, &'static str)>,
    reads: Vec<&'static str>,
    held: Vec<&'static str>,
    there: Vec<&'static str>,
    untold: bool,
    own: Vec<&'static str>,
    own_by_rows: Vec<NamedBy>,
    ways: Vec<Way>,
    follows: Vec<&'static str>,
    not_he: Vec<NotHe>,
    broken: Option<String>,
    of: std::marker::PhantomData<fn() -> T>,
}

/// How a row of another table is found from a record: row by row, each table with its column and the column of the one before that this one
/// is held to.
#[doc(hidden)]
pub type Way = Vec<(&'static str, &'static str, &'static str)>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NamedBy {
    rows: Vec<(&'static str, &'static str, &'static str)>,
    column: &'static str,
}
impl NamedBy {
    fn sql(&self, table: &str) -> String {
        let mut from = format!("{table} AS row_0");
        for (nth, (table, theirs, mine)) in self.rows.iter().enumerate() {
            let n = nth + 1;
            from.push_str(&format!(
                " JOIN {table} AS row_{n} ON row_{n}.{theirs} = row_{nth}.{mine}"
            ));
        }
        let (last, column) = (self.rows.len(), self.column);
        format!(
            "SELECT row_{last}.{column} FROM {from} WHERE row_0.id = ANY ($1) AND row_{last}.{column} IS NOT NULL"
        )
    }
}

/// Who a rule does not let, though he holds what it asks for ([`Callers::nobody_holds`](crate::Callers::nobody_holds)).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NotHe {
    /// Whom this column of the record names.
    Column(&'static str),
    /// Who did one of these steps of a record of this kind ([`Resource::apart`]).
    Steps(&'static str, Vec<&'static str>),
}

/// By what a permission reaches the records of a kind: whose they are, in which places they lie, and whether one is shared by itself.
#[derive(Clone, Debug)]
pub struct ReachedBy {
    pub kind: &'static str,
    pub owner: Option<&'static str>,
    pub places: Vec<(Place, &'static str)>,
    pub shareable: bool,
}
impl ReachedBy {
    pub fn of<T: Resource>() -> Self {
        let places = T::places().into_iter();
        Self {
            kind: T::NAME,
            owner: T::owner().map(|owner| owner.name),
            places: places.map(|at| (at.place, at.name)).collect(),
            shareable: T::SHAREABLE,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Somebody<'a> {
    pub(crate) callers: &'a dyn Callers,
    pub(crate) over: Option<ReachedBy>,
    pub(crate) but: Vec<(String, NotHe)>,
}
impl<'a> Somebody<'a> {
    pub(crate) fn of<T: Resource>(callers: &'a dyn Callers, rule: &Rule<T>, prefix: &str) -> Self {
        let but = Vec::new();
        Self {
            callers,
            over: None,
            but,
        }
        .at(Some(ReachedBy::of::<T>()), prefix, &rule.not_he)
    }
    fn is_named(&self, column: &'static str, asked: &mut Asked<'_>) -> String {
        let itself = |(prefix, one): &&(String, NotHe)| {
            prefix == asked.prefix && *one == NotHe::Column(column)
        };
        let but = self.but.iter().filter(|one| !itself(one));
        let but: Vec<_> = but.cloned().collect();
        let column = format!("{}{column}", asked.prefix);
        self.callers.is_there(&column, &but, asked)
    }
    fn at(&self, over: Option<ReachedBy>, prefix: &str, but: &[NotHe]) -> Self {
        let more = but.iter().map(|one| (prefix.to_owned(), one.clone()));
        Self {
            callers: self.callers,
            over,
            but: self.but.iter().cloned().chain(more).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Only {
    by_right: bool,
    by_name: bool,
    by_both: bool,
    sees_by_both: bool,
}
impl Only {
    fn of_all(each: &[Self]) -> Self {
        let both = |(nth, one): (usize, &Self)| {
            let mut others = each.iter().enumerate().filter(|(n, _)| *n != nth);
            one.by_right && others.any(|(_, other)| other.by_name)
        };
        let says_whose = each
            .iter()
            .any(|one| one.by_right || one.by_name || one.by_both);
        Self {
            by_right: each.iter().any(|one| one.by_right),
            by_name: each.iter().any(|one| one.by_name),
            by_both: each.iter().any(|one| one.by_both) || each.iter().enumerate().any(both),
            sees_by_both: !says_whose && each.iter().any(|one| one.sees_by_both),
        }
    }
    fn of_any(each: &[Self]) -> Self {
        Self {
            by_right: each.iter().any(|one| one.by_right),
            by_name: each.iter().any(|one| one.by_name),
            by_both: each.iter().any(|one| one.by_both),
            sees_by_both: each.iter().any(|one| one.sees_by_both),
        }
    }
}
const OF_HIM: &str = "of_him";

#[derive(Clone, Copy)]
pub(crate) struct Here<'a> {
    pub(crate) caller: &'a Caller,
    pub(crate) now: Timestamp,
    pub(crate) places: &'a Places,
    pub(crate) rights: &'a Arc<Known>,
    pub(crate) by_row: bool,
    pub(crate) among: Option<Seat<'a>>,
}

/// What a rule is told when it becomes SQL.
pub struct Asked<'a> {
    pub(crate) caller: &'a Caller,
    pub now: Timestamp,
    pub params: &'a mut Params,
    /// What stands before each column: `` or `orders.`.
    pub prefix: &'a str,
    pub(crate) places: &'a Places,
    pub(crate) rights: &'a Arc<Known>,
    pub(crate) turn: Option<&'a StandsFor>,
    pub(crate) denied: bool,
    pub(crate) somebody: Option<&'a Somebody<'a>>,
    pub(crate) unshared: bool,
    pub(crate) by_row: bool,
    pub(crate) among: Option<Seat<'a>>,
    pub(crate) only: Option<&'a Cell<Only>>,
}

impl<'a> Asked<'a> {
    fn is_only_looked_at(&self) -> bool {
        let denied = self.denied;
        self.asks_of(|only| only.by_right |= !denied);
        self.only.is_some()
    }
    fn asks_of(&self, what: impl Fn(&mut Only)) {
        if let Some(only) = self.only {
            let mut its = only.get();
            what(&mut its);
            only.set(its);
        }
    }
    fn within<'b>(&'b mut self, prefix: &'b str) -> Asked<'b>
    where
        'a: 'b,
    {
        Asked {
            caller: self.caller,
            now: self.now,
            params: &mut *self.params,
            prefix,
            places: self.places,
            rights: self.rights,
            turn: self.turn,
            denied: self.denied,
            somebody: self.somebody,
            unshared: self.unshared,
            by_row: self.by_row,
            among: self.among,
            only: self.only,
        }
    }
    fn somebody_holds(
        &mut self,
        permission: Permission,
        over: Option<&ReachedBy>,
    ) -> Option<String> {
        let those = self.somebody?;
        if self.denied {
            return Some(NO.to_owned());
        }
        let callers = those.callers;
        let over = over.map(|by| ReachedBy {
            shareable: by.shareable && !self.unshared,
            ..by.clone()
        });
        let nobody = callers.nobody_holds(permission, over.as_ref(), &those.but, self);
        Some(format!("NOT ({nobody})"))
    }
    /// Who holds a permission, for a condition over whether anybody does: as it is when the statement is sent.
    #[doc(hidden)]
    pub fn told_who(&mut self, permission: Permission, sits: Sits) -> String {
        self.params.add(self.rights.told(permission.name, sits))
    }
    fn held(&self) -> &'a Held {
        self.turn.map_or(&self.caller.held, |one| &one.held)
    }
    /// He who asks, himself. What looks at him cannot be asked of many at once, and each of them asks it alone: [`Asked::me`],
    /// [`Asked::once`], [`Asked::places`] and [`Asked::everywhere`] can.
    pub fn caller(&self) -> &'a Caller {
        self.looks_at_him();
        self.caller
    }
    fn looks_at_him(&self) {
        if let Some(seat) = self.among {
            seat.crowd.is_unfit();
        }
        self.asks_of(|only| only.by_name = true);
    }
    /// How far a permission goes for whoever's right this is about: a condition of one's own asks this, not the caller, for it is asked
    /// again for each of those he stands in for.
    pub fn reach(&self, permission: Permission) -> Arc<Reach> {
        self.looks_at_him();
        if self.somebody.is_some() {
            return Arc::default();
        }
        match self.turn {
            Some(one) => one.held.reach(permission.name),
            None => self.caller.own_reach(permission),
        }
    }
    /// Whom he does it as, where it is not by what is his own.
    pub fn as_whom(&self) -> Option<Id<Account>> {
        self.looks_at_him();
        self.turn.map(|one| one.account)
    }
    /// The account of whoever asks, in SQL, for a condition of one's own that looks for him: of one who is nobody it is NULL. It asks
    /// this and not the caller, for it may be asked of many at once.
    pub fn me(&mut self) -> String {
        self.asks_of(|only| only.by_name = true);
        match (self.somebody, self.among) {
            (Some(_), _) => "NULL::uuid".to_owned(),
            (None, Some(_)) => "him.id".to_owned(),
            (None, None) => {
                let me = self.params.add(self.caller.account);
                format!("{me}::uuid")
            }
        }
    }
    /// What is found of whoever asks and hangs on no record, in SQL over his account ([`Asked::me`]): which papers wait for him, whether
    /// he works here. It is worked out once for him, and not again beside each record:
    /// `format!("{of}paper_id = ANY ({})", asked.once(|me| format!("ARRAY(SELECT paper_id FROM shop.nod WHERE person_id = {me})")))`.
    pub fn once(&mut self, says: impl Fn(&str) -> String) -> String {
        match self.among {
            Some(seat) if self.somebody.is_none() => seat.once(says("one.id"), self.params),
            _ => {
                let me = self.me();
                format!("({})", says(&me))
            }
        }
    }
    /// The places of a kind in which whoever asks holds a permission, in SQL (`uuid[]`): not that he holds it everywhere, which
    /// [`Asked::everywhere`] says. As [`Asked::me`], it may be asked of many at once.
    pub fn places(&mut self, permission: Permission, kind: Place) -> String {
        match self.among {
            Some(seat) if self.somebody.is_none() => {
                let seats = seat.seats(permission);
                seat.there(seats.places.get(kind.name), self.params)
            }
            _ => {
                let its = self.reach(permission).places.get(kind.name).cloned();
                format!("{}::uuid[]", self.params.add(its.unwrap_or_default()))
            }
        }
    }
    /// Whether he holds it over everything, in SQL.
    pub fn everywhere(&mut self, permission: Permission) -> String {
        let is = match self.among {
            Some(seat) if self.somebody.is_none() => {
                let seats = seat.seats(permission);
                return seat
                    .is_one(&seats.everywhere, self.params)
                    .unwrap_or_else(|| NO.to_owned());
            }
            _ => self.reach(permission).everything,
        };
        if is { YES } else { NO }.to_owned()
    }
    pub(crate) fn he_and_whom(&mut self) -> Option<String> {
        if self.somebody.is_some() {
            return None;
        }
        if let Some(seat) = self.among {
            return Some(seat.both());
        }
        let me = self.caller.account?;
        let as_whom = self.turn.map(|one| one.account);
        let both: Vec<_> = std::iter::once(me).chain(as_whom).collect();
        Some(self.params.add(both))
    }
    fn is_he(&mut self, column: &'static str) -> String {
        if self.only.is_some() {
            let denied = self.denied;
            self.asks_of(|only| only.by_name |= !denied);
            return OF_HIM.to_owned();
        }
        if let Some(those) = self.somebody {
            return match self.denied {
                true => NO.to_owned(),
                false => those.is_named(column, self),
            };
        }
        if let Some(seat) = self.among {
            let prefix = self.prefix;
            return match seat.turn {
                0 => format!("{prefix}{column} = him.id"),
                _ if self.denied => format!("{prefix}{column} = ANY ({})", seat.both()),
                _ => NO.to_owned(),
            };
        }
        let Some(me) = self.caller.account else {
            return NO.to_owned();
        };
        let prefix = self.prefix;
        match self.turn {
            Some(_) if !self.denied => NO.to_owned(),
            Some(one) => {
                let both = self.params.add(vec![me, one.account]);
                format!("{prefix}{column} = ANY ({both})")
            }
            None => {
                let me = self.params.add(me);
                format!("{prefix}{column} = {me}")
            }
        }
    }
}

/// What it hangs on whom a rule lets, as it is written: by this it is chosen how that is worked out, and whoever writes a rule says it
/// once and does not say how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HangsOn {
    /// All are alike to it, and it says so ([`anyone`], or what is so of the record): of nobody it is looked what he holds.
    Nobody,
    /// Who holds what, worked out in memory, and columns of the record alone: it is another only as the record or somebody's rights are.
    ItsRow,
    /// Rows of other tables too, or SQL of one's own that does not say at what it looks.
    More,
}

impl<T> Rule<T> {
    /// A condition of one's own in SQL, with the permissions it asks: each column with `asked.prefix` before it, each value
    /// by `asked.params`.
    pub fn new(
        needs: Vec<Permission>,
        says: impl Fn(&mut Asked<'_>) -> String + Send + Sync + 'static,
    ) -> Self {
        let asks = needs.clone();
        let made = Self::made(needs, move |asked| {
            if !asks.is_empty() && asked.is_only_looked_at() {
                return OF_HIM.to_owned();
            }
            if let Some(those) = asked.somebody
                && !asks.is_empty()
            {
                let over = those.over.as_ref();
                let each = asks.iter();
                let each = each.filter_map(|one| asked.somebody_holds(*one, over));
                return format!("({})", each.collect::<Vec<_>>().join(AND));
            }
            let said = says(asked);
            if let Some(seat) = asked.among {
                let others = said.replace(asked.prefix, "");
                seat.crowd.looks_at(crate::tx::tables(&others));
            }
            match said {
                decided if decided == YES || decided == NO => decided,
                said => format!("({said})"),
            }
        });
        Self {
            untold: true,
            ..made
        }
    }
    fn made(
        needs: Vec<Permission>,
        says: impl Fn(&mut Asked<'_>) -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            says: Box::new(says),
            needs,
            via: Vec::new(),
            searched: Vec::new(),
            found: Vec::new(),
            reads: Vec::new(),
            held: Vec::new(),
            there: Vec::new(),
            untold: false,
            own: Vec::new(),
            own_by_rows: Vec::new(),
            ways: Vec::new(),
            follows: Vec::new(),
            not_he: Vec::new(),
            broken: None,
            of: std::marker::PhantomData,
        }
    }
    fn plain(says: impl Fn(&mut Asked<'_>) -> String + Send + Sync + 'static) -> Self {
        Self::made(Vec::new(), says)
    }
    fn reading(mut self, columns: impl IntoIterator<Item = &'static str>) -> Self {
        self.reads.extend(columns);
        self
    }
    fn holding(mut self, columns: impl IntoIterator<Item = &'static str> + Clone) -> Self {
        self.held.extend(columns.clone());
        self.reading(columns)
    }
    fn searching(
        mut self,
        columns: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> Self {
        self.searched.extend(columns);
        self
    }
    /// Of one written in SQL ([`Rule::new`]): it finds rows of this table by this column, which needs an index that begins with it.
    #[must_use]
    pub fn looks_up(mut self, table: &'static str, column: &'static str) -> Self {
        self.untold = false;
        self.found.push((table, column));
        self.searching([(table, column)])
    }
    /// Of one written in SQL: how the rows of other tables it looks at are found from the record, each table with its column and the
    /// column of the one before, the record first, that this one is held to: `by_rows([("shop.payment", "order_id", "id")])`. Once such a
    /// row is another it is known of which records to ask again; else of all there are.
    #[must_use]
    pub fn by_rows(
        mut self,
        way: impl IntoIterator<Item = (&'static str, &'static str, &'static str)>,
    ) -> Self {
        let way: Way = way.into_iter().collect();
        let tables: Vec<_> = way.iter().map(|(table, ..)| *table).collect();
        self.ways.extend((1..=way.len()).map(|n| way[..n].to_vec()));
        let says = self.says;
        self.says = Box::new(move |asked| match asked.among {
            Some(seat) => seat.crowd.knows(&tables, || says(asked)),
            None => says(asked),
        });
        self
    }
    /// Of one written in SQL: it looks at these columns of the kind itself, and at nothing else that a program has to have an index for.
    #[doc(hidden)]
    #[must_use]
    pub fn looks_at(mut self, columns: impl IntoIterator<Item = &'static str>) -> Self {
        self.untold = false;
        self.reading(columns)
    }
    /// The same where each of these columns holds one value in all that it lets, `is_open = true`: an index that begins with it and goes
    /// on in an order finds them in that order.
    #[doc(hidden)]
    #[must_use]
    pub fn holds(mut self, columns: impl IntoIterator<Item = &'static str> + Clone) -> Self {
        self.untold = false;
        self.holding(columns)
    }
    pub(crate) fn not_letting(mut self, these: NotHe) -> Self {
        self.not_he.push(these);
        self
    }
    /// The condition, to stand behind WHERE.
    pub fn sql(&self, asked: &mut Asked<'_>) -> String {
        (self.says)(asked)
    }
    pub(crate) fn is_open(&self) -> bool {
        self.needs.is_empty() && self.via.is_empty()
    }
    pub(crate) fn asks(&self) -> bool {
        !self.is_open() || self.names_him()
    }
    pub(crate) fn names_him(&self) -> bool {
        !self.own.is_empty() || !self.own_by_rows.is_empty()
    }
    /// SQL for each way in which it lets somebody because he is named: the accounts that the records `$1` name so.
    #[doc(hidden)]
    pub fn named(&self) -> Vec<String>
    where
        T: Resource,
    {
        let own = self.own.iter().map(|column| NamedBy {
            rows: Vec::new(),
            column,
        });
        let all = own.chain(self.own_by_rows.iter().cloned());
        all.map(|one| one.sql(T::TABLE)).collect()
    }
    pub(crate) fn turns<'a>(
        &self,
        caller: &'a Caller,
    ) -> impl Iterator<Item = Option<&'a StandsFor>> + use<'a, T> {
        let others = if self.is_open() {
            &[]
        } else {
            caller.held.stands_for()
        };
        std::iter::once(None).chain(others.iter().map(Some))
    }
    pub(crate) fn said(&self, here: Here<'_>, prefix: &str, params: &mut Params) -> String {
        if let Some(seat) = here.among {
            let turns = if self.is_open() {
                1
            } else {
                seat.crowd.turns()
            };
            let turns = (0..turns).map(|turn| {
                move |params: &mut Params| {
                    let seat = Seat { turn, ..seat };
                    let here = Here {
                        among: Some(seat),
                        ..here
                    };
                    match self.said_in(None, here, prefix, params) {
                        no if no == NO || turn == 0 => no,
                        said => format!("({} IS NOT NULL AND {said})", seat.whose()),
                    }
                }
            });
            return either(turns, (" OR ", YES, NO), params);
        }
        let turns = self
            .turns(here.caller)
            .map(|turn| move |params: &mut Params| self.said_in(turn, here, prefix, params));
        either(turns, (" OR ", YES, NO), params)
    }
    pub(crate) fn said_in(
        &self,
        turn: Option<&StandsFor>,
        here: Here<'_>,
        prefix: &str,
        params: &mut Params,
    ) -> String {
        self.sql(&mut Asked {
            caller: here.caller,
            now: here.now,
            params,
            prefix,
            places: here.places,
            rights: here.rights,
            turn,
            denied: false,
            somebody: None,
            unshared: false,
            by_row: here.by_row,
            among: here.among,
            only: None,
        })
    }
    /// The permissions over this kind it asks: what may be shared, what a module holds.
    pub fn permissions(&self) -> &[Permission] {
        &self.needs
    }
    /// The permissions it asks over another kind that points at this one ([`through`]).
    pub fn via(&self) -> &[Permission] {
        &self.via
    }
    pub(crate) fn weighs(&self, permission: Permission) -> bool {
        self.needs.contains(&permission) || self.via.contains(&permission)
    }
    pub(crate) fn names(&self) -> Names {
        let of = |all: &[Permission]| all.iter().map(|p| p.name).collect();
        (of(&self.needs), of(&self.via))
    }
    /// The columns of other tables it looks rows up by: (table, column).
    pub fn searched(&self) -> &[(&'static str, &'static str)] {
        &self.searched
    }
    pub(crate) fn found(&self) -> &[(&'static str, &'static str)] {
        &self.found
    }
    pub(crate) fn wants(&self) -> Vec<(&'static str, &'static str)>
    where
        T: Resource,
    {
        let own = self.own.iter().map(|column| (T::TABLE, *column));
        self.searched.iter().copied().chain(own).collect()
    }
    /// How the rows of other tables it asks of are found from the record: but for those that SQL of one's own looks at.
    #[doc(hidden)]
    pub fn ways(&self) -> &[Way] {
        &self.ways
    }
    pub(crate) fn follows(&self) -> &[&'static str] {
        &self.follows
    }
    /// By which columns those few it holds for are found: its own, and those of other tables.
    #[doc(hidden)]
    pub fn finds(&self) -> Vec<(&'static str, &'static str)>
    where
        T: Resource,
    {
        let own = self.reads.iter().map(|column| (T::TABLE, *column));
        own.chain(self.found.iter().copied()).collect()
    }
    pub(crate) fn needed(&self) -> Option<Permission> {
        let (first, more) = self.needs.split_first()?;
        if more
            .iter()
            .chain(&self.via)
            .any(|one| one.name != first.name)
        {
            return None;
        }
        let here = Here {
            caller: &Caller {
                account: Some(Id::new(Uuid::nil())),
                ..Caller::default()
            },
            now: Timestamp::UNIX_EPOCH,
            places: &Places::default(),
            rights: &Arc::default(),
            by_row: false,
            among: None,
        };
        let without = self.said_in(None, here, "", &mut Params::default());
        (without == NO).then_some(*first)
    }
    /// It looks at more than columns of the record and at who holds what, or does not say at what.
    #[doc(hidden)]
    pub fn looks_beyond(&self) -> bool {
        let steps = |one: &NotHe| matches!(one, NotHe::Steps(..));
        self.untold
            || !self.found.is_empty()
            || !self.searched.is_empty()
            || !self.follows.is_empty()
            || !self.own_by_rows.is_empty()
            || self.not_he.iter().any(steps)
    }
    /// What it hangs on whom it lets.
    pub fn hangs_on(&self) -> HangsOn {
        let rights = Arc::default();
        if !self.is_another_by_who(&rights) && !rights.was_asked() {
            HangsOn::Nobody
        } else if self.looks_beyond() {
            HangsOn::More
        } else {
            HangsOn::ItsRow
        }
    }
    /// It is another by who is calling, or by what he may.
    #[doc(hidden)]
    pub fn asks_who(&self) -> bool {
        self.is_another_by_who(&Arc::default())
    }
    /// It begins or ends to hold by the clock alone, as far as it goes by the time it is asked at ([`Asked::now`]).
    #[doc(hidden)]
    pub fn is_another_by_time(&self) -> bool {
        let (places, rights) = (Places::default(), Arc::default());
        let said = |now: Timestamp| {
            let mut params = Params::default();
            let here = Here {
                caller: &Caller::default(),
                now,
                places: &places,
                rights: &rights,
                by_row: false,
                among: None,
            };
            let sql = self.said_in(None, here, "", &mut params);
            format!("{sql} {:?}", params.refs().collect::<Vec<_>>())
        };
        said(Timestamp::UNIX_EPOCH) != said(Timestamp::constant(400 * 86_400, 0))
    }
    fn is_another_by_who(&self, rights: &Arc<Known>) -> bool {
        let places = Places::default();
        let said = |caller: &Caller| {
            let mut params = Params::default();
            let here = Here {
                caller,
                now: Timestamp::UNIX_EPOCH,
                places: &places,
                rights,
                by_row: false,
                among: None,
            };
            let sql = self.said_in(None, here, "", &mut params);
            format!("{sql} {:?}", params.refs().collect::<Vec<_>>())
        };
        let nobody = said(&Caller::anonymous(crate::Origin::default()));
        let somebody = Caller {
            account: Some(Id::new(Uuid::nil())),
            ..Caller::default()
        };
        let who_may_all = Caller {
            held: Held::of_all(),
            ..Caller::default()
        };
        let others = [Caller::system(""), somebody, who_may_all];
        self.asks() || others.iter().any(|one| said(one) != nobody)
    }
    /// It lets somebody only by what he holds and by being the one something names, both at once. Whether nobody else may is asked of what
    /// others hold and of who is named, each by itself, and of the two together there is no telling.
    #[doc(hidden)]
    pub fn is_by_right_and_name(&self) -> bool {
        let only = Cell::new(Only::default());
        self.sql(&mut Asked {
            caller: &Caller::default(),
            now: Timestamp::UNIX_EPOCH,
            params: &mut Params::default(),
            prefix: "",
            places: &Places::default(),
            rights: &Arc::default(),
            turn: None,
            denied: false,
            somebody: None,
            unshared: false,
            by_row: false,
            among: None,
            only: Some(&only),
        });
        let its = only.get();
        its.by_both || its.sees_by_both
    }
    pub(crate) fn reads(&self) -> &[&'static str] {
        &self.reads
    }
    pub(crate) fn held(&self) -> &[&'static str] {
        &self.held
    }
    pub(crate) fn there(&self) -> &[&'static str] {
        &self.there
    }
    pub(crate) fn is_untold(&self) -> bool {
        self.untold && self.reads.is_empty() && self.found.is_empty()
    }
    pub(crate) fn is_of_columns(&self) -> bool {
        !self.untold && self.found.is_empty() && !self.reads.is_empty()
    }
    /// What is wrong with how it was made, if anything: the program does not start with it.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }
    /// Those it is about in the order of a field, the smallest first ([`Which::sort`]).
    pub fn sort<V: Field>(self, by: Column<T, V>) -> Which<T> {
        Which::from(self).sort(by)
    }
    /// The same, the largest first.
    pub fn sort_down<V: Field>(self, by: Column<T, V>) -> Which<T> {
        Which::from(self).sort_down(by)
    }
    /// So many of them and no more ([`Which::first`]).
    pub fn first(self, most: u32) -> Which<T> {
        Which::from(self).first(most)
    }
    #[must_use]
    pub fn or(self, other: Self) -> Self
    where
        T: 'static,
    {
        any([self, other])
    }
    #[must_use]
    pub fn and(self, other: Self) -> Self
    where
        T: 'static,
    {
        all([self, other])
    }
}

const AND: &str = " AND ";
pub(crate) const YES: &str = "true";
pub(crate) const NO: &str = "false";

fn either(
    all: impl Iterator<Item = impl FnOnce(&mut Params) -> String>,
    (word, decides, nothing): (&str, &str, &str),
    params: &mut Params,
) -> String {
    let (mut parts, mut kept) = (Vec::new(), params.behind_these());
    for says in all {
        let mut one = kept.behind_these();
        let part = says(&mut one);
        if part == decides {
            return part;
        }
        if part != nothing {
            parts.push(part);
            kept.append(one);
        }
    }
    params.append(kept);
    match parts.len() {
        0 => nothing.to_owned(),
        1 => parts.remove(0),
        _ => format!("({})", parts.join(word)),
    }
}

fn joined<T: 'static>(
    rules: impl IntoIterator<Item = Rule<T>>,
    (word, decides, nothing): (&'static str, &'static str, &'static str),
) -> Rule<T> {
    let rules: Vec<Rule<T>> = rules.into_iter().collect();
    let needs = rules.iter().flat_map(|r| r.needs.iter().copied()).collect();
    let via = rules.iter().flat_map(|r| r.via.iter().copied()).collect();
    let mut searched: Vec<_> = rules
        .iter()
        .flat_map(|r| r.searched.iter().copied())
        .collect();
    searched.sort_unstable();
    searched.dedup();
    let mut found: Vec<_> = rules.iter().flat_map(|r| r.found.iter().copied()).collect();
    found.sort_unstable();
    found.dedup();
    let mut reads: Vec<_> = rules.iter().flat_map(|r| r.reads.iter().copied()).collect();
    reads.sort_unstable();
    reads.dedup();
    let of_all = |what: fn(&Rule<T>) -> &[&'static str]| {
        let mut all: Vec<_> = if word == AND || rules.len() == 1 {
            rules.iter().flat_map(|r| what(r).iter().copied()).collect()
        } else {
            Vec::new()
        };
        all.sort_unstable();
        all.dedup();
        all
    };
    let (held, there) = (of_all(Rule::held), of_all(Rule::there));
    let untold = rules.iter().any(|r| r.untold);
    let mut own: Vec<_> = rules.iter().flat_map(|r| r.own.iter().copied()).collect();
    own.sort_unstable();
    own.dedup();
    let own_by_rows = rules.iter().flat_map(|r| r.own_by_rows.iter().cloned());
    let mut own_by_rows: Vec<_> = own_by_rows.collect();
    own_by_rows.sort_unstable();
    own_by_rows.dedup();
    let mut ways: Vec<_> = rules.iter().flat_map(|r| r.ways.clone()).collect();
    ways.sort_unstable();
    ways.dedup();
    let mut follows: Vec<_> = rules.iter().flat_map(|r| r.follows.clone()).collect();
    follows.sort_unstable();
    follows.dedup();
    if word != AND {
        follows.retain(|column| rules.iter().all(|r| r.follows.contains(column)));
    }
    let mut not_he: Vec<_> = rules.iter().flat_map(|r| r.not_he.clone()).collect();
    not_he.sort_unstable();
    not_he.dedup();
    if let Some(said) = rules.iter().find_map(|r| r.broken.clone()) {
        return broken(said);
    }
    let mut joined = Rule::made(needs, move |asked| {
        let (caller, now, prefix) = (asked.caller, asked.now, asked.prefix);
        let (places, rights) = (asked.places, asked.rights);
        let (turn, by_row, among) = (asked.turn, asked.by_row, asked.among);
        let (denied, somebody, unshared) = (asked.denied, asked.somebody, asked.unshared);
        let only = asked.only;
        let parts = RefCell::new(Vec::new());
        let each = rules.iter().map(|rule| {
            let parts = &parts;
            move |params: &mut Params| {
                if let Some(only) = only {
                    only.take();
                }
                let said = rule.sql(&mut Asked {
                    caller,
                    now,
                    params,
                    prefix,
                    places,
                    rights,
                    turn,
                    denied,
                    somebody,
                    unshared,
                    by_row,
                    among,
                    only,
                });
                parts.borrow_mut().extend(only.map(Cell::take));
                said
            }
        });
        let said = either(each, (word, decides, nothing), asked.params);
        if let Some(only) = only {
            let parts = parts.into_inner();
            only.set(match (word == AND) != denied {
                true => Only::of_all(&parts),
                false => Only::of_any(&parts),
            });
        }
        said
    });
    joined.via = via;
    joined.searched = searched;
    joined.found = found;
    joined.reads = reads;
    joined.held = held;
    joined.there = there;
    joined.untold = untold;
    joined.own = own;
    joined.own_by_rows = own_by_rows;
    joined.ways = ways;
    joined.follows = follows;
    joined.not_he = not_he;
    joined
}

/// One of them is enough.
pub fn any<T: 'static>(rules: impl IntoIterator<Item = Rule<T>>) -> Rule<T> {
    joined(rules, (" OR ", YES, NO))
}
/// All of them have to hold.
pub fn all<T: 'static>(rules: impl IntoIterator<Item = Rule<T>>) -> Rule<T> {
    joined(rules, (AND, NO, YES))
}
pub fn anyone<T>() -> Rule<T> {
    Rule::plain(|_| YES.to_owned())
}
pub fn nobody<T>() -> Rule<T> {
    Rule::plain(|_| NO.to_owned())
}

/// It does not hold: also where it cannot be told, for a field that is empty is not what it was compared with. A permission in
/// it is none over the record. That it is not the caller's own means for one who stands in for another that it is the own of neither.
pub fn not<T: 'static>(rule: Rule<T>) -> Rule<T> {
    if let Some(said) = rule.broken {
        return broken(said);
    }
    let (searched, found, reads, untold) = (rule.searched, rule.found, rule.reads, rule.untold);
    let ways = rule.ways;
    let not_he = rule.own.into_iter().map(NotHe::Column).collect();
    let says = rule.says;
    let mut other = Rule::plain(move |asked| {
        asked.denied = !asked.denied;
        let said = says(asked);
        asked.denied = !asked.denied;
        match said.as_str() {
            YES => NO.to_owned(),
            NO => YES.to_owned(),
            said => format!("({said}) IS NOT TRUE"),
        }
    });
    other.searched = searched;
    other.found = found;
    other.reads = reads;
    other.untold = untold;
    other.ways = ways;
    other.not_he = not_he;
    other
}

/// One of its parts ([`Part`]) is so: the orders with a line of a product, `having(Line::product.is(id))`. The parts' table
/// needs an index that begins with the column of the record, as it does to read them.
pub fn having<P: Part>(rule: Rule<P>) -> Rule<P::Of> {
    let alias = format!("part_{}", P::TABLE.replace('.', "_"));
    in_rows("id", rule, alias, (P::TABLE, P::OF), None).searching([(P::TABLE, P::OF)])
}

/// One of the `O` whose `column` names it is so (an order with a payment that came in), whoever may see that one: for a condition on
/// how things stand ([`crate::Whenever`], [`crate::Operation`]). Who sees what by another kind is said by [`through`]. `column` needs an
/// index that begins with it: the program will not start without one.
pub fn named_by<T: Resource, O: Resource, V: Into<Option<Uuid>>>(
    column: Column<O, V>,
    rule: Rule<O>,
) -> Rule<T> {
    let (alias, over) = (format!("named_by_{}", O::NAME), ReachedBy::of::<O>());
    in_rows("id", rule, alias, (O::TABLE, column.name), Some(over))
        .searching([(O::TABLE, column.name)])
}

fn in_rows<T, O>(
    mine: &'static str,
    rule: Rule<O>,
    alias: String,
    (table, theirs): (&'static str, &'static str),
    over: Option<ReachedBy>,
) -> Rule<T> {
    if let Some(said) = rule.broken {
        return broken(said);
    }
    let (says, not_he) = (rule.says, rule.not_he);
    let mut seen = Rule::plain(move |asked| {
        let alias = if asked.prefix.strip_suffix('.') == Some(&alias) {
            format!("{alias}_within")
        } else {
            alias.clone()
        };
        let prefix = format!("{alias}.");
        let of = asked.prefix;
        let there = asked.somebody;
        let there = there.map(|those| those.at(over.clone(), &prefix, &not_he));
        let mut within = asked.within(&prefix);
        within.somebody = there.as_ref();
        let inner = says(&mut within);
        if inner == NO {
            return inner;
        }
        let one = if within.by_row { " OFFSET 0" } else { "" };
        format!(
            "EXISTS (SELECT FROM {table} AS {alias} WHERE {alias}.{theirs} = {of}{mine} AND {inner}{one})"
        )
    });
    seen.via = [rule.needs, rule.via].concat();
    seen.searched = rule.searched;
    seen.found = rule.found;
    seen.untold = rule.untold;
    let own = rule.own.into_iter().map(|column| NamedBy {
        rows: Vec::new(),
        column,
    });
    let own_by_rows = own.chain(rule.own_by_rows).map(|mut one| {
        one.rows.insert(0, (table, theirs, mine));
        one
    });
    seen.own_by_rows = own_by_rows.collect();
    let further = rule.ways.into_iter().map(|way| {
        let first = std::iter::once((table, theirs, mine));
        first.chain(way).collect()
    });
    seen.ways = std::iter::once(vec![(table, theirs, mine)])
        .chain(further)
        .collect();
    seen.found
        .extend(rule.reads.iter().map(|column| (table, *column)));
    seen
}

/// It is the caller's own. Where it says who sees a kind ([`Resource::visible`]), the column of the owner needs an index that begins
/// with it: the program will not start without one.
pub fn owned<T: Resource>() -> Rule<T> {
    let owner = T::owner().map(|owner| owner.name);
    let mut rule = Rule::plain(move |asked| match owner {
        Some(owner) => asked.is_he(owner),
        None => NO.to_owned(),
    })
    .holding(owner);
    rule.own.extend(owner);
    rule
}

/// It holds by what is the caller's own, not by standing in for somebody: for what nobody is to do as another, such as giving a third
/// a right.
pub fn by_himself<T: 'static>(rule: Rule<T>) -> Rule<T> {
    let says = rule.says;
    Rule {
        says: Box::new(move |asked| {
            let as_another = asked.among.is_some_and(|seat| seat.turn > 0);
            match asked.turn {
                None if !as_another => says(asked),
                _ => NO.to_owned(),
            }
        }),
        ..rule
    }
}

/// The same without what was shared by itself, however deep in it that is asked ([`along`]): for what goes with a record and is not for
/// whoever was given only that one (what is said among those who work on it).
pub fn unshared<T: 'static>(rule: Rule<T>) -> Rule<T> {
    let says = rule.says;
    Rule {
        says: Box::new(move |asked| {
            let was = std::mem::replace(&mut asked.unshared, true);
            let said = says(asked);
            asked.unshared = was;
            said
        }),
        ..rule
    }
}

/// The caller holds the permission over it: over everything, over what is his own, in one of its places, or over this one
/// because it was shared with him; or somebody he stands in for does, by the roles that are for him. The system may do all.
pub fn may<T: Resource>(permission: Permission) -> Rule<T> {
    Rule::made(vec![permission], move |asked| {
        if asked.is_only_looked_at() {
            return OF_HIM.to_owned();
        }
        if asked.caller.is_system() {
            return YES.to_owned();
        }
        if let Some(said) = asked.somebody_holds(permission, Some(&ReachedBy::of::<T>())) {
            return said;
        }
        if let Some(seat) = asked.among {
            return may_among::<T>(permission, seat, asked);
        }
        let reach = asked.reach(permission);
        if reach.everything {
            return YES.to_owned();
        }
        let mut parts = Vec::new();
        if reach.own
            && let Some(owner) = T::owner()
            && let Some(whose) = asked.as_whom().or(asked.caller.account)
        {
            let whose = asked.params.add(whose);
            parts.push(format!("{}{} = {whose}", asked.prefix, owner.name));
        }
        for at in T::places() {
            if let Some(ids) = reach.places.get(at.place.name) {
                let ids = asked.params.add(ids.clone());
                parts.push(format!("{}{} = ANY ({ids})", asked.prefix, at.name));
            }
        }
        if T::SHAREABLE
            && !asked.unshared
            && asked.held().shared(permission.name)
            && let Some(me) = asked.caller.account
        {
            let (me, now) = (asked.params.add(me), asked.params.add(asked.now));
            let (kind, name) = (asked.params.add(T::NAME), asked.params.add(permission.name));
            parts.push(format!(
                "{}id = ANY (ARRAY(SELECT record_id FROM roka.share WHERE account_id = {me} AND kind = {kind} AND {name} = ANY (permissions) AND (until IS NULL OR until > {now})))",
                asked.prefix
            ));
        }
        match parts.len() {
            0 => NO.to_owned(),
            1 => parts.remove(0),
            _ => format!("({})", parts.join(" OR ")),
        }
    })
    .reading(T::owner().map(|owner| owner.name))
    .reading(T::places().into_iter().map(|at| at.name))
}

fn may_among<T: Resource>(permission: Permission, seat: Seat<'_>, asked: &mut Asked<'_>) -> String {
    let (seats, of) = (seat.seats(permission), asked.prefix);
    let mut parts: Vec<_> = seat
        .is_one(&seats.everywhere, asked.params)
        .into_iter()
        .collect();
    if let Some(owner) = T::owner()
        && let Some(own) = seat.is_one(&seats.own, asked.params)
    {
        parts.push(format!("{own} AND {of}{} = {}", owner.name, seat.whose()));
    }
    for at in T::places() {
        let (places, column) = (seats.places.get(at.place.name), format!("{of}{}", at.name));
        parts.extend(seat.is_there(places, &column, asked.params));
    }
    if T::SHAREABLE && !asked.unshared && seat.turn == 0 {
        let now = asked.params.add(asked.now);
        let (kind, name) = (asked.params.add(T::NAME), asked.params.add(permission.name));
        let is_stopped = seat.crowd.callers.0.is_stopped("him.id", &now);
        parts.push(format!(
            "EXISTS (SELECT FROM roka.share s WHERE s.account_id = him.id AND s.kind = {kind} AND s.record_id = {of}id AND {name} = ANY (s.permissions) AND (s.until IS NULL OR s.until > {now})) AND NOT {is_stopped}"
        ));
    }
    match parts.len() {
        0 => NO.to_owned(),
        _ => format!("({})", parts.join(" OR ")),
    }
}

/// The caller holds the permission over anything at all, in whatever place: for a kind that lies in none and is there for all of
/// them (the products every store sells, seen by who keeps the stock of any). As with [`through`], it lets one see this and is no
/// permission over it: nobody shares it by it, and who has it for one record that was shared with him has it nowhere else. The system
/// may do all.
pub fn may_anywhere<T>(permission: Permission) -> Rule<T> {
    let mut rule = Rule::plain(move |asked| {
        if asked.is_only_looked_at() {
            return OF_HIM.to_owned();
        }
        if let Some(said) = asked.somebody_holds(permission, None) {
            return said;
        }
        if let Some(seat) = asked.among {
            let seats = seat.seats(permission);
            let is_one = seat.is_one(&seats.anywhere, asked.params);
            return is_one.unwrap_or_else(|| NO.to_owned());
        }
        let may = asked.caller.is_system() || asked.held().has_by_grant(permission.name);
        if may { YES } else { NO }.to_owned()
    });
    rule.via.push(permission);
    rule
}

/// It is seen through another kind that points at it: whoever sees one of the `O` whose `column` names it (by `O`'s own rule,
/// [`Resource::visible`]) sees it too (a project is seen by who sees one of its tasks, which are in his team). One condition
/// still: a subquery over the other's table, with the other's rule turned into SQL the same way. `column` needs an index that
/// begins with it: the program will not start without one. A rule that comes back to a kind on the way lets nobody, and the program
/// does not start, naming the kinds.
pub fn through<T: Resource, O: Resource, V: Into<Option<Uuid>>>(column: Column<O, V>) -> Rule<T> {
    through_only(column, anyone())
}

/// As [`through`], of only those `O` that `narrower` lets as well (a project is seen by who sees one of its tasks that is still
/// open): it narrows `O`'s rule, never widens it.
pub fn through_only<T: Resource, O: Resource, V: Into<Option<Uuid>>>(
    column: Column<O, V>,
    narrower: Rule<O>,
) -> Rule<T> {
    let rule = seen::<O>().and(narrower);
    let (alias, over) = (format!("through_{}", O::NAME), ReachedBy::of::<O>());
    in_rows("id", rule, alias, (O::TABLE, column.name), Some(over))
        .searching([(O::TABLE, column.name)])
}

/// What a column that points to a record of a kind holds: its id, or none.
pub trait Points {
    type To: Resource;
}
impl<O: Resource> Points for Id<O> {
    type To = O;
}
impl<O: Resource> Points for Option<Id<O>> {
    type To = O;
}

/// It is seen through the record its `column` points to: whoever sees that one (by its own rule, [`Resource::visible`]) sees
/// it too (a task is seen by whoever sees its team; access that comes from belonging somewhere is a rule, not shares to keep in
/// step). One condition still: a subquery over the other's table by its id. What lets one see the other only counts as `via`.
pub fn along<T: Resource, V: Points>(column: Column<T, V>) -> Rule<T> {
    along_only(column, anyone())
}

/// As [`along`], of only those it points to that `narrower` lets as well (a team's tasks are seen by its members, not by all
/// who see the team): it narrows the other's rule, never widens it. A condition on this kind itself (only open tasks) is
/// `and`ed to the result.
pub fn along_only<T: Resource, V: Points>(column: Column<T, V>, narrower: Rule<V::To>) -> Rule<T> {
    let rule = seen::<V::To>().and(narrower);
    let alias = format!("along_{}", <V::To as Resource>::NAME);
    let (its, over) = (<V::To as Resource>::TABLE, ReachedBy::of::<V::To>());
    let mut rule =
        in_rows(column.name, rule, alias, (its, "id"), Some(over)).reading([column.name]);
    rule.follows.push(column.name);
    rule
}

thread_local! {
    static FOLLOWED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn seen<O: Resource>() -> Rule<O> {
    let rule = following::<O>();
    let says = rule.says;
    Rule {
        says: Box::new(move |asked| {
            let said = says(asked);
            asked.asks_of(|only| {
                *only = Only {
                    sees_by_both: only.by_both || only.sees_by_both,
                    ..Only::default()
                }
            });
            said
        }),
        ..rule
    }
}

fn following<O: Resource>() -> Rule<O> {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            FOLLOWED.with(|on| on.borrow_mut().pop());
        }
    }
    let back = FOLLOWED.with(|on| {
        let mut on = on.borrow_mut();
        let back = on.iter().position(|kind| *kind == O::NAME).map(|at| {
            let way: Vec<&str> = on[at..].iter().copied().chain([O::NAME]).collect();
            format!(
                "a rule comes back to itself through another kind: {}",
                way.join(" → ")
            )
        });
        on.push(O::NAME);
        back
    });
    let _leave = Leave;
    match back {
        Some(said) => broken(said),
        None => O::visible(),
    }
}

fn broken<T>(said: String) -> Rule<T> {
    let sentence = said.clone();
    let mut rule = Rule::plain(move |asked| {
        let at = asked.params.add(sentence.clone());
        format!("({at}::text::integer IS NULL)")
    });
    rule.broken = Some(said);
    rule
}

impl<T, V> Column<T, V> {
    /// It is the caller himself. In [`Resource::visible`] the column needs an index that begins with it, as with [`owned`].
    pub fn is_caller(self) -> Rule<T>
    where
        V: NamesAccount,
    {
        let name = self.name;
        let mut rule = Rule::plain(move |asked| asked.is_he(name)).holding([name]);
        rule.own.push(name);
        rule
    }
}

impl<T: 'static, V: Field + Clone + Send + Sync + 'static> Column<T, V> {
    pub fn is(self, value: impl Into<V>) -> Rule<T> {
        let name = self.name;
        let alone = self.columns().len() == 1;
        let mut rule = self.compared("=", value.into());
        rule.held.extend(alone.then_some(name));
        rule
    }
    pub fn is_one_of(self, values: impl IntoIterator<Item = impl Into<V>>) -> Rule<T> {
        let values: Vec<V> = values.into_iter().map(Into::into).collect();
        if values.is_empty() {
            return nobody();
        }
        Rule::plain(move |asked| {
            let columns = self.columns().into_iter();
            let columns: Vec<_> = columns.map(|c| format!("{}{c}", asked.prefix)).collect();
            V::one_of(&values, &columns, asked.params)
        })
        .reading([self.name])
    }
    fn compared(self, how: &'static str, value: V) -> Rule<T> {
        Rule::plain(move |asked| {
            let says = |(nth, (column, mark)): (usize, (String, String))| {
                let how = if nth == 0 { how } else { "=" };
                let column = V::compared(&format!("{}{column}", asked.prefix));
                format!("{column} {how} {mark}")
            };
            let marks = value.marks(asked.params);
            let columns = self.columns().into_iter().zip(marks);
            let all: Vec<_> = columns.enumerate().map(says).collect();
            all.join(" AND ")
        })
        .reading([self.name])
    }
}

impl<T: 'static, V: Ordered> Column<T, V> {
    pub fn at_least(self, value: impl Into<V>) -> Rule<T> {
        self.compared(">=", value.into())
    }
    pub fn more_than(self, value: impl Into<V>) -> Rule<T> {
        self.compared(">", value.into())
    }
    pub fn at_most(self, value: impl Into<V>) -> Rule<T> {
        self.compared("<=", value.into())
    }
    pub fn less_than(self, value: impl Into<V>) -> Rule<T> {
        self.compared("<", value.into())
    }
    /// From the first on, up to the last and not that one: `Order::placed_at.is_within(db.day(today))`.
    pub fn is_within<E: Into<V>>(self, between: std::ops::Range<E>) -> Rule<T> {
        self.at_least(between.start)
            .and(self.less_than(between.end))
    }
}

/// A moment, or one that may be missing: what is missing is neither before nor after.
pub trait Moment {}
impl Moment for Timestamp {}
impl Moment for Option<Timestamp> {}

impl<T, V: Moment> Column<T, V> {
    /// It is over by now, or is just now.
    pub fn has_passed(self) -> Rule<T> {
        self.now("<=")
    }
    pub fn is_to_come(self) -> Rule<T> {
        self.now(">")
    }
    fn now(self, how: &'static str) -> Rule<T> {
        let name = self.name;
        Rule::plain(move |asked| {
            let now = asked.params.add(asked.now);
            format!("{}{name} {how} {now}", asked.prefix)
        })
        .reading([name])
    }
}
impl<T, V> Column<T, Option<V>> {
    pub fn is_missing(self) -> Rule<T> {
        let name = self.name;
        Rule::plain(move |asked| format!("{}{name} IS NULL", asked.prefix)).reading([name])
    }
    pub fn is_there(self) -> Rule<T> {
        let name = self.name;
        let there = Rule::plain(move |asked| format!("{}{name} IS NOT NULL", asked.prefix));
        let mut there = there.reading([name]);
        there.there.push(name);
        there
    }
}
