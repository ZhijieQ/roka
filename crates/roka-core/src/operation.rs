//! What can be done with a record, said once for its kind: who may, and what has to hold for it to be done. The same rule refuses
//! whoever does it all the same ([`crate::Tx::lock`]) and tells a page beforehand what it may offer ([`crate::Reader::open`]).

use serde::Serialize;
use serde_json::{Value as Json, json};
use tokio_postgres::Row;

use crate::{
    By, Caller, Code, Id, Params, Reader, Refusal, Resource, Result, Rule, Schema, StandsFor, Told,
    WhyNot,
    rule::NO,
    told::whys,
    tx::{its_own, steps},
};

/// Something that has to hold for it to be done.
pub(crate) struct When<T> {
    pub(crate) holds: Rule<T>,
    /// What it is refused with.
    code: Code,
    /// What is told with the code.
    tells: Vec<(&'static str, Told<T>)>,
    /// Whoever may do it is told beforehand that it does not hold.
    told: bool,
}

impl<T: Resource> When<T> {
    /// What is told with the code, as columns of the statement that asks whether it holds; `at` tells them from others. `by`: by the
    /// rights of whom, and what stands before the columns of the record.
    pub(crate) fn columns(
        &self,
        db: &Reader,
        by: (Option<&StandsFor>, &str),
        at: &str,
        params: &mut Params,
    ) -> Vec<String> {
        let each = self.tells.iter();
        each.flat_map(|(name, value)| value.columns(db, by, &format!("told {at} {name}"), params))
            .collect()
    }
    /// Why it cannot be done where this does not hold, by those columns.
    pub(crate) fn why(&self, row: &Row, at: &str) -> Result<WhyNot> {
        let each = self.tells.iter().map(|(name, value)| {
            let value = value.read(row, &format!("told {at} {name}"))?;
            Ok(((*name).to_owned(), value))
        });
        Ok(WhyNot {
            code: self.code.name().to_owned(),
            values: each.collect::<Result<_>>()?,
        })
    }
}

/// Something that can be done with a record of `T`.
pub struct Operation<T> {
    pub(crate) name: &'static str,
    pub(crate) who: Rule<T>,
    when: Vec<When<T>>,
    /// That he did none of the steps it is kept apart from ([`Resource::apart`]).
    apart: Option<When<T>>,
    pub(crate) only: Vec<(&'static str, Rule<T>)>,
    pub(crate) given: Vec<&'static str>,
    /// What is wrong with how it was said.
    wrong: Option<&'static str>,
}

impl<T: Resource> Operation<T> {
    /// `Operation::new("cancel", owned())`. The name is the last part of its address (`POST /api/orders/{id}/cancel`); `change` for
    /// a PUT of the record, `remove` for a DELETE.
    pub fn new(name: &'static str, who: Rule<T>) -> Self {
        let others = steps::others::<T>(name);
        let apart = (!others.is_empty()).then(|| When {
            holds: steps::not_by_him(others),
            code: Code::forbidden(steps::SAME),
            tells: Vec::new(),
            told: true,
        });
        Self {
            name,
            apart,
            ..Self::from(who)
        }
    }
}

impl<T> Operation<T> {
    /// It is there to be done only where this holds, which is mostly the state it is done in: `.when(Order::status.is(Placed),
    /// "order_not_open")`. Elsewhere a page does not hear of it, and whoever does it all the same is refused with the code. The first
    /// that does not hold is told. What hangs on other tables, which others may change meanwhile, is asked again once the record is
    /// locked.
    ///
    /// Refused is a 422: not now. Where it is that it is not his, whatever its state, and he is to be told more of it than that he may not,
    /// `.when(at_his_store, Code::forbidden("not_your_store"))` is a 403.
    #[must_use]
    pub fn when(self, holds: Rule<T>, code: impl Into<Code>) -> Self {
        self.and(holds, code.into(), false)
    }
    /// As [`Operation::when`], but a page shows it where this does not hold, as something that cannot be done yet, and says why: what
    /// whoever may do it would look for, and can do something about.
    #[must_use]
    pub fn needs(self, holds: Rule<T>, code: impl Into<Code>) -> Self {
        self.and(holds, code.into(), true)
    }
    fn and(mut self, holds: Rule<T>, code: Code, told: bool) -> Self {
        self.when.push(When {
            holds,
            code,
            tells: Vec::new(),
            told,
        });
        self
    }
    /// What is told where the condition said just before does not hold, for a page to put into its words: a field of the record
    /// (`.tells("total", Order::total)`), or worked out ([`Told::new`]). It goes with the code into the refusal and into what an
    /// opened record says of what can be done with it.
    #[must_use]
    pub fn tells(mut self, name: &'static str, value: impl Into<Told<T>>) -> Self {
        match self.when.last_mut() {
            Some(when) => when.tells.push((name, value.into())),
            None => self.wrong = Some("tells a value before it says what has to hold"),
        }
        self
    }
    /// A field of what is sent for it that is only for whom this lets: a page does not ask the others for it, and whoever sends it
    /// all the same is refused (403 `field_not_yours`), as [`Operation::given`] says that he did.
    #[must_use]
    pub fn only(mut self, field: &'static str, who: Rule<T>) -> Self {
        self.only.push((field, who));
        self
    }
    /// What of the fields that are only for some was sent: `approving().given(input.unpaid.map(|_| "unpaid"))`.
    #[must_use]
    pub fn given(mut self, fields: impl IntoIterator<Item = &'static str>) -> Self {
        self.given.extend(fields);
        self
    }
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// What has to hold, in the order in which it is told. What he cannot change is told last.
    pub(crate) fn whens(&self) -> impl Iterator<Item = &When<T>> {
        self.when.iter().chain(&self.apart)
    }
    /// That it can be done now, as one rule: for whom it is, and all that has to hold.
    pub fn can(self) -> Rule<T>
    where
        T: 'static,
    {
        let when = self.when.into_iter().chain(self.apart);
        crate::all(std::iter::once(self.who).chain(when.map(|one| one.holds)))
    }
    /// Whose rights it is weighed by, one after the other. By each as a whole: who may, what has to hold and which fields are his go
    /// together, and nobody does by the right of one what only another may.
    pub(crate) fn turns<'a>(
        &self,
        caller: &'a Caller,
    ) -> impl Iterator<Item = Option<&'a StandsFor>> + use<'a, T> {
        self.who.turns(caller)
    }
    /// That he can do it now: that it is for him, and all holds that has to. None: it is for him with nothing at all.
    pub(crate) fn can_be_done(&self, says: &mut impl FnMut(&Rule<T>) -> String) -> Option<String> {
        let who = says(&self.who);
        if who == NO {
            return None;
        }
        let mut all = vec![format!("({who})")];
        let when = self.whens().map(|one| &one.holds);
        all.extend(when.map(|rule| format!("({})", says(rule))));
        Some(all.join(" AND "))
    }
    /// The columns that ask how it stands with a record, by the rights of each he may do it by; `at` tells them from those of others.
    /// `says`: what a rule says by the rights of one.
    fn columns(
        &self,
        db: &Reader,
        at: &str,
        says: impl Fn(Option<&StandsFor>, &Rule<T>, &mut Params) -> String,
        params: &mut Params,
    ) -> Vec<String>
    where
        T: Resource,
    {
        let mut columns = Vec::new();
        for (by, turn) in self.turns(db.caller()).enumerate() {
            let mut asks = |rule: &Rule<T>, called: String, params: &mut Params| {
                let says = says(turn, rule, params);
                columns.push(format!("({says}) IS TRUE AS \"{called}\""));
            };
            asks(&self.who, format!("may {at}{by}"), params);
            for (nth, when) in self.whens().enumerate() {
                asks(&when.holds, format!("when {at}{by} {nth}"), params);
            }
            for (field, who) in &self.only {
                asks(who, format!("only {at}{by} {field}"), params);
            }
            for (nth, when) in self.whens().enumerate() {
                let its_own = its_own::<T>();
                columns.extend(when.columns(
                    db,
                    (turn, &its_own),
                    &format!("{at}{by} {nth}"),
                    params,
                ));
            }
        }
        columns
    }
    /// What those columns say: the furthest he comes with it ([`furthest`]); none where it is not for him. `all`: also what is in the way
    /// where it is not there to be done, which an opened record does not name.
    fn stands(&self, db: &Reader, row: &Row, at: &str, all: bool) -> Result<Option<Can>>
    where
        T: Resource,
    {
        let mut each = Vec::new();
        for by in 0..self.turns(db.caller()).count() {
            each.extend(self.stands_by(row, &format!("{at}{by}"), all)?);
        }
        Ok(furthest(each))
    }
    /// The same by the rights of one, and how far he comes by them.
    fn stands_by(&self, row: &Row, at: &str, all: bool) -> Result<Option<(usize, Can)>>
    where
        T: Resource,
    {
        let is = |name: String| row.try_get::<_, bool>(name.as_str());
        if !is(format!("may {at}"))? {
            return Ok(None);
        }
        let mut fails = Vec::new();
        for (nth, when) in self.whens().enumerate() {
            if !is(format!("when {at} {nth}"))? {
                fails.push((nth, when));
            }
        }
        if !all && fails.iter().any(|(_, when)| !when.told) {
            return Ok(None);
        }
        let mut without = Vec::new();
        for (field, _) in &self.only {
            if !is(format!("only {at} {field}"))? {
                without.push(*field);
            }
        }
        let (far, why) = match fails.first() {
            Some((nth, when)) => (*nth, Some(when.why(row, &format!("{at} {nth}"))?)),
            None => (usize::MAX, None),
        };
        let can = Can {
            name: self.name,
            why,
            others: Vec::new(),
            without,
        };
        Ok(Some((far, can)))
    }
    /// By which columns those few are found that he can do it with: its own, and those of other tables.
    pub(crate) fn found_by(&self) -> Vec<(&'static str, &'static str)>
    where
        T: Resource,
    {
        let when = self.whens().map(|one| &one.holds);
        let all = std::iter::once(&self.who).chain(when);
        all.flat_map(Rule::finds).collect()
    }
    /// Its name, and what it is refused with where that does not hold.
    pub fn codes(&self) -> (&'static str, Vec<Code>)
    where
        T: Resource,
    {
        let each = self.whens().map(|one| {
            let tells = one
                .tells
                .iter()
                .map(|(name, value)| (*name, value.schema()));
            one.code.clone().telling(tells)
        });
        (self.name, each.collect())
    }
    /// How it is refused with this code, which is one of its own.
    pub(crate) fn status_of(&self, code: &str) -> u16 {
        let mut all = self.whens().map(|one| &one.code);
        all.find(|one| one.name() == code).map_or(422, Code::status)
    }
    /// What is wrong with how its rules were made.
    fn broken(&self) -> Option<String> {
        if let Some(wrong) = self.wrong {
            return Some(format!("the operation {} {wrong}", self.name));
        }
        let when = self.whens().map(|one| &one.holds);
        let only = self.only.iter().map(|(_, rule)| rule);
        let mut all = std::iter::once(&self.who).chain(when).chain(only);
        all.find_map(Rule::broken).map(str::to_owned)
    }
}

/// A rule by itself says who may, and nothing of when.
impl<T> From<Rule<T>> for Operation<T> {
    fn from(who: Rule<T>) -> Self {
        Self {
            name: "",
            who,
            when: Vec::new(),
            apart: None,
            only: Vec::new(),
            given: Vec::new(),
            wrong: None,
        }
    }
}

/// Something the caller may do with a record: now, or once it has what it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Can {
    pub name: &'static str,
    /// What it needs first ([`Operation::needs`]), as it would be refused: a code, and what is told with it. None: he can.
    #[serde(flatten)]
    pub why: Option<WhyNot>,
    /// Why not by the rights of those he stands in for, where that is something else.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<WhyNot>,
    /// The fields of what is sent for it that are not for him.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub without: Vec<&'static str>,
}

/// One record as the caller sees it, with what he may do with it: `{…its fields, "can": [{"name": "cancel"}, {"name": "refund",
/// "code": "order_not_paid"}]}`. What is not for him, or not there to be done as the record stands, is not named.
#[derive(Clone, Debug, Serialize)]
pub struct Opened<T> {
    #[serde(flatten)]
    pub record: T,
    pub can: Vec<Can>,
    /// He may see what was done to it (`GET /api/history`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// By which grant he did what this is the answer to ([`crate::Tx::open`]); left out where it was only looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<By>,
}

impl<T> Opened<T> {
    pub(crate) fn done_by(mut self, by: By) -> Self {
        self.by = Some(by);
        self
    }
}

impl<T: Schema> Schema for Opened<T> {
    fn schema() -> Json {
        let mut schema = T::schema();
        let Some(all) = schema.as_object_mut() else {
            return schema;
        };
        if let Some(title) = all.get("title").and_then(Json::as_str) {
            let title = format!("Opened{title}");
            all.insert("title".to_owned(), title.into());
        }
        if let Some(fields) = all.get_mut("properties").and_then(Json::as_object_mut) {
            fields.insert(
                "can".to_owned(),
                json!({"type": "array", "description": "What the caller may do with it now.", "items": {"type": "object", "required": ["name"], "properties": {
                    "name": {"type": "string", "description": "The last part of the address it is done at; change is a PUT, remove a DELETE."},
                    "code": {"type": "string", "description": "What it needs before it can be done; left out where it can."},
                    "values": {"type": "object", "description": "What is told with the code, by name, as where it is done all the same."},
                    "others": {"type": "array", "items": WhyNot::schema(), "description": "Why not by the rights of those he stands in for, where that is something else."},
                    "without": {"type": "array", "items": {"type": "string"}, "description": "The fields of what is sent for it that are not for him; left out where there are none."}
                }}}),
            );
            fields.insert(
                "history".to_owned(),
                json!({"type": "boolean", "description": "The caller may see what was done to it (GET /api/history); left out where he may not."}),
            );
            fields.insert("by".to_owned(), By::schema());
        }
        if let Some(Json::Array(needed)) = all.get_mut("required") {
            needed.push("can".into());
        }
        schema
    }
}

/// What is wrong with the operations of a kind, if anything: the program does not start with it.
pub(crate) fn wrong<T: Resource>() -> Option<String> {
    let all = T::operations();
    if let Some(said) = all.iter().find_map(Operation::broken) {
        return Some(said);
    }
    if let Some(said) = nowhere_held::<T>(&all).or_else(|| steps::wrong(&all)) {
        return Some(said);
    }
    let told = !all.is_empty() || T::history().is_some();
    let mut fields = T::fields().iter().map(|(name, _)| *name);
    if let Some(name) = fields.find(|name| told && ["can", "history", "by"].contains(name)) {
        return Some(format!(
            "{} has a field called {name}: a page is told by that name what may be done with one, that its history may be seen, or by which grant something was done",
            T::NAME
        ));
    }
    let mut names: Vec<_> = all.iter().map(|one| one.name).collect();
    names.sort_unstable();
    names
        .windows(2)
        .find_map(|two| {
            (two.first() == two.last())
                .then(|| two.first().copied())
                .flatten()
        })
        .map(|name| format!("{} says the operation {name} twice", T::NAME))
}

/// A kind of place it lies in, in which none of the permissions its rules ask can be held: no role given there would do anything
/// with it, so it says so nowhere.
fn nowhere_held<T: Resource>(operations: &[Operation<T>]) -> Option<String> {
    let asks = |rule: &Rule<T>| rule.permissions().to_vec();
    let mut asked = asks(&T::visible());
    asked.extend(T::history().iter().flat_map(asks));
    asked.extend(T::fields_seen().iter().flat_map(|field| asks(&field.who)));
    for one in operations {
        asked.extend(asks(&one.who));
        asked.extend(one.only.iter().flat_map(|(_, who)| asks(who)));
    }
    let lost = T::places()
        .into_iter()
        .find(|at| !asked.is_empty() && !asked.iter().any(|p| p.held_in(at.place.name)))?;
    Some(format!(
        "{} lies in a {}, and none of the permissions its rules ask can be held there: Permission::in_places",
        T::NAME,
        lost.place.name
    ))
}

/// What he can do now by one right counts before what another lets him do later; and where none lets him yet, the one by which he comes
/// furthest says why, as where he does it all the same ([`crate::Tx::lock`]), and beside it the others.
fn furthest(mut each: Vec<(usize, Can)>) -> Option<Can> {
    each.sort_by_key(|(far, _)| std::cmp::Reverse(*far));
    let all = each.iter_mut().filter_map(|(_, can)| can.why.take());
    let all: Vec<_> = all.collect();
    let (far, mut can) = each.into_iter().next()?;
    if far != usize::MAX {
        let (why, others) = whys(all)?;
        (can.why, can.others) = (Some(why), others);
    }
    Some(can)
}

impl Reader {
    /// Opens one by its id, with what the caller may do with it: 404 as [`Reader::find`].
    pub async fn open<T: Resource>(&self, id: Id<T>) -> Result<Opened<T>> {
        let opened = self.open_maybe(id).await?;
        opened.ok_or_else(|| Refusal::not_found().into())
    }

