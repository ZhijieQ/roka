//! Fields that not everybody sees whole: hidden from some, covered for some, or kept sealed in the database. Said once for each kind
//! of record; opening one, listing many and changing one go by it.

use crate::{
    Column, Params, Reader, Refusal, Resource, Result, Rule, Schema, Single,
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
}

/// Only those the rule lets see the field; for all others it is empty. It has to be one that may be empty.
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
    // Locked to be changed, it is read as the version it will be; what it was is beside it, for whoever asks for that one.
    let version = T::version().map(|c| c.name).filter(|_| may);
    if let Some(version) = version {
        lets.push(format!("{version} AS \"roka version\""));
    }
    for (field, count) in T::fields() {
        let rule = rules.iter().find(|r| r.name == *field);
        for _ in 0..*count {
            let Some(column) = columns.next() else { break };
            all.push(match rule {
                None if Some(column.as_str()) == version => format!("{column} + 1 AS {column}"),
                None => column.clone(),
                Some(rule) => {
                    let says = db.rule(&rule.who, "", params);
                    match rule.how {
                        How::Hidden => format!("CASE WHEN {says} THEN {column} END AS {column}"),
                        How::Covered => format!("CASE WHEN {says} THEN {column} ELSE roka.cover({column}) END AS {column}"),
                    }
                }
            });
        }
        if let (Some(rule), true) = (rule, may) {
            let says = db.rule(&rule.who, "", params);
            lets.push(format!("({says}) IS TRUE AS \"may {field}\""));
        }
    }
    all.extend(lets);
    all.join(", ")
}

/// Who asks for a list narrowed, ordered or searched by a field he may not see whole would learn what is in it.
pub(crate) fn not_by_ruled<T: Resource>(
    names: impl IntoIterator<Item = &'static str>,
) -> Result<()> {
    let rules = T::fields_seen();
    for name in names {
        if rules.iter().any(|r| r.name == name) {
            return Err(anyhow::anyhow!(
                "{}: {name} is not seen whole by everybody, and so is nothing to list by",
                T::NAME
            )
            .into());
        }
    }
    Ok(())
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

/// The place of a sealed column, for the keys.
pub fn sealed_place(table: &'static str, column: &'static str) -> roka_guard::Place {
    roka_guard::Place {
        purpose: roka_guard::Purpose::Field,
        table,
        id: "id",
        column,
        find: false,
    }
}

impl crate::Tx {
    /// Seals what is to be kept in a sealed field of one record: in another record, or another field, it does not open.
    pub fn seal<T: Resource>(
        &self,
        column: Column<T, Option<Sealed>>,
        id: crate::Id<T>,
        plain: &str,
    ) -> Result<Sealed> {
        let place = sealed_place(T::TABLE, column.name);
        Ok(Sealed(self.context().keys.seal(
            &place,
            id.uuid(),
            plain.as_bytes(),
        )?))
    }
}

impl Reader {
    /// The whole of a sealed field, for who the rule lets: refused otherwise. That he saw it is in the audit.
    pub async fn reveal<T: Resource>(
        &self,
        column: Column<T, Option<Sealed>>,
        id: crate::Id<T>,
        who: Rule<T>,
    ) -> Result<Option<String>> {
        self.known::<T>()?;
        let mut params = Params::default();
        let at = params.add(id);
        let lets = self.rule(&who, "", &mut params);
        let visible = self.rule(&T::visible(), "", &mut params);
        let sql = format!(
            "SELECT {}, ({lets}) IS TRUE FROM {} WHERE id = {at} AND {visible}",
            column.name,
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_of(&sql, &with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        if !row.try_get::<_, bool>(1)? {
            return Err(Refusal::not_allowed("not_yours", "").into());
        }
        let Some(sealed) = row.try_get::<_, Option<Sealed>>(0)? else {
            return Ok(None);
        };
        let place = sealed_place(T::TABLE, column.name);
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
}
