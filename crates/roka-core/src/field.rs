//! Fields that not everybody sees whole: hidden from some, covered for some, or kept sealed in the database. Said once for each kind
//! of record; opening one, listing many and changing one go by it.

use crate::{
    Column, Field, Kept, Params, Reader, Refusal, Resource, Result, Rule, Schema, Single,
    record::{BytesMut, IsNull, SqlError, Type},
};
use serde::{Serialize, Serializer};
use serde_json::{Value as Json, json};
use tokio_postgres::types::{FromSql, ToSql};

/// What not everybody sees of a field.
pub struct FieldRule<T> {
    pub(crate) name: &'static str,
    pub(crate) how: How,
    pub(crate) who: Rule<T>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    /// Who the rule does not let sees nothing there, as if it had nothing.
    Hidden,
    /// Who the rule does not let sees the first letter and dots.
    Covered,
}

impl<T> FieldRule<T> {
    pub fn name(&self) -> &'static str {
        self.name
    }
    pub(crate) fn hides(&self) -> bool {
        self.how == How::Hidden
    }
}

/// Only those the rule lets see the field; for all others it is empty, and so it is where a list is narrowed, ordered or viewed by it. It
/// has to be one that may be empty, for in what they are given it is; the column of the database may be `NOT NULL` all the same.
pub fn hidden<T, V>(column: Column<T, Option<V>>, unless: Rule<T>) -> FieldRule<T> {
    FieldRule {
        name: column.name,
        how: How::Hidden,
        who: unless,
    }
}

/// Only those the rule lets see the whole of a text; all others its first letter and dots.
pub fn covered<T>(column: Column<T, String>, unless: Rule<T>) -> FieldRule<T> {
    FieldRule {
        name: column.name,
        how: How::Covered,
        who: unless,
    }
}

/// The columns of a record as the caller may see them, and for each field with a rule whether he sees it whole.
pub(crate) fn select<T: Resource>(
    db: &Reader,
    params: &mut Params,
    may: bool,
    whole: bool,
) -> String {
    // Read whole (locked unchecked, to move as what follows from what he does): no rule of a field narrows it.
    let rules = if whole { Vec::new() } else { T::fields_seen() };
    let mut columns = T::columns().iter();
    let mut all = Vec::new();
    let mut lets = Vec::new();
    for (field, count) in T::fields() {
        let rule = rules.iter().find(|r| r.name == *field);
        for _ in 0..*count {
            let Some(column) = columns.next() else { break };
            all.push(match rule {
                None => column.clone(),
                Some(rule) => {
                    let says = db.rule(&rule.who, params);
                    match rule.how {
                        How::Hidden => format!("CASE WHEN {says} THEN {column} END AS {column}"),
                        How::Covered => format!("CASE WHEN {says} THEN {column} ELSE roka.cover({column}) END AS {column}"),
                    }
                }
            });
        }
        if let (Some(rule), true) = (rule, may) {
            let says = db.rule(&rule.who, params);
            lets.push(format!("({says}) IS TRUE AS \"may {field}\""));
        }
    }
    all.extend(lets);
    all.join(", ")
}

/// Who asks for something found or searched by a field he may not see whole would learn what is in it.
pub(crate) fn not_by_ruled<T: Resource>(
    names: impl IntoIterator<Item = &'static str>,
) -> Result<()> {
    not_by::<T>(names, |_| true)
}
/// The same of one that is covered: what he is given of it is neither what is there nor nothing. Of a hidden one a list goes by what he sees
/// ([`sees`]).
pub(crate) fn not_by_covered<T: Resource>(
    names: impl IntoIterator<Item = &'static str>,
) -> Result<()> {
    not_by::<T>(names, |how| how == How::Covered)
}
fn not_by<T: Resource>(
    names: impl IntoIterator<Item = &'static str>,
    which: fn(How) -> bool,
) -> Result<()> {
    let rules = T::fields_seen();
    for name in names {
        if rules.iter().any(|r| r.name == name && which(r.how)) {
            return Err(anyhow::anyhow!(
                "{}: {name} is not seen whole by everybody, and so is nothing to list by",
                T::NAME
            )
            .into());
        }
    }
    Ok(())
}

