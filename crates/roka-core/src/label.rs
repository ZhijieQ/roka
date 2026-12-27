//! What a record is called where another names it. A field that holds the id of another says so by its type, [`Ref`], and is answered
//! with what that one is called ([`Resource::label`]): `{"id": "…", "label": "North"}`. All that one answer names is asked for at
//! once, whatever kinds it is of; what he does not see is `null`, as if nothing were named there.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    fmt,
    hash::{Hash, Hasher},
    io,
    rc::Rc,
};

use serde::{Serialize, Serializer};
use serde_json::{Value as Json, json};
use tokio_postgres::types::{FromSql, ToSql};
use uuid::Uuid;

use crate::{
    Column, Id, Kind, Params, Points, Reader, Resource, Result, Schema, Single, Topic,
    field::How,
    record::{BytesMut, IsNull, SqlError, Type},
};

/// The id of a `T`, answered with what that one is called: `{"id": "…", "label": "North"}`, and `null` to whom does not see it.
/// Kept, compared and told in the audit as [`Id`] is. What is sent in has the id alone: an [`Id`].
pub struct Ref<T> {
    pub id: Id<T>,
}

impl<T> Clone for Ref<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Ref<T> {}
impl<T> PartialEq for Ref<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl<T> Eq for Ref<T> {}
impl<T> Hash for Ref<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}
impl<T> fmt::Debug for Ref<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.id.fmt(f)
    }
}
impl<T> From<Id<T>> for Ref<T> {
    fn from(id: Id<T>) -> Self {
        Self { id }
    }
}
impl<T> From<Id<T>> for Option<Ref<T>> {
    fn from(id: Id<T>) -> Self {
        Some(id.into())
    }
}
impl<T> From<Ref<T>> for Id<T> {
    fn from(it: Ref<T>) -> Self {
        it.id
    }
}
impl<T> From<Ref<T>> for Option<Uuid> {
    fn from(it: Ref<T>) -> Self {
        Some(it.id.uuid())
    }
}
impl<O: Resource> Points for Ref<O> {
    type To = O;
}
impl<O: Resource> Points for Option<Ref<O>> {
    type To = O;
}

impl<T: 'static> Schema for Ref<T> {
    fn schema() -> Json {
        let of = std::any::type_name::<T>();
        let name = of.rsplit("::").next().unwrap_or(of);
        json!({"anyOf": [{
            "type": "object", "title": format!("{name}Ref"), "required": ["id"], (roka_schema::LABEL_OF): of, (roka_schema::IN): of,
            "description": "Another record, by its id and what it is called. null where the caller does not see it, as where nothing is named.",
            "properties": {
                "id": Id::<T>::schema(),
                "label": {"anyOf": [{"type": "string"}, {"type": "null"}], "description": "null where it has nothing it is called by that he sees."}
            }
        }, {"type": "null"}]})
    }
}
impl<T> ToSql for Ref<T> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.id.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <Uuid as ToSql>::accepts(ty)
    }
    fn to_sql_checked(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.id.to_sql_checked(ty, out)
    }
}
impl<'a, T> FromSql<'a> for Ref<T> {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, SqlError> {
        Id::from_sql(ty, raw).map(Self::from)
    }
    fn accepts(ty: &Type) -> bool {
        <Uuid as FromSql>::accepts(ty)
    }
}
impl<T: 'static> Single for Ref<T> {
    const REF: bool = true;
    fn parse(raw: &str) -> Option<Self> {
        <Id<T> as Single>::parse(raw).map(Self::from)
    }
    fn uuid(&self) -> Option<Uuid> {
        Some(self.id.uuid())
    }
    fn points_to() -> Option<&'static str> {
        <Id<T> as Single>::points_to()
    }
}

/// What a record is called where another names it: a field of it, or two put together, with a blank between them.
/// `Product::name.into()`, `Label::of(Person::number).and(Person::name)`.
pub struct Label<T> {
    fields: Vec<&'static str>,
    of: std::marker::PhantomData<fn() -> T>,
}

impl<T> Label<T> {
    pub fn of<V: Single>(field: Column<T, V>) -> Self {
        Self {
            fields: vec![field.name],
            of: std::marker::PhantomData,
        }
    }
    /// With this behind it, where there is one.
    #[must_use]
    pub fn and<V: Single>(mut self, field: Column<T, V>) -> Self {
        self.fields.push(field.name);
        self
    }
}
impl<T, V: Single> From<Column<T, V>> for Label<T> {
    fn from(field: Column<T, V>) -> Self {
        Self::of(field)
    }
}

