//! Capital gains for taxable accounts, using the adjusted cost base (average cost) the CRA requires.
//! Identical shares are one pool across all of a person's taxable accounts, so lots are keyed by symbol only.
//! shortcut: the superficial-loss rule (rebuying within 30 days of a loss) and return-of-capital
//! adjustments are not applied; add them before relying on this for a year with either.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;

use crate::ledger::{Kind, Txn};
use crate::Money;

#[derive(Serialize, Debug, PartialEq)]
pub struct Sale {
    pub date: NaiveDate,
    pub symbol: String,
    pub units: Decimal,
    /// Net of commission.
    pub proceeds: Money,
    /// Adjusted cost base of the units sold.
    pub cost: Option<Money>,
    pub gain: Option<Money>,
}

/// `txns` must be oldest first, in CAD, and from taxable accounts only.
pub fn realized(txns: &[(NaiveDate, Txn)]) -> Vec<Sale> {
    let (mut lots, mut sales) = (HashMap::<&str, (Decimal, Money)>::new(), vec![]);
    let mut incomplete = HashSet::new();
    for (date, t) in txns {
        let (Some(symbol), Some(units)) = (t.symbol.as_deref(), t.units.map(|u| u.abs())) else { continue };
        let (held, acb) = lots.entry(symbol).or_default();
        match t.kind {
            Kind::Buy => {
                *held += units;
                *acb += t.amount.abs();
            }
            Kind::Sell => {
                // Selling everything uses up the whole cost base, leaving no rounding crumbs.
                if units > *held { incomplete.insert(symbol); }
                let cost = if units >= *held { *acb } else { acb.mul_ratio(units, *held) };
                *held = (*held - units).max(Decimal::ZERO);
                *acb = *acb - cost;
                let proceeds = t.amount.abs();
                sales.push(Sale { date: *date, symbol: symbol.to_owned(), units, proceeds, cost: Some(cost), gain: Some(proceeds - cost) });
            }
            _ => {}
        }
    }
    // Missing opening units can change the pooled average even for earlier sales.
    for sale in &mut sales {
        if incomplete.contains(sale.symbol.as_str()) { sale.cost = None; sale.gain = None; }
    }
    sales
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(account: i64, kind: Kind, units: i64, dollars: i64) -> Txn {
        Txn { usd_amount: None, account, kind, symbol: Some("X".into()), units: Some(Decimal::from(units)), amount: Money::from_cents(dollars * 100), price: None }
    }

    fn m(dollars: i64) -> Money {
        Money::from_cents(dollars * 100)
    }

    #[test]
    fn missing_opening_inventory_withholds_the_gain() {
        let day = "2025-01-02".parse().unwrap();
        let sales = realized(&[(day,t(1,Kind::Buy,2,100)), (day,t(1,Kind::Sell,3,180))]);
        assert_eq!((sales[0].cost, sales[0].gain), (None, None));
    }

    #[test]
    fn gain_uses_the_average_cost_across_accounts() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let txns = vec![
            (d("2024-01-10"), t(1, Kind::Buy, 100, 1000)),  // 10 a unit
            (d("2024-03-10"), t(2, Kind::Buy, 100, 2000)),  // another account: the pool averages to 15
            (d("2024-06-10"), t(1, Kind::Sell, 50, 1000)),  // cost 750, gain 250
            (d("2025-02-10"), t(2, Kind::Sell, 150, 1500)), // the rest: cost 2,250, loss 750
        ];
        let sales = realized(&txns);
        assert_eq!((sales[0].cost, sales[0].gain), (Some(m(750)), Some(m(250))));
        assert_eq!((sales[1].cost, sales[1].gain), (Some(m(2250)), Some(m(-750))));
        assert_eq!(sales.iter().filter_map(|s| s.gain).sum::<Money>(), m(2500 - 3000), "total gain equals money out minus money in");
    }
}
