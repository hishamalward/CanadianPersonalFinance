//! Portfolio value through time and the returns measured from it.
//! Rates are ratios, not money, so they are plain `f64`. Money stays in cents.

use std::collections::{BTreeMap, HashMap};

use chrono::{Months, NaiveDate};
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;

use crate::ledger::{Kind, Txn};
use crate::Money;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    /// Everything held at the end of the day: cash plus positions at that day's price.
    pub value: Money,
    /// Money the owner moved in (positive) or out (negative) that day.
    pub flow: Money,
}

/// Replays the ledger one calendar day at a time. `txns` must be oldest first and in CAD;
/// `price` gives a CAD price on or before a date. A security with no price is held at its last buy price.
pub fn daily_values(txns: &[(NaiveDate, Txn)], until: NaiveDate, price: &dyn Fn(&str, NaiveDate) -> Option<Decimal>, fx: &dyn Fn(NaiveDate) -> Decimal) -> Vec<Day> {
    let Some(mut date) = txns.first().map(|(d, _)| *d) else { return vec![] };
    let (mut units, mut last_buy, mut cash, mut next, mut days) = (HashMap::<&str, Decimal>::new(), HashMap::<&str, Decimal>::new(), Money::ZERO, 0, vec![]);
    let mut usd = Money::ZERO;
    while date <= until {
        let mut flow = Money::ZERO;
        while let Some((_, t)) = txns.get(next).filter(|(d, _)| *d <= date) {
            next += 1;
            let amount = t.kind.signed(t.amount);
            if let Some(value) = t.usd_amount { usd += t.kind.signed(value); } else { cash += amount; }
            if matches!(t.kind, Kind::Deposit | Kind::Withdrawal) {
                flow += amount;
            }
            if let (Some(symbol), Some(u), true) = (t.symbol.as_deref(), t.units, t.kind.is_trade()) {
                *units.entry(symbol).or_default() += if t.kind == Kind::Buy { u.abs() } else { -u.abs() };
                if let (Kind::Buy, Some(p)) = (t.kind, t.price) {
                    last_buy.insert(symbol, p);
                }
            }
        }
        let held: Money = units.iter().map(|(s, u)| Money::from_dollars(u * price(s, date).or(last_buy.get(s).copied()).unwrap_or_default())).sum();
        days.push(Day { date, value: cash + held + Money::from_dollars(usd.dollars() * fx(date)), flow });
        date = date.succ_opt().expect("date in range");
    }
    days
}

/// Time-weighted growth of one dollar: what the investments did, with the timing of deposits removed.
/// A day's flow is treated as arriving at the end of that day.
pub fn twr_index(days: &[Day]) -> Vec<f64> {
    let (mut index, mut prev) = (1.0, 0.0);
    days.iter()
        .map(|d| {
            let (value, flow) = (d.value.cents() as f64, d.flow.cents() as f64);
            if prev > 0.0 {
                index *= (value - flow) / prev;
            }
            prev = value;
            index
        })
        .collect()
}

/// The deepest fall from a previous high, as a fraction (0.25 = fell 25%).
pub fn max_drawdown(index: &[f64]) -> f64 {
    let (mut peak, mut worst) = (f64::MIN, 0.0f64);
    for &v in index {
        peak = peak.max(v);
        if peak > 0.0 {
            worst = worst.max(1.0 - v / peak);
        }
    }
    worst
}

/// Money-weighted yearly return: the single interest rate that turns the owner's deposits into today's value.
/// None when there is no sign change to solve for (nothing deposited, or nothing left).
pub fn money_weighted(days: &[Day]) -> Option<f64> {
    let (first, last) = (days.first()?, days.last()?);
    let years = |d: &Day| (d.date - first.date).num_days() as f64 / 365.0;
    // Net present value at rate r: deposits are money out of pocket, the final value comes back.
    let npv = |r: f64| days.iter().filter(|d| d.flow != Money::ZERO).map(|d| -(d.flow.cents() as f64) / (1.0 + r).powf(years(d))).sum::<f64>() + last.value.cents() as f64 / (1.0 + r).powf(years(last));
    let (mut lo, mut hi) = (-0.99, 10.0);
    if npv(lo) * npv(hi) > 0.0 || years(last) == 0.0 {
        return None;
    }
    for _ in 0..80 {
        let mid = (lo + hi) / 2.0;
        if npv(lo) * npv(mid) <= 0.0 { hi = mid } else { lo = mid }
    }
    Some((lo + hi) / 2.0)
}