/// What is wrong with what a kind is called by, if anything: the program does not start with it.
pub(crate) fn wrong<T: Resource>() -> Option<String> {
    let label = T::label()?;
    let sealed = |field: &&&str| T::SEALED.iter().any(|(name, _)| name == *field);
    let sealed = label.fields.iter().find(sealed)?;
    Some(format!(
        "{} is called by its {sealed}, which is sealed: nobody could read it",
        T::NAME
    ))
}

/// That whoever asks sees the row of the kind that stands under this alias: by its own rule, or because it is himself, whose account
/// has this id. Asked aside: naming one is not what the route's permission is weighed over.
pub(crate) fn sees<T: Resource>(db: &Reader, alias: &str, params: &mut Params) -> String {
    let prefix = format!("{alias}.");
    let said = T::visible().said(db.here(), &prefix, params);
    match db.caller().account {
        Some(me) if said != crate::rule::YES => {
            format!("({said} OR {prefix}id = {})", params.add(me))
        }
        _ => said,
    }
}

/// That he sees what this column names.
pub(crate) fn seen_at<T: Resource>(db: &Reader, column: &str, params: &mut Params) -> String {
    let alias = format!("named_{}", T::NAME);
    format!(
        "EXISTS (SELECT FROM {} AS {alias} WHERE {alias}.id = {column} AND {})",
        T::TABLE,
        sees::<T>(db, &alias, params)
    )
}

/// What the rows of a kind that stand under an alias are called, as whoever asks sees it: a field he does not see whole is as it is where
/// he opens one.
pub(crate) struct Called {
    /// Each field of the label, as SQL.
    fields: Vec<String>,
    /// All of them are seen whole by everybody: they stand there as they are kept, and an index of them serves.
    whole: bool,
}

impl Called {
    pub(crate) fn by<T: Resource>(db: &Reader, alias: &str, params: &mut Params) -> Self {
        let rules = T::fields_seen();
        let fields = T::label().map(|label| label.fields).unwrap_or_default();
        let ruled = |field: &&str| rules.iter().any(|rule| rule.name() == *field);
        let whole = !fields.iter().any(ruled);
        let prefix = format!("{alias}.");
        let mut shown = |field: &str| {
            let column = format!("{prefix}{field}");
            let Some(rule) = rules.iter().find(|rule| rule.name() == field) else {
                return column;
            };
            let says = rule.who.said(db.here(), &prefix, params);
            match rule.how {
                How::Hidden => format!("CASE WHEN {says} THEN {column} END"),
                How::Covered => {
                    format!("CASE WHEN {says} THEN {column} ELSE roka.cover({column}) END")
                }
            }
        };
        Self {
            fields: fields.into_iter().map(&mut shown).collect(),
            whole,
        }
    }
    /// All of it in one, with blanks between; NULL where it is called nothing.
    pub(crate) fn label(&self) -> String {
        if self.fields.is_empty() {
            return "NULL::text".to_owned();
        }
        let each: Vec<_> = self
            .fields
            .iter()
            .map(|one| format!("({one})::text"))
            .collect();
        format!("nullif(concat_ws(' ', {}), '')", each.join(", "))
    }
    /// What stands behind ORDER BY for them, with a comma behind it.
    pub(crate) fn order(&self) -> String {
        self.fields.iter().map(|one| format!("{one}, ")).collect()
    }
    /// That it has all these words in it. Where a list of the kind is searched by the same fields, by its index.
    pub(crate) fn like(&self, words: &str, params: &mut Params) -> String {
        if self.fields.is_empty() {
            return crate::rule::NO.to_owned();
        }
        crate::listing::searched(&self.fields, self.whole, words, params)
    }
}

/// What those of these are called that he sees: `(id, label)`.
pub(crate) fn asked<T: Resource>(db: &Reader, ids: Vec<Uuid>, params: &mut Params) -> String {
    let alias = "named";
    let these = params.add(ids);
    let sees = sees::<T>(db, alias, params);
    let called = Called::by::<T>(db, alias, params);
    format!(
        "SELECT {alias}.id, {} FROM {} AS {alias} WHERE {alias}.id = ANY ({these}) AND {sees}",
        called.label(),
        T::TABLE
    )
}

/// What those of these are called, whoever asks: `(id, label)`. A field that not everybody sees whole is not told of anybody.
pub(crate) fn plainly<T: Resource>(ids: Vec<Uuid>, params: &mut Params) -> String {
    let rules = T::fields_seen();
    let fields = T::label().map(|label| label.fields).unwrap_or_default();
    let fields = fields
        .into_iter()
        .filter(|field| !rules.iter().any(|rule| rule.name() == *field))
        .map(|field| format!("{field}::text"))
        .chain(["NULL".to_owned()]);
    format!(
        "SELECT id, nullif(concat_ws(' ', {}), '') FROM {} WHERE id = ANY ({})",
        fields.collect::<Vec<_>>().join(", "),
        T::TABLE,
        params.add(ids)
    )
}

