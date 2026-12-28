//! What is to be seen of each kind of data, said once: the same rule opens one, finds many, and counts them.

use std::{collections::BTreeSet, sync::Arc};

use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Account, Caller, Callers, Column, Field, Held, Id, IsAccount, Params, Part, Permission, Place,
    Places, Reach, Record, StandsFor, Which, record::Ordered,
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
/// By a field that names an account ([`NamesAccount`]).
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

/// Permissions over a kind, and over others it is seen through.
pub(crate) type Names = (BTreeSet<&'static str>, BTreeSet<&'static str>);
type Says = dyn Fn(&mut Asked<'_>) -> String + Send + Sync;

/// A condition on the rows of `T`, put together of small ones. It becomes SQL and nothing else, so one row and many are
/// always judged the same.
pub struct Rule<T> {
    says: Box<Says>,
    /// The permissions in it, over this kind.
    needs: Vec<Permission>,
    /// The permissions it asks over another kind that points at this one ([`through`]): they let one see this, but are no
    /// permissions over it (nobody shares it by them, a module does not hold them for it).
    via: Vec<Permission>,
    /// The columns of other tables it looks rows up by (table, column): each needs an index that begins with it, which the
    /// program looks for when it starts.
    searched: Vec<(&'static str, &'static str)>,
    /// What it asks of the rows of other tables (table, column): by an index of one of these those few are found it holds for.
    found: Vec<(&'static str, &'static str)>,
    /// The columns of this kind it looks at: what has to be kept of one that goes for the rule to be asked of it afterwards.
    reads: Vec<&'static str>,
    /// Those of them it holds to one value: beside each other in an index, what comes behind them there is still in order.
    held: Vec<&'static str>,
    /// It is, or has in it, SQL of one's own that does not say what it looks at ([`Rule::looks_up`]).
    untold: bool,
    /// The columns of this kind that say it is the caller's own: whoever has few of many finds them by an index that begins with it.
    own: Vec<&'static str>,
    /// Who it is not to be: whoever holds what it asks for, and is one of these, may not all the same.
    not_he: Vec<NotHe>,
    /// A mistake in how it was made (it comes back to itself through [`through`]): it lets nobody, and the program does not
    /// start.
    broken: Option<String>,
    of: std::marker::PhantomData<fn() -> T>,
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

/// It is not asked of the caller, but whether there is anybody who may ([`Reader::falls_to`](crate::Reader::falls_to)).
#[derive(Clone)]
pub(crate) struct Somebody<'a> {
    pub(crate) callers: &'a dyn Callers,
    /// By what the record that stands there is reached, where it is one that is.
    pub(crate) over: Option<ReachedBy>,
    /// Who is left out, each with what stands before the columns of the record that says so.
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
    /// The same further within, where those of the other record are left out too.
    fn at(&self, over: Option<ReachedBy>, prefix: &str, but: &[NotHe]) -> Self {
        let more = but.iter().map(|one| (prefix.to_owned(), one.clone()));
        Self {
            callers: self.callers,
            over,
            but: self.but.iter().cloned().chain(more).collect(),
        }
    }
}

/// Who asks, when, and in which system: whatever a rule becomes SQL for.
#[derive(Clone, Copy)]
pub(crate) struct Here<'a> {
    pub(crate) caller: &'a Caller,
    pub(crate) now: Timestamp,
    pub(crate) places: &'a Places,
}

/// What a rule is told when it becomes SQL.
pub struct Asked<'a> {
    pub caller: &'a Caller,
    pub now: Timestamp,
    pub params: &'a mut Params,
    /// What stands before each column: `` or `orders.`.
    pub prefix: &'a str,
    pub(crate) places: &'a Places,
    /// It is asked whether the caller may as this one, for whom he stands in; none: by what is his own.
    pub(crate) turn: Option<&'a StandsFor>,
    /// It stands within a [`not`]: what is so of either of the two is asked, for neither is it to be so.
    pub(crate) denied: bool,
    /// It is asked whether anybody may, whoever asks.
    pub(crate) somebody: Option<&'a Somebody<'a>>,
    /// What was shared by itself does not count ([`unshared`]).
    pub(crate) unshared: bool,
}