/// The condition that he who asks sees this field of a record; none where he sees it of every one, so that an index serves him as it would
/// without the rule.
pub(crate) fn sees<T: Resource>(db: &Reader, name: &str, params: &mut Params) -> Option<String> {
    let mut rules = T::fields_seen().into_iter();
    let rule = rules.find(|rule| rule.name == name)?;
    let says = db.aside(&rule.who, params);
    (says != crate::rule::YES).then(|| format!("({says})"))
}

/// Something kept sealed in the database: whoever reads the table, or a copy of it, does not read it. Sent outside covered; who may
/// see it whole asks for it ([`Reader::reveal`]), and that is in the audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed(Vec<u8>);

impl Sealed {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for Sealed {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str("••••")
    }
}
impl Schema for Sealed {
    fn schema() -> Json {
        json!({"type": "string", "description": "Covered: who may see it whole asks for it by itself."})
    }
}
impl ToSql for Sealed {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> std::result::Result<IsNull, SqlError> {
        self.0.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <Vec<u8> as ToSql>::accepts(ty)
    }
    fn to_sql_checked(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, SqlError> {
        self.0.to_sql_checked(ty, out)
    }
}
impl<'a> FromSql<'a> for Sealed {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> std::result::Result<Self, SqlError> {
        Vec::<u8>::from_sql(ty, raw).map(Self)
    }
    fn accepts(ty: &Type) -> bool {
        <Vec<u8> as FromSql>::accepts(ty)
    }
}
impl Single for Sealed {}

/// Kept sealed as [`Sealed`] is, and found by all of what was sealed: beside its column is one with a mark that is the same for the
/// same (`passport` and `passport_mark`), and with a unique constraint on that no two records have the same. Whoever reads the
/// table sees which are alike and not what they are; blanks and capitals make no other. For what people are known by, a number of a
/// passport or an account at a bank: of what is one of few (a year of birth) the mark gives away what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked {
    sealed: Sealed,
    mark: Vec<u8>,
}

impl Serialize for Marked {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.sealed.serialize(s)
    }
}
impl Schema for Marked {
    fn schema() -> Json {
        Sealed::schema()
    }
}
impl Field for Option<Marked> {
    const SUFFIXES: &'static [&'static str] = &["", roka_guard::MARK];
    const OPTIONAL: bool = true;

    fn kept(field: &'static str, into: &mut Vec<Kept>) {
        into.push(Kept::of::<Sealed>(field, "", true));
        into.push(Kept::of::<Vec<u8>>(field, roka_guard::MARK, true));
    }
    fn read(
        row: &tokio_postgres::Row,
        name: &str,
        at: &mut usize,
    ) -> std::result::Result<Self, tokio_postgres::Error> {
        let sealed = Option::<Sealed>::read(row, name, at)?;
        let mark = Option::<Vec<u8>>::read(row, &format!("{name}{}", roka_guard::MARK), at)?;
        let both = sealed.zip(mark);
        Ok(both.map(|(sealed, mark)| Marked { sealed, mark }))
    }
    fn write(&self, into: &mut Vec<roka_database::Param>) {
        into.push(Box::new(self.as_ref().map(|it| it.sealed.clone())));
        into.push(Box::new(self.as_ref().map(|it| it.mark.clone())));
    }
}

/// What a field can be that is kept sealed: [`Sealed`], or [`Marked`].
pub trait Seals: Sized {
    /// It is found by all of what was sealed.
    const FOUND: bool;
    fn made(sealed: Sealed, mark: Vec<u8>) -> Self;
}
impl Seals for Sealed {
    const FOUND: bool = false;
    fn made(sealed: Sealed, _: Vec<u8>) -> Self {
        sealed
    }
}
impl Seals for Marked {
    const FOUND: bool = true;
    fn made(sealed: Sealed, mark: Vec<u8>) -> Self {
        Self { sealed, mark }
    }
}