/// An answer as JSON, with where in it another record is named: `null` stands there until its label is asked for.
#[derive(Clone, Debug, Default)]
pub struct Written {
    pub json: Vec<u8>,
    pub refs: Vec<Named>,
}

/// A record that is named: the type it is, which it is, and where it stands.
#[derive(Clone, Copy, Debug)]
pub struct Named {
    of: &'static str,
    id: Uuid,
    at: usize,
}

/// What stands where a record is named, until it is known whether he sees it.
const NOTHING: &str = "null";

/// An answer that is being written: how far it is, and what was named in it.
struct Writing {
    at: Rc<Cell<usize>>,
    refs: Vec<Named>,
}
thread_local! {
    static WRITING: RefCell<Option<Writing>> = const { RefCell::new(None) };
}

/// Where it is written to: says how far it is.
struct Counted {
    json: Vec<u8>,
    at: Rc<Cell<usize>>,
}
impl io::Write for Counted {
    fn write(&mut self, some: &[u8]) -> io::Result<usize> {
        self.write_all(some)?;
        Ok(some.len())
    }
    fn write_all(&mut self, some: &[u8]) -> io::Result<()> {
        self.json.extend_from_slice(some);
        self.at.set(self.json.len());
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Written {
    /// Writes an answer. What it names has no label yet: [`Reader::labelled`].
    pub fn of(answer: &impl Serialize) -> Result<Self> {
        /// Puts back what was being written before, also where this panics.
        struct Before(Option<Writing>);
        impl Drop for Before {
            fn drop(&mut self) {
                let before = self.0.take();
                WRITING.with_borrow_mut(|writing| *writing = before);
            }
        }
        let at = Rc::new(Cell::new(0));
        let writing = Writing {
            at: at.clone(),
            refs: Vec::new(),
        };
        let before = Before(WRITING.with_borrow_mut(|now| now.replace(writing)));
        let mut out = Counted {
            json: Vec::with_capacity(128),
            at,
        };
        serde_json::to_writer(&mut out, answer)?;
        let refs = WRITING.with_borrow_mut(|now| now.take().map(|it| it.refs));
        drop(before);
        Ok(Self {
            json: out.json,
            refs: refs.unwrap_or_default(),
        })
    }
}

/// By itself it is written as its id is, so that what is kept of a record and what is told of its changes is the same whoever looks;
/// in an answer ([`Written::of`]) with what it is called.
impl<T: 'static> Serialize for Ref<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let at = WRITING.with_borrow(|now| now.as_ref().map(|it| it.at.clone()));
        let Some(so_far) = at else {
            return self.id.serialize(s);
        };
        let at = so_far.get();
        let done = s.serialize_unit()?;
        // One that is put into a value of its own first stands nowhere yet.
        if so_far.get() != at + NOTHING.len() {
            return Err(serde::ser::Error::custom(
                "a Ref is written into something else than the answer itself: its label cannot be put there",
            ));
        }
        WRITING.with_borrow_mut(|now| {
            if let Some(it) = now {
                it.refs.push(Named {
                    of: std::any::type_name::<T>(),
                    id: self.id.uuid(),
                    at,
                });
            }
        });
        Ok(done)
    }
}