/// What the same deposits and withdrawals would be worth had each gone into one fund instead.
/// Before the fund has a price, the money waits as cash.
pub fn what_if(days: &[Day], price: &dyn Fn(NaiveDate) -> Option<Decimal>) -> Vec<Money> {
    let (mut units, mut cash) = (Decimal::ZERO, Money::ZERO);
    days.iter()
        .map(|d| {
            cash += d.flow;
            match price(d.date).filter(|p| !p.is_zero()) {
                Some(p) => {
                    units += cash.dollars() / p;
                    cash = Money::ZERO;
                    Money::from_dollars(units * p)
                }
                None => cash,
            }
        })
        .collect()
}

/// Expected dividends for the coming year, keyed by the month ("2027-03") each should arrive.
/// Every payment of the last 12 months is expected again a year later: its per-unit rate, times the units held now.
pub fn forward_dividend_months(txns: &[(NaiveDate, Txn)], today: NaiveDate) -> BTreeMap<String, Money> {
    let since = today - chrono::Duration::days(365);
    let (mut units, mut paid) = (HashMap::<(i64, &str), Decimal>::new(), vec![]);
    for (date, t) in txns {
        let Some(symbol) = t.symbol.as_deref() else { continue };
        let key = (t.account, symbol);
        match (t.kind, t.units) {
            (Kind::Buy, Some(u)) => *units.entry(key).or_default() += u.abs(),
            (Kind::Sell, Some(u)) => *units.entry(key).or_default() -= u.abs(),
            (Kind::Dividend, _) if *date > since => {
                if let Some(held) = units.get(&key).filter(|u| u.to_f64().unwrap_or(0.0) > 0.0) {
                    paid.push((key, *date + Months::new(12), t.amount.abs().dollars() / held));
                }
            }
            _ => {}
        }
    }
    let mut months = BTreeMap::<String, Decimal>::new();
    for (key, due, rate) in paid {
        *months.entry(due.format("%Y-%m").to_string()).or_default() += rate * units.get(&key).copied().unwrap_or_default().max(Decimal::ZERO);
    }
    months.into_iter().map(|(month, dollars)| (month, Money::from_dollars(dollars))).collect()
}

/// Expected dividends over the next year in total.
pub fn forward_dividends(txns: &[(NaiveDate, Txn)], today: NaiveDate) -> Money {
    forward_dividend_months(txns, today).into_values().sum()
}