    /// The same, and none where he does not see it: for the answer to what may have taken it from his sight.
    pub async fn open_maybe<T: Resource>(&self, id: Id<T>) -> Result<Option<Opened<T>>> {
        self.known::<T>()?;
        self.watch(id);
        let mut params = Params::default();
        let at = params.add(id);
        let mut columns = vec![crate::field::select::<T>(self, &mut params, false, false)];
        let visible = self.rule(&T::visible(), &mut params);
        // Asked aside: what he may do lets him do nothing here, so it is not over this that the route's permission is weighed.
        let operations = T::operations();
        let says = |turn: Option<&StandsFor>, rule: &Rule<T>, params: &mut Params| {
            self.aside_in(turn, rule, params)
        };
        for (nth, one) in operations.iter().enumerate() {
            columns.extend(one.columns(self, &format!("{nth} "), says, &mut params));
        }
        if let Some(who) = &T::history() {
            let sees = self.aside(who, &mut params);
            columns.push(format!("({sees}) IS TRUE AS \"sees history\""));
        }
        let sql = format!(
            "SELECT {} FROM {} WHERE id = {at} AND {visible}",
            columns.join(", "),
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let mut can = Vec::new();
        for (nth, one) in operations.iter().enumerate() {
            can.extend(one.stands(self, row, &format!("{nth} "), false)?);
        }
        Ok(Some(Opened {
            record: T::read(row)?,
            can,
            history: T::history().is_some() && row.try_get("sees history")?,
            by: None,
        }))
    }

    /// Opens one to do this to it, with how that stands: 404 as [`Reader::find`], 403 where it is not for him. What is in the way is all
    /// told, as where he does it.
    pub(crate) async fn about_to<T: Resource>(
        &self,
        id: Id<T>,
        operation: &Operation<T>,
    ) -> Result<(T, Can)> {
        self.known::<T>()?;
        self.watch(id);
        let mut params = Params::default();
        let at = params.add(id);
        let mut columns = vec![crate::field::select::<T>(self, &mut params, false, false)];
        let visible = self.rule(&T::visible(), &mut params);
        let says = |turn: Option<&StandsFor>, rule: &Rule<T>, params: &mut Params| {
            self.rule_in(turn, rule, params)
        };
        columns.extend(operation.columns(self, "", says, &mut params));
        let sql = format!(
            "SELECT {} FROM {} WHERE id = {at} AND {visible}",
            columns.join(", "),
            T::TABLE
        );
        let rows = self
            .rows_of(&sql, &params.refs().collect::<Vec<_>>())
            .await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        let can = operation.stands(self, row, "", true)?;
        let can = can.ok_or_else(|| self.lacking(&operation.who))?;
        Ok((T::read(row)?, can))
    }
}