/// What the records are called that an answer names: only those he sees are in it.
pub(crate) type Labels = HashMap<(&'static str, Uuid), Option<String>>;

/// One of them as it is answered.
pub(crate) fn shown(labels: &Labels, of: &'static str, id: Uuid) -> Json {
    match labels.get(&(of, id)) {
        Some(label) => json!({"id": id, "label": label}),
        None => Json::Null,
    }
}

/// What came of [`Reader::ask_labels`].
pub(crate) fn read_labels(
    types: Vec<&'static str>,
    got: Vec<roka_database::Got>,
) -> Result<Labels> {
    let mut labels = Labels::new();
    for (of, got) in types.into_iter().zip(got) {
        for row in got.rows() {
            labels.insert((of, row.try_get(0)?), row.try_get(1)?);
        }
    }
    Ok(labels)
}

impl Reader {
    /// The answer with what each record it names is called, all asked for in one trip; one that names none needs none.
    #[doc(hidden)]
    pub async fn labelled(&self, written: Written) -> Result<Vec<u8>> {
        let Written { json, refs } = written;
        if refs.is_empty() {
            return Ok(json);
        }
        let labels = self.labels(refs.iter().map(|one| (one.of, one.id))).await?;
        let mut out = Vec::with_capacity(json.len() + refs.len() * 64);
        let mut from = 0;
        for one in &refs {
            out.extend_from_slice(json.get(from..one.at).unwrap_or_default());
            serde_json::to_writer(&mut out, &shown(&labels, one.of, one.id))?;
            from = one.at + NOTHING.len();
        }
        out.extend_from_slice(json.get(from..).unwrap_or_default());
        Ok(out)
    }

    /// What these are called, each of the type the code calls it by; those he does not see are left out.
    pub(crate) async fn labels(
        &self,
        named: impl IntoIterator<Item = (&'static str, Uuid)>,
    ) -> Result<Labels> {
        let mut by_type: BTreeMap<&'static str, Vec<Uuid>> = BTreeMap::new();
        for (of, id) in named {
            by_type.entry(of).or_default().push(id);
        }
        let mut these = Vec::new();
        for (of, ids) in &by_type {
            these.push((self.kind_named(of)?.table, ids.as_slice()));
        }
        if these.is_empty() {
            return Ok(Labels::new());
        }
        let all = || {
            by_type
                .iter()
                .flat_map(|(of, ids)| ids.iter().map(|id| (*of, *id)))
        };
        let ask = || {
            let mut batch = roka_database::Batch::default();
            self.ask_labels(all(), &mut batch)?;
            Ok(batch)
        };
        let got = self.all_about(&these, ask).await?;
        read_labels(by_type.keys().copied().collect(), got)
    }

    /// What these are called now, each by its kind and id: none where it is gone, or is called nothing. For words that somebody is told
    /// (`Text::called`): whoever wrote them had him told of whom they speak, so it is not asked whether he sees that one.
    #[doc(hidden)]
    pub async fn called(
        &self,
        these: impl IntoIterator<Item = (String, Uuid)>,
    ) -> Result<HashMap<(String, Uuid), String>> {
        let mut by_kind: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        for (kind, id) in these {
            by_kind.entry(kind).or_default().push(id);
        }
        let mut all = HashMap::new();
        for (name, ids) in by_kind {
            let Some(kind) = self.context().kinds.get(&name) else {
                continue;
            };
            self.watch_table(kind.table);
            let mut params = Params::default();
            let sql = (kind.called)(ids.clone(), &mut params);
            let with: Vec<_> = params.refs().collect();
            for row in self.rows_about(kind.table, &ids, &sql, &with).await? {
                if let (id, Some(label)) = (row.try_get(0)?, row.try_get(1)?) {
                    all.insert((name.clone(), id), label);
                }
            }
        }
        Ok(all)
    }

    /// Adds what asks for them, one statement for each type; gives those types.
    pub(crate) fn ask_labels(
        &self,
        named: impl IntoIterator<Item = (&'static str, Uuid)>,
        batch: &mut roka_database::Batch,
    ) -> Result<Vec<&'static str>> {
        let mut by_type: BTreeMap<&'static str, Vec<Uuid>> = BTreeMap::new();
        for (of, id) in named {
            by_type.entry(of).or_default().push(id);
        }
        for (of, ids) in &mut by_type {
            ids.sort_unstable();
            ids.dedup();
            let kind = self.kind_named(of)?;
            match self.kind_told(kind.table) {
                // Of very many the kind is watched instead of each.
                Some(told) if ids.len() <= 100 => {
                    let each = ids.iter().map(|id| Topic::of(told, *id));
                    each.for_each(|one| self.watch(one));
                }
                _ => self.watch_table(kind.table),
            }
            let mut params = Params::default();
            let sql = (kind.labels)(self, ids.clone(), &mut params);
            batch.read(format!("labels {}", kind.name), sql, params.into_vec());
        }
        Ok(by_type.into_keys().collect())
    }

    pub(crate) fn kind_named(&self, type_name: &str) -> Result<Kind> {
        let kind = self.context().kinds.of_type(type_name);
        Ok(kind.ok_or_else(|| {
            anyhow::anyhow!(
                "a Ref to {type_name}, which is no resource of any module: Module::resource"
            )
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Shop;

    #[test]
    fn one_put_into_a_value_first_is_a_mistake_and_no_leak() {
        struct Apart(Ref<Shop>);
        impl Serialize for Apart {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let value = serde_json::to_value(self.0).map_err(serde::ser::Error::custom)?;
                value.serialize(s)
            }
        }
        let apart = Apart(Id::new(Uuid::from_u128(7)).into());
        assert!(Written::of(&apart).is_err());
    }
}
