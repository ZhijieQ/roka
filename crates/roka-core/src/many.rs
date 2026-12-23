//! Several values of one column given to a statement as one array, however many they are: the statement stays the same.

use roka_database::Param;
use tokio_postgres::types::{Kind, ToSql};

use crate::record::{BytesMut, IsNull, SqlError, Type};

/// From so many on, one statement with arrays takes less time than one for each, sent together: a third of it for a hundred. For
/// one or two it takes more.
pub(crate) const MANY: usize = 5;

/// The values of one column, for `unnest($1::text[])`. They are written as values of the column are; one that is itself an array
/// cannot be among them.
pub(crate) struct Many(pub Vec<Param>);

impl std::fmt::Debug for Many {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} values", self.0.len())
    }
}

impl ToSql for Many {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        let Kind::Array(member) = ty.kind() else {
            return Err(format!("{ty} is no array").into());
        };
        let length = |n: usize| i32::try_from(n).map_err(|_| "too much for one array");
        let put = |out: &mut BytesMut, n: i32| out.extend_from_slice(&n.to_be_bytes());
        // One dimension; some of them may be empty; of which type; so many, counted from 1.
        put(out, i32::from(!self.0.is_empty()));
        put(out, 1);
        out.extend_from_slice(&member.oid().to_be_bytes());
        if self.0.is_empty() {
            return Ok(IsNull::No);
        }
        put(out, length(self.0.len())?);
        put(out, 1);
        let mut one = BytesMut::new();
        for value in &self.0 {
            one.clear();
            match value.to_sql_checked(member, &mut one)? {
                IsNull::Yes => put(out, -1),
                IsNull::No => {
                    put(out, length(one.len())?);
                    out.extend_from_slice(&one);
                }
            }
        }
        Ok(IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        matches!(ty.kind(), Kind::Array(_))
    }

    tokio_postgres::types::to_sql_checked!();
}