impl<'a> Asked<'a> {
    /// The same asked further within, with other columns before it or other parameters.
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
            turn: self.turn,
            denied: self.denied,
            somebody: self.somebody,
            unshared: self.unshared,
        }
    }
    /// That anybody holds this, where that is what is asked: over the record that stands there, or anything at all. Within a [`not`] there
    /// always is somebody who does not.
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
    /// The SQL that gives each place of a kind and the one it is directly within, where they are within each other: for a condition
    /// of one's own over who holds something around a place.
    pub fn parents(&self, place: Place) -> Option<&'static str> {
        self.places.parents(place.name)
    }
    /// What is held by whoever's right this is about: the caller's own, or that of the one he does it as.
    fn held(&self) -> &'a Held {
        self.turn.map_or(&self.caller.held, |one| &one.held)
    }
    /// How far a permission goes for whoever's right this is about: a condition of one's own asks this, not the caller, for it is asked
    /// again for each of those he stands in for.
    pub fn reach(&self, permission: Permission) -> Arc<Reach> {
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
        self.turn.map(|one| one.account)
    }
    /// It is the caller, by this column. What he may do as another is not what is his own; but where it must not be himself, it
    /// must not be the other either.
    fn is_he(&mut self, column: &str) -> String {
        let Some(me) = self.caller.account.filter(|_| self.somebody.is_none()) else {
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

impl<T> Rule<T> {
    /// A condition of one's own in SQL, with the permissions it asks: each column with `asked.prefix` before it, each value
    /// by `asked.params`.
    pub fn new(
        needs: Vec<Permission>,
        says: impl Fn(&mut Asked<'_>) -> String + Send + Sync + 'static,
    ) -> Self {
        // It is put beside others: what it says stays together.
        let asks = needs.clone();
        let made = Self::made(needs, move |asked| {
            // What it says of one who holds these cannot be asked of all: that somebody holds each has to do.
            if let Some(those) = asked.somebody
                && !asks.is_empty()
            {
                let over = those.over.as_ref();
                let each = asks.iter();
                let each = each.filter_map(|one| asked.somebody_holds(*one, over));
                return format!("({})", each.collect::<Vec<_>>().join(AND));
            }
            match says(asked) {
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
            untold: false,
            own: Vec::new(),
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
    /// It is so only of one value of these columns.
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
    /// Of one written in SQL: it looks at these columns of the kind itself, and at nothing else that a program has to have an index for.
    #[doc(hidden)]
    #[must_use]
    pub fn looks_at(mut self, columns: impl IntoIterator<Item = &'static str>) -> Self {
        self.untold = false;
        self.reading(columns)
    }
    /// It does not let these, though they hold what it asks for.
    pub(crate) fn not_letting(mut self, these: NotHe) -> Self {
        self.not_he.push(these);
        self
    }
    /// The condition, to stand behind WHERE.
    pub fn sql(&self, asked: &mut Asked<'_>) -> String {
        (self.says)(asked)
    }
    /// It asks for no right.
    pub(crate) fn is_open(&self) -> bool {
        self.needs.is_empty() && self.via.is_empty()
    }
    /// Whether it asks anything of who is calling: a right, or that it is his own.
    pub(crate) fn asks(&self) -> bool {
        !self.is_open() || !self.own.is_empty()
    }
    /// Whose rights it is asked by, one after the other: the caller's own, and where it asks for any, those of each he stands in for.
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
    /// The condition in SQL for whoever calls: by what is his own, or as one he stands in for.
    pub(crate) fn said(&self, here: Here<'_>, prefix: &str, params: &mut Params) -> String {
        let turns = self
            .turns(here.caller)
            .map(|turn| move |params: &mut Params| self.said_in(turn, here, prefix, params));
        either(turns, (" OR ", YES, NO), params)
    }
    /// The same by the rights of one of them.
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
            turn,
            denied: false,
            somebody: None,
            unshared: false,
        })
    }
    /// The permissions over this kind it asks: what a route weighs, what may be shared, what a module holds.
    pub fn permissions(&self) -> &[Permission] {
        &self.needs
    }
    /// The permissions it asks over another kind that points at this one ([`through`]).
    pub fn via(&self) -> &[Permission] {
        &self.via
    }
    /// The permissions in it by their names: those over this kind, and those over another it goes through.
    pub(crate) fn names(&self) -> Names {
        let of = |all: &[Permission]| all.iter().map(|p| p.name).collect();
        (of(&self.needs), of(&self.via))
    }
    /// The columns of other tables it looks rows up by: (table, column).
    pub fn searched(&self) -> &[(&'static str, &'static str)] {
        &self.searched
    }
    /// What it asks of the rows of other tables: (table, column).
    pub(crate) fn found(&self) -> &[(&'static str, &'static str)] {
        &self.found
    }
    /// What a rule that says who sees a kind wants an index for: (table, column). Beside what it looks up elsewhere it is whose they
    /// are: a list of his own would read those of everybody.
    pub(crate) fn wants(&self) -> Vec<(&'static str, &'static str)>
    where
        T: Resource,
    {
        let own = self.own.iter().map(|column| (T::TABLE, *column));
        self.searched.iter().copied().chain(own).collect()
    }
    /// The columns of this kind that say it is the caller's own.
    #[doc(hidden)]
    pub fn own(&self) -> &[&'static str] {
        &self.own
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
    /// The one permission without which it lets nobody, whoever he is; none where it may let somebody without, or there are several.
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
        };
        let without = self.said_in(None, here, "", &mut Params::default());
        (without == NO).then_some(*first)
    }
    /// It is another by who is calling, or by what he may.
    #[doc(hidden)]
    pub fn asks_who(&self) -> bool {
        let places = Places::default();
        let said = |caller: &Caller| {
            let mut params = Params::default();
            let here = Here {
                caller,
                now: Timestamp::UNIX_EPOCH,
                places: &places,
            };
            let sql = self.said_in(None, here, "", &mut params);
            format!("{sql} {:?}", params.refs().collect::<Vec<_>>())
        };
        let nobody = said(&Caller::anonymous(crate::Origin::default()));
        let somebody = Caller {
            account: Some(Id::new(Uuid::nil())),
            ..Caller::default()
        };
        self.asks() || said(&Caller::system("")) != nobody || said(&somebody) != nobody
    }
    /// The columns of this kind it looks at, each once.
    pub(crate) fn reads(&self) -> &[&'static str] {
        &self.reads
    }
    /// Those of them of which it lets only one value, each once.
    pub(crate) fn held(&self) -> &[&'static str] {
        &self.held
    }
    /// It looks at something by SQL of one's own, and nothing in it says at what.
    pub(crate) fn is_untold(&self) -> bool {
        self.untold && self.reads.is_empty() && self.found.is_empty()
    }
    /// It looks at nothing but columns of the kind that it says.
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

/// These conditions put together by a word. What decides it alone needs nothing of the others: their parameters are not given, or
/// the statement would have more than it says.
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
    // The same column looked up by two of them wants one index.
    searched.sort_unstable();
    searched.dedup();
    let mut found: Vec<_> = rules.iter().flat_map(|r| r.found.iter().copied()).collect();
    found.sort_unstable();
    found.dedup();
    let mut reads: Vec<_> = rules.iter().flat_map(|r| r.reads.iter().copied()).collect();
    reads.sort_unstable();
    reads.dedup();
    // Of several of which one is enough, none holds for all of them.
    let mut held: Vec<_> = if word == AND || rules.len() == 1 {
        rules.iter().flat_map(|r| r.held.iter().copied()).collect()
    } else {
        Vec::new()
    };
    held.sort_unstable();
    held.dedup();
    let untold = rules.iter().any(|r| r.untold);
    let mut own: Vec<_> = rules.iter().flat_map(|r| r.own.iter().copied()).collect();
    own.sort_unstable();
    own.dedup();
    let mut not_he: Vec<_> = rules.iter().flat_map(|r| r.not_he.clone()).collect();
    not_he.sort_unstable();
    not_he.dedup();
    // One part that cannot be made makes the whole fail where it is asked: no other part may decide it away into a silent no.
    if let Some(said) = rules.iter().find_map(|r| r.broken.clone()) {
        return broken(said);
    }
    let mut joined = Rule::made(needs, move |asked| {
        let (caller, now, prefix) = (asked.caller, asked.now, asked.prefix);
        let (places, turn) = (asked.places, asked.turn);
        let (denied, somebody, unshared) = (asked.denied, asked.somebody, asked.unshared);
        let each = rules.iter().map(|rule| {
            move |params: &mut Params| {
                rule.sql(&mut Asked {
                    caller,
                    now,
                    params,
                    prefix,
                    places,
                    turn,
                    denied,
                    somebody,
                    unshared,
                })
            }
        });
        either(each, (word, decides, nothing), asked.params)
    });
    joined.via = via;
    joined.searched = searched;
    joined.found = found;
    joined.reads = reads;
    joined.held = held;
    joined.untold = untold;
    joined.own = own;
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

/// What `mine` names is the `theirs` of one of the rows of another table that the rule lets: one condition, a subquery. Asked as
/// EXISTS: beside others by OR, the database then goes row by row or finds all of them first, whichever is less, and by itself it
/// begins with the few it finds; of IN it does neither. What lets one see those rows is no permission over this kind.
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
        // One within one of the same name would mean itself by both.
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
        format!(
            "EXISTS (SELECT FROM {table} AS {alias} WHERE {alias}.{theirs} = {of}{mine} AND {inner})"
        )
    });
    seen.via = [rule.needs, rule.via].concat();
    seen.searched = rule.searched;
    seen.found = rule.found;
    seen.untold = rule.untold;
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
        says: Box::new(move |asked| match asked.turn {
            None => says(asked),
            Some(_) => NO.to_owned(),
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
        if asked.caller.is_system() {
            return YES.to_owned();
        }
        if let Some(said) = asked.somebody_holds(permission, Some(&ReachedBy::of::<T>())) {
            return said;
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
        // Most have nothing shared with them for this: nothing is asked of the shares then.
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

/// The caller holds the permission over anything at all, in whatever place: for a kind that lies in none and is there for all of
/// them (the products every store sells, seen by who keeps the stock of any). As with [`through`], it lets one see this and is no
/// permission over it: nobody shares it by it. The system may do all.
pub fn may_anywhere<T>(permission: Permission) -> Rule<T> {
    let mut rule = Rule::plain(move |asked| {
        if let Some(said) = asked.somebody_holds(permission, None) {
            return said;
        }
        let may = asked.caller.is_system() || asked.held().has(permission.name);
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
    let rule = following::<O>().and(narrower);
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
    let rule = following::<V::To>().and(narrower);
    let alias = format!("along_{}", <V::To as Resource>::NAME);
    let (its, over) = (<V::To as Resource>::TABLE, ReachedBy::of::<V::To>());
    in_rows(column.name, rule, alias, (its, "id"), Some(over)).reading([column.name])
}

thread_local! {
    /// The kinds whose own rules (`visible()`) are being made, one within the other: one that comes again would never end.
    static FOLLOWED: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `O`'s own rule, made for a rule that is seen through it. Only the kinds whose `visible()` is entered are on the way, so
/// another rule of a kind (one an action asks) is never taken for its own. A rule that comes back to a kind on the way is a
/// mistake of the code: instead of a stack that overflows, a rule that says the kinds on the way ([`Rule::broken`]); the
/// program asks it of every kind's own rule when it starts, and one turned into SQL anyway (an action's, a field's) fails the
/// statement with that sentence, never letting nobody without a word.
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

/// A rule that cannot be made: turned into SQL, it makes the statement fail and says why (the database cannot read the sentence
/// as a number, and the error names it), so the request fails and the log has the kinds.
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

/// What is compared is the same here as it is in SQL: a text only with what it is, not with what comes before it, for that
/// hangs on the language. A field that is empty is none of what it is compared with.
impl<T: 'static, V: Field + Clone + Send + Sync + 'static> Column<T, V> {
    pub fn is(self, value: impl Into<V>) -> Rule<T> {
        let name = self.name;
        // Money is held to its currency and its amount, a quantity to its unit: those are two columns.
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
            // Only the amount is more or less; its currency, or its unit, is the same or not.
            let says = |(nth, (column, mark)): (usize, (String, String))| {
                let how = if nth == 0 { how } else { "=" };
                format!("{}{column} {how} {mark}", asked.prefix)
            };
            let marks = value.marks(asked.params);
            let columns = self.columns().into_iter().zip(marks);
            let all: Vec<_> = columns.enumerate().map(says).collect();
            all.join(" AND ")
        })
        .reading([self.name])
    }
}

/// More and less, earlier and later. What is empty is neither.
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
        Rule::plain(move |asked| format!("{}{name} IS NOT NULL", asked.prefix)).reading([name])
    }
}
