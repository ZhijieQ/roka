//! A number with decimals that is exactly what was written: a quantity by weight, a rate, a share.

use rust_decimal::{Decimal as Inner, RoundingStrategy};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type, private::BytesMut};

/// A decimal of at most 28 digits, kept in a `numeric` column and sent as text (`"12.50"`): a number of JSON is a binary fraction
/// to many who read it. With the zeros it was written with; 1.2 and 1.20 are equal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal(Inner);

/// Not a decimal such as -12.50, or one of more than 28 digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a decimal such as 12.50, of at most 28 digits")]
pub struct NoDecimal;

impl Decimal {
    pub const ZERO: Self = Self(Inner::ZERO);

    /// None where the sum has more digits than are kept.
    pub fn add(&self, other: &Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }
    pub fn sub(&self, other: &Self) -> Option<Self> {
        self.0.checked_sub(other.0).map(Self)
    }
    /// The product to as many decimals; every use of it says how many are kept.
    pub fn times(&self, other: &Self, places: u32) -> Option<Self> {
        Some(Self(self.0.checked_mul(other.0)?).rounded(places))
    }
    /// The quotient to as many decimals; none over zero.
    pub fn over(&self, other: &Self, places: u32) -> Option<Self> {
        Some(Self(self.0.checked_div(other.0)?).rounded(places))
    }
    /// To as many decimals, the half away from zero, as [`crate::Money`] is.
    #[must_use]
    pub fn rounded(&self, places: u32) -> Self {
        let how = RoundingStrategy::MidpointAwayFromZero;
        Self(self.0.round_dp_with_strategy(places, how))
    }
    /// Whether there is nothing behind the point but zeros.
    pub fn is_whole(&self) -> bool {
        self.0.is_integer()
    }
    /// Its digits and how many of them are behind the point: 12.50 is (1250, 2).
    pub(crate) fn parts(&self) -> (i128, u32) {
        (self.0.mantissa(), self.0.scale())
    }
    /// None where that is more than is kept.
    pub(crate) fn of_parts(digits: i128, places: u32) -> Option<Self> {
        Inner::try_from_i128_with_scale(digits, places)
            .ok()
            .map(Self)
    }
    /// How many decimals it is written with.
    pub fn places(&self) -> u32 {
        self.0.scale()
    }
}

impl From<i64> for Decimal {
    fn from(n: i64) -> Self {
        Self(n.into())
    }
}
impl std::str::FromStr for Decimal {
    type Err = NoDecimal;
    fn from_str(written: &str) -> Result<Self, NoDecimal> {
        let digits = written.strip_prefix('-').unwrap_or(written);
        let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !plain(whole) || !plain(part) {
            return Err(NoDecimal);
        }
        Inner::from_str_exact(written)
            .map(Self)
            .map_err(|_| NoDecimal)
    }
}
impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for Decimal {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let written = std::borrow::Cow::<'de, str>::deserialize(d)?;
        written.parse().map_err(D::Error::custom)
    }
}

type SqlError = Box<dyn std::error::Error + Sync + Send>;

impl ToSql for Decimal {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, SqlError> {
        self.0.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        <Inner as ToSql>::accepts(ty)
    }
    tokio_postgres::types::to_sql_checked!();
}
impl<'a> FromSql<'a> for Decimal {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, SqlError> {
        Inner::from_sql(ty, raw).map(Self)
    }
    fn accepts(ty: &Type) -> bool {
        <Inner as FromSql>::accepts(ty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(written: &str) -> Decimal {
        written.parse().unwrap()
    }

    #[test]
    fn it_is_what_was_written() {
        for written in ["12.50", "-0.001", "0", "1234567890123456789012345678"] {
            assert_eq!(of(written).to_string(), written);
            let json = serde_json::to_string(&of(written)).unwrap();
            assert_eq!(json, format!("\"{written}\""));
            assert_eq!(serde_json::from_str::<Decimal>(&json).unwrap(), of(written));
        }
        assert_eq!(of("1.2"), of("1.20"));
        // More digits than are kept are refused, not rounded.
        for wrong in [
            "",
            "1,5",
            ".5",
            "1.",
            "+1",
            "1e3",
            "1_000",
            "NaN",
            "0.12345678901234567890123456789",
        ] {
            assert_eq!(wrong.parse::<Decimal>(), Err(NoDecimal), "{wrong}");
        }
        assert!(serde_json::from_str::<Decimal>("0.1").is_err());
    }

    #[test]
    fn it_is_reckoned_with_exactly() {
        assert_eq!(of("0.1").add(&of("0.2")), Some(of("0.3")));
        assert_eq!(of("0.1").sub(&of("0.3")), Some(of("-0.2")));
        assert_eq!(of("2.5").times(&of("0.333"), 2), Some(of("0.83")));
        assert_eq!(of("-0.125").times(&of("1"), 2), Some(of("-0.13")));
        assert_eq!(of("1").over(&of("3"), 4), Some(of("0.3333")));
        assert_eq!(of("1").over(&Decimal::ZERO, 4), None);
    }
}
