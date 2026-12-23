//! Pure domain math. No network, no database.

pub mod acb;
pub mod calendar;
pub mod dedup;
pub mod debt;
pub mod income_tax;
pub mod ledger;
pub mod lookthrough;
pub mod returns;
pub mod plan;
pub mod room;
pub mod schedule;
pub mod spend;

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub};

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::Serialize;

/// An exact amount of money in cents. Never a float. Serializes as integer cents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Money(i64);

impl Money {
    pub const ZERO: Money = Money(0);

    pub const fn from_cents(cents: i64) -> Self {
        Money(cents)
    }

    pub const fn cents(self) -> i64 {
        self.0
    }

    pub const fn abs(self) -> Money {
        Money(self.0.abs())
    }

    /// Rounds a dollar amount to the nearest cent (halves away from zero).
    pub fn from_dollars(dollars: Decimal) -> Money {
        let cents = (dollars * Decimal::ONE_HUNDRED).round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
        Money(cents.to_i64().unwrap_or(0))
    }

    pub fn dollars(self) -> Decimal {
        Decimal::new(self.0, 2)
    }

    /// `self * num / den`, rounded to the cent. Zero when `den` is zero.
    pub fn mul_ratio(self, num: Decimal, den: Decimal) -> Money {
        if den.is_zero() {
            return Money::ZERO;
        }
        Money::from_dollars(self.dollars() * num / den)
    }
}

impl Add for Money {
    type Output = Money;
    fn add(self, rhs: Money) -> Money {
        Money(self.0 + rhs.0)
    }
}

impl AddAssign for Money {
    fn add_assign(&mut self, rhs: Money) {
        self.0 += rhs.0;
    }
}

impl Sub for Money {
    type Output = Money;
    fn sub(self, rhs: Money) -> Money {
        Money(self.0 - rhs.0)
    }
}

impl Neg for Money {
    type Output = Money;
    fn neg(self) -> Money {
        Money(-self.0)
    }
}

impl Sum for Money {
    fn sum<I: Iterator<Item = Money>>(iter: I) -> Money {
        iter.fold(Money::ZERO, Add::add)
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let abs = self.0.unsigned_abs();
        write!(f, "{sign}{}.{:02}", abs / 100, abs % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_exactly_where_floats_drift() {
        // 0.1 + 0.2 != 0.3 in f64; in cents it is exact.
        let total: Money = [10, 20].into_iter().map(Money::from_cents).sum();
        assert_eq!(total, Money::from_cents(30));
    }

    #[test]
    fn displays_negative_and_small_amounts() {
        assert_eq!(Money::from_cents(123_456).to_string(), "1234.56");
        assert_eq!(Money::from_cents(-5).to_string(), "-0.05");
        assert_eq!((Money::from_cents(100) - Money::from_cents(250)).to_string(), "-1.50");
    }

    #[test]
    fn rounds_dollars_to_the_nearest_cent() {
        assert_eq!(Money::from_dollars("10.005".parse().unwrap()), Money::from_cents(1001));
        assert_eq!(Money::from_dollars("-10.005".parse().unwrap()), Money::from_cents(-1001));
        assert_eq!(Money::from_cents(1000).mul_ratio(Decimal::ONE, Decimal::from(3)), Money::from_cents(333));
    }
}
