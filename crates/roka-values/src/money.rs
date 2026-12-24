use serde::{Deserialize, Serialize};

use crate::Decimal;

/// An amount in the smallest unit of its currency: 12.50 EUR is 1250.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Money {
    pub amount: i64,
    pub currency: String,
}

/// Amounts of different currencies are neither added nor compared.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Other {
    #[error("amounts of different currencies: {0} and {1}")]
    Currency(String, String),
    #[error("the amount is too large")]
    TooLarge,
}

impl Money {
    pub fn new(amount: i64, currency: impl Into<String>) -> Self {
        Self {
            amount,
            currency: currency.into(),
        }
    }

    fn same(&self, other: &Self) -> Result<(), Other> {
        if self.currency == other.currency {
            return Ok(());
        }
        Err(Other::Currency(
            self.currency.clone(),
            other.currency.clone(),
        ))
    }

    pub fn add(&self, other: &Self) -> Result<Self, Other> {
        self.same(other)?;
        let amount = self
            .amount
            .checked_add(other.amount)
            .ok_or(Other::TooLarge)?;
        Ok(Self {
            amount,
            currency: self.currency.clone(),
        })
    }

    pub fn sub(&self, other: &Self) -> Result<Self, Other> {
        self.same(other)?;
        let amount = self
            .amount
            .checked_sub(other.amount)
            .ok_or(Other::TooLarge)?;
        Ok(Self::new(amount, self.currency.clone()))
    }

    /// All of these together, in the currency they are to be in: of none of them it is nothing of that.
    pub fn sum<'a>(currency: &str, all: impl IntoIterator<Item = &'a Self>) -> Result<Self, Other> {
        let none = Self::new(0, currency);
        all.into_iter().try_fold(none, |sum, one| sum.add(one))
    }

    /// The amount in whole units, with the decimals of its currency: `12.50`, `-0.05`; yen have none. For a file or a letter; a page
    /// writes it as its reader is used to.
    pub fn text(&self) -> String {
        let places = decimals(&self.currency);
        let one = 10_u64.pow(places);
        let (sign, amount) = (
            if self.amount < 0 { "-" } else { "" },
            self.amount.unsigned_abs(),
        );
        if places == 0 {
            return format!("{sign}{amount}");
        }
        let width = places as usize;
        format!("{sign}{}.{:0width$}", amount / one, amount % one)
    }

    /// Whether this is more than the other.
    pub fn over(&self, other: &Self) -> Result<bool, Other> {
        self.same(other)?;
        Ok(self.amount > other.amount)
    }

    /// This times `num` over `den`, the half rounded away from zero.
    pub fn times(&self, num: i64, den: std::num::NonZeroU32) -> Result<Self, Other> {
        let (product, den) = (
            i128::from(self.amount) * i128::from(num),
            i128::from(den.get()),
        );
        let amount = i64::try_from(over(product, den)).map_err(|_| Other::TooLarge)?;
        Ok(Self {
            amount,
            currency: self.currency.clone(),
        })
    }
}

/// The currencies there are (ISO 4217), in the order of the alphabet, with those that ended lately, for what was paid in them. Not
/// among them: metals, units of funds and markets, the code for tests and that for none.
const CURRENCIES: [&str; 166] = [
    "AED", "AFN", "ALL", "AMD", "ANG", "AOA", "ARS", "AUD", "AWG", "AZN", "BAM", "BBD", "BDT",
    "BGN", "BHD", "BIF", "BMD", "BND", "BOB", "BRL", "BSD", "BTN", "BWP", "BYN", "BZD", "CAD",
    "CDF", "CHF", "CLF", "CLP", "CNY", "COP", "CRC", "CUC", "CUP", "CVE", "CZK", "DJF", "DKK",
    "DOP", "DZD", "EGP", "ERN", "ETB", "EUR", "FJD", "FKP", "GBP", "GEL", "GHS", "GIP", "GMD",
    "GNF", "GTQ", "GYD", "HKD", "HNL", "HRK", "HTG", "HUF", "IDR", "ILS", "INR", "IQD", "IRR",
    "ISK", "JMD", "JOD", "JPY", "KES", "KGS", "KHR", "KMF", "KPW", "KRW", "KWD", "KYD", "KZT",
    "LAK", "LBP", "LKR", "LRD", "LSL", "LYD", "MAD", "MDL", "MGA", "MKD", "MMK", "MNT", "MOP",
    "MRU", "MUR", "MVR", "MWK", "MXN", "MYR", "MZN", "NAD", "NGN", "NIO", "NOK", "NPR", "NZD",
    "OMR", "PAB", "PEN", "PGK", "PHP", "PKR", "PLN", "PYG", "QAR", "RON", "RSD", "RUB", "RWF",
    "SAR", "SBD", "SCR", "SDG", "SEK", "SGD", "SHP", "SLE", "SLL", "SOS", "SRD", "SSP", "STN",
    "SVC", "SYP", "SZL", "THB", "TJS", "TMT", "TND", "TOP", "TRY", "TTD", "TWD", "TZS", "UAH",
    "UGX", "USD", "UYI", "UYU", "UYW", "UZS", "VED", "VES", "VND", "VUV", "WST", "XAD", "XAF",
    "XCD", "XCG", "XDR", "XOF", "XPF", "YER", "ZAR", "ZMW", "ZWG", "ZWL",
];

