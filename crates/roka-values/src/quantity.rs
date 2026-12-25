//! So much of a unit: 12.50 kg, 3 cases. Which units there are, and how many of one another is, the system says.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Decimal, money::over};

/// How much, exactly as it was written, and of what unit. A unit is a name the system gives ([`is_unit`]). Quantities of different
/// units are not equal, whatever they come to: turn one ([`Units::turn`]) before they are compared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quantity {
    pub amount: Decimal,
    pub unit: String,
}

/// What cannot be done with quantities.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unfit {
    #[error("quantities of different units: {0} and {1}")]
    Unit(String, String),
    #[error("nothing says how many {1} one {0} is")]
    Unknown(String, String),
    #[error("the quantity has more digits than are kept")]
    TooLarge,
    /// The one of the [`Same`] that is wrong.
    #[error(
        "{0} {1} is not {2} {3}: it has to be more than none on both sides, and as the others say"
    )]
    Contradicts(Decimal, String, Decimal, String),
}

/// Whether this can be the name of a unit: 1 to 20 characters, without blanks and without what a filter of a list is written with.
pub fn is_unit(name: &str) -> bool {
    let plain = |c: char| !c.is_whitespace() && !c.is_control() && !",:".contains(c);
    (1..=20).contains(&name.chars().count()) && name.chars().all(plain) && !name.contains("..")
}

impl Quantity {
    pub fn new(amount: Decimal, unit: impl Into<String>) -> Self {
        Self {
            amount,
            unit: unit.into(),
        }
    }

    fn same(&self, other: &Self) -> Result<(), Unfit> {
        if self.unit == other.unit {
            return Ok(());
        }
        Err(Unfit::Unit(self.unit.clone(), other.unit.clone()))
    }
    fn of(&self, amount: Option<Decimal>) -> Result<Self, Unfit> {
        Ok(Self::new(amount.ok_or(Unfit::TooLarge)?, self.unit.clone()))
    }

    pub fn add(&self, other: &Self) -> Result<Self, Unfit> {
        self.same(other)?;
        self.of(self.amount.plus(other.amount))
    }

    pub fn sub(&self, other: &Self) -> Result<Self, Unfit> {
        self.same(other)?;
        self.of(self.amount.plus(-other.amount))
    }

    /// All of these together, in the unit they are to be in: of none of them it is nothing of that.
    pub fn sum<'a>(unit: &str, all: impl IntoIterator<Item = &'a Self>) -> Result<Self, Unfit> {
        let none = Self::new(Decimal::ZERO, unit);
        all.into_iter().try_fold(none, |sum, one| sum.add(one))
    }

    /// Whether this is more than the other.
    pub fn over(&self, other: &Self) -> Result<bool, Unfit> {
        self.same(other)?;
        Ok(self.amount > other.amount)
    }

    /// This so many times, to as many decimals, the half away from zero.
    pub fn times(&self, many: &Decimal, places: u32) -> Result<Self, Unfit> {
        self.of(self.amount.times(*many, places))
    }

    /// Whether it is of whole ones: what a thing that is not divided has to be.
    pub fn is_whole(&self) -> bool {
        self.amount.is_whole()
    }
}

/// So much of one unit is so much of another: 1 case is 12 pieces, 1 lb is 0.45359237 kg. What a record was reckoned by is kept
/// beside it as it is, for a case may have ten tomorrow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Same {
    pub this: Quantity,
    pub is: Quantity,
}

/// What is done with what does not come out even.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// The half away from zero.
    Nearest,
    /// Away from zero: how many cases it takes.
    Up,
    /// Towards zero: how many cases it fills.
    Down,
}

/// How the units of a system, or those of one thing it deals in, are turned into each other: made of what is said of pairs, back
/// and over several of them too.
#[derive(Clone, Debug, Default)]
pub struct Units {
    /// Those that can be turned into each other have one number; one of a unit is so much of what all of them are measured by.
    known: BTreeMap<String, (usize, Ratio)>,
}