/// The place of a sealed column, for the keys; whether it is found by a mark.
pub fn sealed_place(table: &'static str, column: &'static str, marked: bool) -> roka_guard::Place {
    roka_guard::Place {
        purpose: roka_guard::Purpose::Field,
        table,
        id: "id",
        column,
        marked,
    }
}

impl crate::Tx {
    /// Seals what is to be kept in a sealed field of one record: in another record, or another field, it does not open.
    pub fn seal<T: Resource, S: Seals>(
        &self,
        column: Column<T, Option<S>>,
        id: crate::Id<T>,
        plain: &str,
    ) -> Result<S> {
        let place = sealed_place(T::TABLE, column.name, S::FOUND);
        let keys = &self.context().keys;
        let sealed = keys.seal(&place, id.uuid(), plain.as_bytes())?;
        let mark = if S::FOUND {
            keys.mark(&place, plain)
        } else {
            Vec::new()
        };
        Ok(S::made(Sealed(sealed), mark))
    }
}

impl Reader {
    /// The whole of a sealed field, for who the rule lets: refused otherwise. That he saw it is in the audit.
    pub async fn reveal<T: Resource, S: Seals>(
        &self,
        column: Column<T, Option<S>>,
        id: crate::Id<T>,
        who: Rule<T>,
    ) -> Result<Option<String>> {
        self.known::<T>()?;
        let mut params = Params::default();
        let at = params.add(id);
        let lets = self.rule(&who, &mut params);
        let visible = self.rule(&T::visible(), &mut params);
        let sql = format!(
            "SELECT {}, ({lets}) IS TRUE FROM {} WHERE id = {at} AND {visible}",
            column.name,
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_about(T::TABLE, &[id.uuid()], &sql, &with).await?;
        let row = rows.first();
        let row = row.ok_or_else(|| Refusal::unseen(T::NAME, [id.uuid()]))?;
        if !row.try_get::<_, bool>(1)? {
            return Err(Refusal::not_allowed("not_yours", "").into());
        }
        let Some(sealed) = row.try_get::<_, Option<Sealed>>(0)? else {
            return Ok(None);
        };
        let place = sealed_place(T::TABLE, column.name, S::FOUND);
        let plain = self
            .context()
            .keys
            .open(&place, id.uuid(), sealed.bytes())?;
        let mut event = crate::Event::new("reveal", crate::Outcome::Done);
        event.record = Some((T::NAME, id.uuid()));
        event.detail = Some(json!({"field": column.name}));
        // That he saw it is written down first: where it cannot be, he does not see it.
        self.context().recorded(self.caller(), event).await?;
        Ok(Some(String::from_utf8_lossy(&plain).into_owned()))
    }

    /// The record that has this in a sealed field, all of it as it was sealed; none where no such record is his to see, or where
    /// the rule, which is the one he may see the whole of the field by, does not let him: whoever may ask can try one after the
    /// other. That he asked is in the audit, and what he found; not what he asked for.
    pub async fn find_sealed<T: Resource>(
        &self,
        column: Column<T, Option<Marked>>,
        plain: &str,
        who: Rule<T>,
    ) -> Result<Option<T>> {
        self.known::<T>()?;
        let place = sealed_place(T::TABLE, column.name, true);
        let mut params = Params::default();
        // Sealed by an older key until all are sealed anew: it is there by any.
        let marks = params.add(self.context().keys.marks(&place, plain));
        let lets = self.rule(&who, &mut params);
        let visible = self.rule(&T::visible(), &mut params);
        let columns = select::<T>(self, &mut params, false, false);
        let sql = format!(
            "SELECT {columns} FROM {} WHERE {}{} = ANY ({marks}) AND {visible} AND {lets} LIMIT 1",
            T::TABLE,
            column.name,
            roka_guard::MARK,
        );
        let with: Vec<_> = params.refs().collect();
        let found = self.maybe_of::<T>(&sql, &with).await?;
        let mut event = crate::Event::new("find_sealed", crate::Outcome::Done);
        event.record = found.as_ref().and_then(T::id).map(|id| (T::NAME, id));
        event.detail = Some(json!({"field": column.name, "of": T::NAME}));
        self.context().recorded(self.caller(), event).await?;
        Ok(found)
    }
}
