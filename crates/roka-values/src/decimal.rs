//! A number with decimals that is exactly what was written: a quantity by weight, a rate, a share.

use rust_decimal::{Decimal as Inner, RoundingStrategy};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type, private::BytesMut};

/// A decimal of at most 28 digits, kept in a `numeric` column and sent as text (`"12.50"`): a number of JSON is a binary fraction
/// to many who read it. With the zeros it was written with; 1.2 and 1.20 are equal.
///
/// `a + b`, `a - b`, `-a`, `+=`, `-=` and `sum()` are exact. More than 28 digits panic, as an integer that grows too large does: the
/// request fails with a 500, and nothing of it is kept. A product and a quotient have to say how many decimals they keep, and so they are
/// [`Decimal::times`] and [`Decimal::over`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal(Inner);

impl std::ops::Add for Decimal {
    type Output = Self;
    #[expect(clippy::panic, reason = "a sum nobody can keep, as with integers")]
    fn add(self, other: Self) -> Self {
        self.plus(other)
            .unwrap_or_else(|| panic!("{self} + {other} has more than 28 digits"))
    }
}
impl std::ops::Neg for Decimal {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0)
    }
}
impl std::ops::Sub for Decimal {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        self + -other
    }
}
impl std::ops::AddAssign for Decimal {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}
impl std::ops::SubAssign for Decimal {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}
impl std::iter::Sum for Decimal {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::ZERO, std::ops::Add::add)
    }
}
impl<'a> std::iter::Sum<&'a Self> for Decimal {
    fn sum<I: Iterator<Item = &'a Self>>(all: I) -> Self {
        all.copied().sum()
    }
}

/// Not a decimal such as -12.50, or one of more than 28 digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a decimal such as 12.50, of at most 28 digits")]
pub struct NoDecimal;

impl Decimal {
    pub const ZERO: Self = Self(Inner::ZERO);

    /// None where the sum has more digits than are kept.
    pub(crate) fn plus(self, other: Self) -> Option<Self> {
        // One that does not fit with all its decimals comes back with fewer.
        let places = self.places().max(other.places());
        let sum = self.0.checked_add(other.0)?;
        (sum.scale() >= places).then_some(Self(sum))
    }
    /// The product to as many decimals, the half away from zero; every use of it says how many are kept. None where it has more digits
    /// than are kept.
    pub fn times(self, other: Self, places: u32) -> Option<Self> {
        Some(Self(self.0.checked_mul(other.0)?).rounded(places))
    }
    /// The quotient to as many decimals, the half away from zero; none over zero, nor where it has more digits than are kept.
    pub fn over(self, other: Self, places: u32) -> Option<Self> {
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
        assert_eq!(of("0.1") + of("0.2"), of("0.3"));
        assert_eq!(of("0.1") - of("0.3"), of("-0.2"));
        assert_eq!(-of("0.1"), of("-0.1"));
        let some = [of("0.1"), of("0.25"), of("3")];
        assert_eq!(some.iter().sum::<Decimal>(), of("3.35"));
        let mut all: Decimal = some.into_iter().sum();
        all += of("1");
        all -= of("0.35");
        assert_eq!(all, of("4"));
        assert_eq!(some.into_iter().max(), Some(of("3")));
        assert_eq!(of("2.5").times(of("0.333"), 2), Some(of("0.83")));
        assert_eq!(of("-0.125").times(of("1"), 2), Some(of("-0.13")));
        assert_eq!(of("1").over(of("3"), 4), Some(of("0.3333")));
        assert_eq!(of("1").over(Decimal::ZERO, 4), None);
    }

    /// Not a digit is lost without a word.
    #[test]
    fn what_has_more_digits_than_are_kept_is_no_sum() {
        let most = of("12345678901234567890123456788");
        assert_eq!(most.plus(of("0.1")), None);
        assert_eq!(
            most.plus(of("1")),
            Some(of("12345678901234567890123456789"))
        );
        let sum = std::panic::catch_unwind(|| most + of("0.1"));
        assert!(sum.is_err());
    }
}