/// Whether there is a currency of this code: `EUR`; neither `eur` nor `XYZ`.
pub fn is_currency(code: &str) -> bool {
    CURRENCIES.binary_search(&code).is_ok()
}

/// How many decimals a currency has (ISO 4217, its minor unit): two but for these.
pub fn decimals(currency: &str) -> u32 {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        "CLF" | "UYW" => 4,
        _ => 2,
    }
}

/// What one whole unit of a currency is worth in another, as the decimal it was quoted as: 7.8125. Kept as it was written, for
/// the amount it made is kept beside it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Rate {
    written: String,
    digits: i128,
    scale: u32,
}

/// Not a decimal above zero of at most eighteen digits, such as 7.8125.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a rate such as 7.8125")]
pub struct NoRate;

impl std::str::FromStr for Rate {
    type Err = NoRate;
    fn from_str(written: &str) -> Result<Self, NoRate> {
        let (whole, part) = written.split_once('.').unwrap_or((written, "0"));
        let all = format!("{whole}{part}");
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !plain(whole) || !plain(part) || all.len() > 18 {
            return Err(NoRate);
        }
        let digits = all.parse::<i128>().map_err(|_| NoRate)?;
        let scale = u32::try_from(part.len()).map_err(|_| NoRate)?;
        (digits > 0)
            .then(|| Self {
                written: written.to_owned(),
                digits,
                scale,
            })
            .ok_or(NoRate)
    }
}
impl TryFrom<String> for Rate {
    type Error = NoRate;
    fn try_from(s: String) -> Result<Self, NoRate> {
        s.parse()
    }
}
impl From<Rate> for String {
    fn from(r: Rate) -> Self {
        r.written
    }
}
impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.written.fmt(f)
    }
}

/// `n` over `d`, the half away from zero.
pub(crate) fn over(n: i128, d: i128) -> i128 {
    let up = if (n % d).abs() * 2 >= d.abs() {
        n.signum() * d.signum()
    } else {
        0
    };
    n / d + up
}

impl Money {
    /// This in shares as the weights are to each other, to the smallest unit; together they are this again. What is left after
    /// each has its whole units goes one by one to those who lost most, of equals to the earlier. A weight of none gets
    /// nothing; weights that are all none, or one below it, are no division.
    pub fn split(&self, weights: &[u32]) -> Option<Vec<Self>> {
        let all: i128 = weights.iter().map(|w| i128::from(*w)).sum();
        if all == 0 {
            return None;
        }
        let amount = i128::from(self.amount);
        let exact: Vec<i128> = weights.iter().map(|w| amount * i128::from(*w)).collect();
        let mut shares: Vec<i128> = exact.iter().map(|x| x / all).collect();
        let left = amount - shares.iter().sum::<i128>();
        let mut order: Vec<usize> = (0..weights.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(exact.get(*i).map_or(0, |x| (x % all).abs())));
        for i in order.into_iter().take(usize::try_from(left.abs()).ok()?) {
            *shares.get_mut(i)? += left.signum();
        }
        shares
            .into_iter()
            .map(|x| Some(Self::new(i64::try_from(x).ok()?, self.currency.clone())))
            .collect()
    }

