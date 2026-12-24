//! What can be done with a record, said once for its kind: who may, and what has to hold for it to be done. The same rule refuses
//! whoever does it all the same ([`crate::Tx::lock`]) and tells a page beforehand what it may offer ([`crate::Reader::open`]).

use serde::Serialize;
use serde_json::{Value as Json, json};
use tokio_postgres::Row;

use crate::{
    Caller, Id, Params, Reader, Refusal, Resource, Result, Rule, Schema, StandsFor, rule::NO,
};

/// Something that has to hold for it to be done.
pub(crate) struct When<T> {
    pub(crate) holds: Rule<T>,
    /// What it is refused with.
    pub(crate) code: &'static str,
    /// Whoever may do it is told beforehand that it does not hold.
    told: bool,
}

/// Something that can be done with a record of `T`.
pub struct Operation<T> {
    pub(crate) name: &'static str,
    pub(crate) who: Rule<T>,
    pub(crate) when: Vec<When<T>>,
    pub(crate) only: Vec<(&'static str, Rule<T>)>,
    pub(crate) given: Vec<&'static str>,
}

impl<T> Operation<T> {
    /// `Operation::new("cancel", owned())`. The name is the last part of its address (`POST /api/orders/{id}/cancel`); `change` for
    /// a PUT of the record, `remove` for a DELETE.
    pub fn new(name: &'static str, who: Rule<T>) -> Self {
        Self {
            name,
            who,
            when: Vec::new(),
            only: Vec::new(),
            given: Vec::new(),
        }
    }
    /// It is there to be done only where this holds, which is mostly the state it is done in: `.when(Order::status.is(Placed),
    /// "order_not_open")`. Elsewhere a page does not hear of it, and whoever does it all the same is refused with the code. The first
    /// that does not hold is told. What hangs on other tables, which others may change meanwhile, is asked again once the record is
    /// locked.
    #[must_use]
    pub fn when(self, holds: Rule<T>, code: &'static str) -> Self {
        self.and(holds, code, false)
    }
    /// As [`Operation::when`], but a page shows it where this does not hold, as something that cannot be done yet, and says why: what
    /// whoever may do it would look for, and can do something about.
    #[must_use]
    pub fn needs(self, holds: Rule<T>, code: &'static str) -> Self {
        self.and(holds, code, true)
    }
    fn and(mut self, holds: Rule<T>, code: &'static str, told: bool) -> Self {
        self.when.push(When { holds, code, told });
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
        let when = self.when.iter().map(|one| &one.holds);
        all.extend(when.map(|rule| format!("({})", says(rule))));
        Some(all.join(" AND "))
    }
    /// What is told of it by the columns of [`Reader::open`]; none where it is not for him, or not there to be done.
    fn as_told(&self, row: &Row, at: &str) -> Result<Option<Can>> {
        let is = |name: String| row.try_get::<_, bool>(name.as_str());
        if !is(format!("may {at}"))? {
            return Ok(None);
        }
        let mut fails = Vec::new();
        for (nth, when) in self.when.iter().enumerate() {
            if !is(format!("when {at} {nth}"))? {
                fails.push(when);
            }
        }
        if fails.iter().any(|when| !when.told) {
            return Ok(None);
        }
        let mut without = Vec::new();
        for (field, _) in &self.only {
            if !is(format!("only {at} {field}"))? {
                without.push(*field);
            }
        }
        Ok(Some(Can {
            name: self.name,
            code: fails.first().map(|when| when.code),
            without,
        }))
    }
    /// By which columns those few are found that he can do it with: its own, and those of other tables.
    pub(crate) fn found_by(&self) -> Vec<(&'static str, &'static str)>
    where
        T: Resource,
    {
        let when = self.when.iter().map(|one| &one.holds);
        let all = std::iter::once(&self.who).chain(when);
        all.flat_map(|rule| {
            let own = rule.reads().iter().map(|column| (T::TABLE, *column));
            own.chain(rule.found().iter().copied()).collect::<Vec<_>>()
        })
        .collect()
    }
    /// Its name, and what it is refused with where that does not hold.
    pub(crate) fn codes(&self) -> (&'static str, Vec<&'static str>) {
        (self.name, self.when.iter().map(|one| one.code).collect())
    }
    /// What is wrong with how its rules were made.
    fn broken(&self) -> Option<&str> {
        let when = self.when.iter().map(|one| &one.holds);
        let only = self.only.iter().map(|(_, rule)| rule);
        let mut all = std::iter::once(&self.who).chain(when).chain(only);
        all.find_map(Rule::broken)
    }
}

/// A rule by itself says who may, and nothing of when.
impl<T> From<Rule<T>> for Operation<T> {
    fn from(who: Rule<T>) -> Self {
        Self::new("", who)
    }
}

/// Something the caller may do with a record: now, or once it has what it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Can {
    pub name: &'static str,
    /// What it needs first ([`Operation::needs`]); none: he can.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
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
                    "without": {"type": "array", "items": {"type": "string"}, "description": "The fields of what is sent for it that are not for him; left out where there are none."}
                }}}),
            );
            fields.insert(
                "history".to_owned(),
                json!({"type": "boolean", "description": "The caller may see what was done to it (GET /api/history); left out where he may not."}),
            );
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
        return Some(said.to_owned());
    }
    if let Some(said) = nowhere_held::<T>(&all) {
        return Some(said);
    }
    let told = !all.is_empty() || T::history().is_some();
    let mut fields = T::fields().iter().map(|(name, _)| *name);
    if let Some(name) = fields.find(|name| told && ["can", "history"].contains(name)) {
        return Some(format!(
            "{} has a field called {name}: a page is told by that name what may be done with one, or that its history may be seen",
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
        for (nth, one) in operations.iter().enumerate() {
            for (by, turn) in one.turns(self.caller()).enumerate() {
                let mut says = |rule: &Rule<T>| self.aside_in(turn, rule, &mut params);
                columns.push(format!(
                    "({}) IS TRUE AS \"may {nth} {by}\"",
                    says(&one.who)
                ));
                for (at, when) in one.when.iter().enumerate() {
                    columns.push(format!(
                        "({}) IS TRUE AS \"when {nth} {by} {at}\"",
                        says(&when.holds)
                    ));
                }
                for (field, who) in &one.only {
                    columns.push(format!(
                        "({}) IS TRUE AS \"only {nth} {by} {field}\"",
                        says(who)
                    ));
                }
            }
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
            let mut first: Option<Can> = None;
            for by in 0..one.turns(self.caller()).count() {
                // What he can do now by one right counts before what another lets him do later.
                if let Some(this) = one.as_told(row, &format!("{nth} {by}"))?
                    && (first.is_none() || this.code.is_none())
                {
                    let now = this.code.is_none();
                    first = Some(this);
                    if now {
                        break;
                    }
                }
            }
            can.extend(first);
        }
        Ok(Some(Opened {
            record: T::read(row)?,
            can,
            history: T::history().is_some() && row.try_get("sees history")?,
        }))
    }
}