/// Whole months until `saved` reaches `target` when `monthly` is added each month and nothing grows.
/// Zero when already there; None when nothing is being added.
pub fn months_to_reach(saved: Money, target: Money, monthly: Money) -> Option<u32> {
    let short = (target - saved).cents();
    if short <= 0 {
        return Some(0);
    }
    (monthly.cents() > 0).then(|| ((short + monthly.cents() - 1) / monthly.cents()).min(1200) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn t(kind: Kind, symbol: Option<&str>, units: i64, dollars: i64) -> Txn {
        Txn { usd_amount: None, account: 1, kind, symbol: symbol.map(str::to_owned), units: (units != 0).then(|| Decimal::from(units)), amount: Money::from_cents(dollars * 100), price: (units != 0).then(|| Decimal::from(dollars / units)) }
    }

    fn m(dollars: i64) -> Money {
        Money::from_cents(dollars * 100)
    }

    #[test]
    fn idle_usd_cash_tracks_each_days_exchange_rate() {
        let mut deposit = t(Kind::Deposit,None,0,130);
        deposit.usd_amount = Some(m(100));
        let days = daily_values(&[(d("2025-01-01"),deposit)], d("2025-01-02"), &|_,_| None,
            &|date| if date == d("2025-01-01") { Decimal::new(130,2) } else { Decimal::new(140,2) });
        assert_eq!((days[0].flow,days[1].value,days[1].flow),(m(130),m(140),Money::ZERO));
    }

    #[test]
    fn deposits_do_not_count_as_returns() {
        // 1,000 in, fully invested at 10; the price goes to 12; another 1,000 arrives.
        let txns = vec![(d("2024-01-01"), t(Kind::Deposit, None, 0, 1000)), (d("2024-01-01"), t(Kind::Buy, Some("X"), 100, 1000)), (d("2024-01-03"), t(Kind::Deposit, None, 0, 1000))];
        let price = |_: &str, date: NaiveDate| Some(Decimal::from(if date < d("2024-01-02") { 10 } else { 12 }));
        let days = daily_values(&txns, d("2024-01-04"), &price, &|_| Decimal::ONE);
        assert_eq!(days.iter().map(|x| x.value).collect::<Vec<_>>(), vec![m(1000), m(1200), m(2200), m(2200)]);
        assert_eq!(days[2].flow, m(1000));
        let index = twr_index(&days);
        assert!((index[3] - 1.2).abs() < 1e-9, "the second deposit added value but no return: {index:?}");
    }

    #[test]
    fn a_security_with_no_price_is_held_at_its_last_buy_price() {
        let txns = vec![(d("2024-01-01"), t(Kind::Deposit, None, 0, 500)), (d("2024-01-01"), t(Kind::Buy, Some("PENSION"), 50, 500))];
        assert_eq!(daily_values(&txns, d("2024-01-02"), &|_, _| None, &|_| Decimal::ONE)[1].value, m(500));
    }

    #[test]
    fn drawdown_is_measured_from_the_previous_high() {
        assert!((max_drawdown(&[1.0, 1.5, 0.9, 1.2, 2.0, 1.8]) - 0.4).abs() < 1e-9);
        assert_eq!(max_drawdown(&[1.0, 1.1, 1.2]), 0.0);
    }

    #[test]
    fn money_weighted_return_solves_a_known_case() {
        // 1,000 becomes 1,100 in exactly a year: 10%.
        let mut days: Vec<Day> = (0..=365).map(|i| Day { date: d("2023-01-01") + chrono::Duration::days(i), value: m(1000), flow: Money::ZERO }).collect();
        days[0].flow = m(1000);
        days[365].value = m(1100);
        assert!((money_weighted(&days).unwrap() - 0.10).abs() < 1e-6);
        assert_eq!(money_weighted(&days[..1]), None);
    }

    #[test]
    fn later_deposits_do_not_earn_earlier_returns() {
        let days = [
            Day { date: d("2024-01-02"), value: m(0), flow: m(100) },
            Day { date: d("2024-01-03"), value: m(0), flow: m(100) },
            Day { date: d("2024-01-04"), value: m(0), flow: m(-50) },
        ];
        let price = |date: NaiveDate| Some(Decimal::from(if date == days[0].date { 10 } else { 20 }));
        assert_eq!(what_if(&days, &price), vec![m(100), m(300), m(250)]);
    }

    #[test]
    fn what_if_buys_the_fund_with_every_deposit() {
        let days = [Day { date: d("2024-01-01"), value: m(0), flow: m(1000) }, Day { date: d("2024-01-02"), value: m(0), flow: m(0) }, Day { date: d("2024-01-03"), value: m(0), flow: m(-600) }];
        let price = |date: NaiveDate| (date > d("2024-01-01")).then(|| Decimal::from(if date == d("2024-01-02") { 50 } else { 100 }));
        // Waits as cash on day one, buys 20 units at 50, then they double and 600 comes out.
        assert_eq!(what_if(&days, &price), vec![m(1000), m(1000), m(1400)]);
    }

    #[test]
    fn forward_dividends_scale_with_units_held_now() {
        let today = d("2025-06-01");
        let txns = vec![
            (d("2023-01-01"), t(Kind::Buy, Some("X"), 100, 1000)),
            (d("2023-03-01"), t(Kind::Dividend, Some("X"), 0, 999)), // older than a year: ignored
            (d("2025-01-01"), t(Kind::Dividend, Some("X"), 0, 50)),  // 0.50 a unit
            (d("2025-02-01"), t(Kind::Buy, Some("X"), 100, 1000)),
            (d("2025-04-01"), t(Kind::Dividend, Some("X"), 0, 100)), // 0.50 a unit on 200
        ];
        assert_eq!(forward_dividends(&txns, today), m(200)); // 1.00 a unit x 200 units
        assert_eq!(forward_dividend_months(&txns, today), BTreeMap::from([("2026-01".to_string(), m(100)), ("2026-04".to_string(), m(100))]), "each payment is expected in the same month next year");
    }

    #[test]
    fn a_goal_is_reached_in_whole_months_at_the_current_pace() {
        assert_eq!(months_to_reach(m(4000), m(10_000), m(1000)), Some(6));
        assert_eq!(months_to_reach(m(4000), m(10_000), m(999)), Some(7), "a part month counts as a month");
        assert_eq!(months_to_reach(m(10_000), m(10_000), m(0)), Some(0));
        assert_eq!(months_to_reach(m(4000), m(10_000), m(0)), None);
    }
}