    /// This in another currency: one whole unit of this one is worth `rate` of the other. To its smallest unit, the half away
    /// from zero. Keep what it was, the rate, where that is from and of when, beside what comes out.
    pub fn converted(&self, rate: &Rate, to: &str) -> Result<Self, Other> {
        let ten = |n: u32| 10_i128.pow(n);
        let n = i128::from(self.amount)
            .checked_mul(rate.digits)
            .and_then(|n| n.checked_mul(ten(decimals(to))))
            .ok_or(Other::TooLarge)?;
        let amount = over(n, ten(rate.scale + decimals(&self.currency)));
        Ok(Self::new(
            i64::try_from(amount).map_err(|_| Other::TooLarge)?,
            to,
        ))
    }

    /// The price of so much, where this is that of one: to the smallest unit, the half away from zero.
    pub fn by(&self, many: &Decimal) -> Result<Self, Other> {
        let (digits, places) = many.parts();
        let product = i128::from(self.amount)
            .checked_mul(digits)
            .ok_or(Other::TooLarge)?;
        let amount = over(product, 10_i128.pow(places));
        Ok(Self::new(
            i64::try_from(amount).map_err(|_| Other::TooLarge)?,
            self.currency.clone(),
        ))
    }

    /// This to the nearest multiple of `step` smallest units, the half away from zero: to whole yuan with 100, to five cents
    /// with 5.
    #[must_use]
    pub fn rounded(&self, step: std::num::NonZeroU32) -> Self {
        let step = i128::from(step.get());
        let amount = over(i128::from(self.amount), step) * step;
        Self::new(
            i64::try_from(amount).unwrap_or(self.amount),
            self.currency.clone(),
        )
    }
}

/// A setting of money with a value for each currency it is used in. Money is weighed with the value of its own currency: none
/// is changed into another, and one that is missing is not none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Each(pub Vec<Money>);

impl Each {
    /// Its value in a currency; what has none there refuses with [`NOT_CONFIGURED`].
    pub fn of(&self, currency: &str) -> Option<&Money> {
        self.0.iter().find(|m| m.currency == currency)
    }
}