impl Units {
    /// Refused where two of them do not agree, or one says that something is nothing.
    pub fn new<'a>(all: impl IntoIterator<Item = &'a Same>) -> Result<Self, Unfit> {
        let mut known: BTreeMap<String, (usize, Ratio)> = BTreeMap::new();
        for (nth, same) in all.into_iter().enumerate() {
            let (this, is) = (&same.this, &same.is);
            let wrong = || {
                let (a, b) = (this.unit.clone(), is.unit.clone());
                Unfit::Contradicts(this.amount, a, is.amount, b)
            };
            if this.amount <= Decimal::ZERO || is.amount <= Decimal::ZERO {
                return Err(wrong());
            }
            let ratio = |of: &Quantity| Ratio::of(&of.amount).ok_or(Unfit::TooLarge);
            // One of `this` is so many of `is`.
            let one = ratio(is)?.over(ratio(this)?).ok_or(Unfit::TooLarge)?;
            let there = |unit: &str| known.get(unit).copied();
            match (there(&this.unit), there(&is.unit)) {
                (None, None) => {
                    known.insert(is.unit.clone(), (nth, Ratio::ONE));
                    if this.unit != is.unit {
                        known.insert(this.unit.clone(), (nth, one));
                    } else if one != Ratio::ONE {
                        return Err(wrong());
                    }
                }
                (None, Some((group, is))) => {
                    let this_one = one.times(is).ok_or(Unfit::TooLarge)?;
                    known.insert(this.unit.clone(), (group, this_one));
                }
                (Some((group, this)), None) => {
                    let is_one = this.over(one).ok_or(Unfit::TooLarge)?;
                    known.insert(is.unit.clone(), (group, is_one));
                }
                (Some((a, this_one)), Some((b, is_one))) => {
                    let other = one.times(is_one).ok_or(Unfit::TooLarge)?;
                    if a == b && this_one != other {
                        return Err(wrong());
                    }
                    if a != b {
                        // Two that did not know of each other: those of the second are measured as the first are.
                        let more = this_one.over(other).ok_or(Unfit::TooLarge)?;
                        for (group, ratio) in known.values_mut().filter(|(g, _)| *g == b) {
                            *group = a;
                            *ratio = ratio.times(more).ok_or(Unfit::TooLarge)?;
                        }
                    }
                }
            }
        }
        Ok(Self { known })
    }

    /// This in another unit, to as many decimals. Exact until then, over however many steps.
    pub fn turn(
        &self,
        quantity: &Quantity,
        to: &str,
        places: u32,
        round: Rounding,
    ) -> Result<Quantity, Unfit> {
        let ratio = if quantity.unit == to {
            Ratio::ONE
        } else {
            match (self.known.get(&quantity.unit), self.known.get(to)) {
                (Some((a, from)), Some((b, into))) if a == b => {
                    from.over(*into).ok_or(Unfit::TooLarge)?
                }
                _ => return Err(Unfit::Unknown(quantity.unit.clone(), to.to_owned())),
            }
        };
        let turned = || {
            let (digits, scale) = quantity.amount.parts();
            // To the smallest that is kept: digits × num × 10^places over den × 10^scale.
            let ten = Ratio::new(10_i128.checked_pow(places)?, 10_i128.checked_pow(scale)?);
            let whole =
                Ratio::new(digits, ratio.den).times(Ratio::new(ratio.num, 1).times(ten)?)?;
            let (n, d) = (whole.num, whole.den);
            let amount = match round {
                Rounding::Nearest => over(n, d),
                Rounding::Down => n / d,
                Rounding::Up if n % d == 0 => n / d,
                Rounding::Up => n / d + n.signum(),
            };
            Decimal::of_parts(amount, places)
        };
        Ok(Quantity::new(turned().ok_or(Unfit::TooLarge)?, to))
    }
}

/// A fraction in its lowest terms, the lower one more than none. Nothing is rounded: what does not fit is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ratio {
    num: i128,
    den: i128,
}

impl Ratio {
    const ONE: Self = Self { num: 1, den: 1 };

    fn new(num: i128, den: i128) -> Self {
        let (mut a, mut b) = (num.abs(), den.abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let by = a.max(1) * den.signum();
        Self {
            num: num / by,
            den: den / by,
        }
    }
    fn of(decimal: &Decimal) -> Option<Self> {
        let (digits, places) = decimal.parts();
        Some(Self::new(digits, 10_i128.checked_pow(places)?))
    }
    fn times(self, other: Self) -> Option<Self> {
        // Made small first, so that what fits is not lost on the way.
        let (a, b) = (
            Self::new(self.num, other.den),
            Self::new(other.num, self.den),
        );
        Some(Self {
            num: a.num.checked_mul(b.num)?,
            den: a.den.checked_mul(b.den)?,
        })
    }
    /// Over one that is not none.
    fn over(self, other: Self) -> Option<Self> {
        self.times(Self::new(other.den, other.num))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(amount: &str, unit: &str) -> Quantity {
        Quantity::new(amount.parse().unwrap(), unit)
    }
    fn same(a: (&str, &str), b: (&str, &str)) -> Same {
        Same {
            this: of(a.0, a.1),
            is: of(b.0, b.1),
        }
    }
    fn units() -> Units {
        Units::new(&[
            same(("1", "kg"), ("1000", "g")),
            same(("1", "lb"), ("0.45359237", "kg")),
            same(("1", "case"), ("12", "piece")),
            same(("1", "pallet"), ("40", "layer")),
            // Two that were by themselves come together.
            same(("2", "layer"), ("5", "case")),
        ])
        .unwrap()
    }

    #[test]
    fn units_are_not_mixed() {
        let (kg, g) = (of("1", "kg"), of("1000", "g"));
        assert!(kg.add(&g).is_err() && kg.over(&g).is_err() && kg != g);
        assert_eq!(kg.add(&of("0.250", "kg")), Ok(of("1.250", "kg")));
        assert_eq!(kg.sub(&of("1.5", "kg")), Ok(of("-0.5", "kg")));
        assert_eq!(
            Quantity::sum("kg", &[kg.clone(), kg.clone()]),
            Ok(of("2", "kg"))
        );
        assert_eq!(Quantity::sum("kg", &[]), Ok(of("0", "kg")));
        assert!(Quantity::sum("g", std::slice::from_ref(&kg)).is_err());
        assert_eq!(
            of("1.25", "kg").times(&"3".parse().unwrap(), 1),
            Ok(of("3.8", "kg"))
        );
        assert!(of("3.00", "piece").is_whole() && !of("3.5", "piece").is_whole());
        let most = of("9999999999999999999999999999", "g");
        assert_eq!(
            most.times(&"1000".parse().unwrap(), 0),
            Err(Unfit::TooLarge)
        );
    }

    #[test]
    fn one_is_turned_into_another_there_and_back_and_over_several() {
        let turn = |amount, from, to, places, round| {
            let turned = units().turn(&of(amount, from), to, places, round);
            turned.map(|q| q.amount.to_string())
        };
        let near =
            |amount, from, to, places| turn(amount, from, to, places, Rounding::Nearest).unwrap();
        assert_eq!(near("1.5", "kg", "g", 0), "1500");
        assert_eq!(near("1", "lb", "g", 5), "453.59237");
        assert_eq!(near("453.59237", "g", "lb", 3), "1.000");
        assert_eq!(near("1", "kg", "lb", 4), "2.2046");
        assert_eq!(near("1", "pallet", "piece", 0), "1200");
        assert_eq!(near("-300", "piece", "pallet", 2), "-0.25");
        // Not known to anybody, and still itself.
        assert_eq!(near("2.50", "roll", "roll", 1), "2.5");
        for (amount, up, down, nearest) in [
            ("25", "3", "2", "2"),
            ("24", "2", "2", "2"),
            ("30", "3", "2", "3"),
            ("-25", "-3", "-2", "-2"),
        ] {
            let cases = |round| turn(amount, "piece", "case", 0, round).unwrap();
            let got = [Rounding::Up, Rounding::Down, Rounding::Nearest].map(cases);
            assert_eq!(got, [up, down, nearest], "{amount}");
        }
        assert!(matches!(
            turn("1", "kg", "piece", 0, Rounding::Up),
            Err(Unfit::Unknown(..))
        ));
        assert!(matches!(
            turn("1", "kg", "m", 0, Rounding::Up),
            Err(Unfit::Unknown(..))
        ));
        let most = "9999999999999999999999999999";
        assert_eq!(turn(most, "kg", "g", 0, Rounding::Up), Err(Unfit::TooLarge));
        assert_eq!(turn("1", "kg", "g", 60, Rounding::Up), Err(Unfit::TooLarge));
    }

    #[test]
    fn what_does_not_agree_is_no_table() {
        let twelve = same(("1", "case"), ("12", "piece"));
        for wrong in [
            vec![twelve.clone(), same(("1", "case"), ("10", "piece"))],
            vec![twelve.clone(), same(("12", "case"), ("1", "piece"))],
            vec![
                twelve.clone(),
                same(("1", "pallet"), ("10", "case")),
                same(("1", "pallet"), ("121", "piece")),
            ],
            vec![same(("1", "case"), ("2", "case"))],
            vec![same(("0", "case"), ("12", "piece"))],
            vec![same(("1", "case"), ("-12", "piece"))],
        ] {
            let last = wrong.last().unwrap();
            let said = Unfit::Contradicts(
                last.this.amount,
                last.this.unit.clone(),
                last.is.amount,
                last.is.unit.clone(),
            );
            assert_eq!(Units::new(&wrong).unwrap_err(), said);
        }
        // Said twice, or the other way round, it is the same.
        let again = [twelve.clone(), twelve, same(("24", "piece"), ("2", "case"))];
        assert!(Units::new(&again).is_ok());
    }

    #[test]
    fn it_is_written_as_it_was() {
        let json = r#"{"amount":"12.50","unit":"kg"}"#;
        let kept: Quantity = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&kept).unwrap(), json);
        assert!(serde_json::from_str::<Quantity>(r#"{"amount":12.5,"unit":"kg"}"#).is_err());
        for (name, fits) in [
            ("kg", true),
            ("m/s", true),
            ("箱", true),
            ("", false),
            ("fl oz", false),
            ("a,b", false),
            ("a:b", false),
            ("a..b", false),
            ("abcdefghijklmnopqrstu", false),
        ] {
            assert_eq!(is_unit(name), fits, "{name}");
        }
    }
}