/// The code of an operation that weighs money with a setting that has no value in its currency.
pub const NOT_CONFIGURED: &str = "currency_not_configured";

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    #[test]
    fn a_currency_is_one_there_is() {
        assert!(CURRENCIES.is_sorted());
        for (code, there) in [
            ("EUR", true),
            ("CNY", true),
            ("BGN", true), // until 2026
            ("eur", false),
            ("XYZ", false),
            ("XXX", false),
            ("", false),
        ] {
            assert_eq!(is_currency(code), there, "{code}");
        }
    }

    #[test]
    fn currencies_are_not_mixed() {
        let (eur, cny) = (Money::new(1, "EUR"), Money::new(1, "CNY"));
        assert!(eur.add(&cny).is_err() && eur.over(&cny).is_err());
        assert_eq!(eur.add(&eur), Ok(Money::new(2, "EUR")));
        assert_eq!(Money::new(i64::MAX, "EUR").add(&eur), Err(Other::TooLarge));
    }

    #[test]
    fn it_is_taken_away_summed_and_written() {
        let eur = |amount| Money::new(amount, "EUR");
        assert_eq!(eur(1).sub(&eur(3)), Ok(eur(-2)));
        assert!(eur(1).sub(&Money::new(1, "CNY")).is_err());
        assert_eq!(eur(i64::MIN).sub(&eur(1)), Err(Other::TooLarge));
        assert_eq!(Money::sum("EUR", &[eur(1), eur(-3)]), Ok(eur(-2)));
        assert_eq!(Money::sum("EUR", &[]), Ok(eur(0)));
        assert!(Money::sum("CNY", &[eur(1)]).is_err());
        for (amount, currency, text) in [
            (1250, "EUR", "12.50"),
            (-5, "EUR", "-0.05"),
            (0, "EUR", "0.00"),
            (1250, "JPY", "1250"),
            (-1250, "KWD", "-1.250"),
            (i64::MIN, "EUR", "-92233720368547758.08"),
        ] {
            assert_eq!(Money::new(amount, currency).text(), text);
        }
    }

    #[test]
    fn the_half_is_rounded_away_from_zero() {
        let two = NonZeroU32::new(2).unwrap();
        for (amount, half) in [(1, 1), (3, 2), (-1, -1), (-3, -2), (4, 2), (0, 0)] {
            assert_eq!(
                Money::new(amount, "EUR").times(1, two),
                Ok(Money::new(half, "EUR")),
                "{amount}"
            );
        }
        assert_eq!(
            Money::new(i64::MAX, "EUR").times(3, two),
            Err(Other::TooLarge)
        );
    }

    #[test]
    fn shares_are_together_what_was_shared() {
        let split = |amount, weights: &[u32]| {
            let shares = Money::new(amount, "EUR").split(weights)?;
            Some(shares.iter().map(|m| m.amount).collect::<Vec<_>>())
        };
        assert_eq!(split(100, &[1, 1, 1]), Some(vec![34, 33, 33]));
        assert_eq!(split(-100, &[1, 1, 1]), Some(vec![-34, -33, -33]));
        // Who loses most gets what is left, wherever it stands.
        assert_eq!(split(10, &[1, 5, 1]), Some(vec![2, 7, 1]));
        assert_eq!(split(5, &[0, 3]), Some(vec![0, 5]));
        assert_eq!(split(i64::MAX, &[1]), Some(vec![i64::MAX]));
        assert_eq!(split(5, &[0, 0]), None);
        assert_eq!(split(5, &[]), None);
        for amount in [-7, 0, 1, 99, 12_345] {
            let weights = [3, 0, 7, 11, 1];
            assert_eq!(split(amount, &weights).unwrap().iter().sum::<i64>(), amount);
        }
    }

    #[test]
    fn money_is_changed_by_the_rate_as_it_was_quoted() {
        let change = |amount, from, rate: &str, to| {
            let m = Money::new(amount, from).converted(&rate.parse().unwrap(), to);
            m.map(|m| m.amount)
        };
        assert_eq!(change(1250, "EUR", "7.8125", "CNY"), Ok(9766)); // 97.65625
        assert_eq!(change(-1250, "EUR", "7.8125", "CNY"), Ok(-9766));
        assert_eq!(change(1000, "JPY", "0.0061", "EUR"), Ok(610)); // yen have no smaller unit
        assert_eq!(change(1000, "EUR", "0.33", "KWD"), Ok(3300)); // dinars have three decimals
        assert!(change(i64::MAX, "EUR", "999999", "CNY").is_err());
        for wrong in [
            "",
            "0",
            "-1",
            "1,5",
            ".5",
            "1.",
            "1e3",
            "1234567890.123456789",
        ] {
            assert_eq!(wrong.parse::<Rate>(), Err(NoRate), "{wrong}");
        }
        let kept: Rate = serde_json::from_str("\"7.80\"").unwrap();
        assert_eq!(serde_json::to_string(&kept).unwrap(), "\"7.80\"");
    }

    #[test]
    fn a_price_is_multiplied_by_a_quantity_as_it_was_weighed() {
        let price = |amount, many: &str| {
            let of = Money::new(amount, "EUR").by(&many.parse().unwrap());
            of.map(|m| m.amount)
        };
        assert_eq!(price(1999, "0.250"), Ok(500)); // 499.75
        assert_eq!(price(-5, "0.5"), Ok(-3));
        assert_eq!(price(1999, "0"), Ok(0));
        assert_eq!(price(i64::MAX, "2"), Err(Other::TooLarge));
        let most = "1234567890123456789012345678";
        assert_eq!(price(i64::MAX, most), Err(Other::TooLarge));
    }

    #[test]
    fn money_is_rounded_to_a_step() {
        let to = |amount, step| {
            let step = NonZeroU32::new(step).unwrap();
            Money::new(amount, "CHF").rounded(step).amount
        };
        assert_eq!(
            [to(1232, 5), to(1233, 5), to(-1233, 5)],
            [1230, 1235, -1235]
        );
        assert_eq!([to(1249, 100), to(1250, 100)], [1200, 1300]);
    }

    #[test]
    fn a_setting_has_a_value_of_its_own_in_each_currency() {
        let limit = Each(vec![
            Money::new(500_000, "EUR"),
            Money::new(4_000_000, "CNY"),
        ]);
        assert_eq!(limit.of("CNY").map(|m| m.amount), Some(4_000_000));
        assert_eq!(limit.of("USD"), None);
    }
}
