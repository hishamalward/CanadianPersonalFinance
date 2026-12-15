//! Turns a list of transactions into positions and their value.
//! All amounts handed to this module are already in one currency (CAD).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rust_decimal::Decimal;
use serde::Serialize;

use crate::Money;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Deposit,
    Withdrawal,
    Buy,
    Sell,
    Dividend,
    Fee,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Deposit => "DEPOSIT",
            Kind::Withdrawal => "WITHDRAWAL",
            Kind::Buy => "BUY",
            Kind::Sell => "SELL",
            Kind::Dividend => "DIVIDEND",
            Kind::Fee => "FEE",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "DEPOSIT" => Kind::Deposit,
            "WITHDRAWAL" => Kind::Withdrawal,
            "BUY" => Kind::Buy,
            "SELL" => Kind::Sell,
            "DIVIDEND" => Kind::Dividend,
            "FEE" => Kind::Fee,
            _ => return None,
        })
    }

    /// The cash effect on the account, whatever sign the source used for the amount.
    pub fn signed(self, amount: Money) -> Money {
        match self {
            Kind::Deposit | Kind::Sell | Kind::Dividend => amount.abs(),
            Kind::Withdrawal | Kind::Buy | Kind::Fee => -amount.abs(),
        }
    }

    pub fn is_trade(self) -> bool {
        matches!(self, Kind::Buy | Kind::Sell)
    }
}

#[derive(Clone)]
pub struct Txn {
    pub account: i64,
    pub kind: Kind,
    pub symbol: Option<String>,
    pub units: Option<Decimal>,
    pub amount: Money,
    pub usd_amount: Option<Money>,
    pub price: Option<Decimal>,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Lot {
    pub units: Decimal,
    pub book: Money,
}

#[derive(Default)]
pub struct Book {
    pub lots: BTreeMap<(i64, String), Lot>,
    pub cash: BTreeMap<i64, Money>,
    pub usd_cash: BTreeMap<i64, Money>,
    /// Stand-in price for securities with no market feed.
    pub last_buy_price: HashMap<String, Decimal>,
}

/// Replays transactions in the order given (oldest first) using average cost.
pub fn positions(txns: &[Txn]) -> Book {
    let mut book = Book::default();
    for t in txns {
        if let Some(usd) = t.usd_amount {
            *book.usd_cash.entry(t.account).or_default() += t.kind.signed(usd);
        } else { *book.cash.entry(t.account).or_default() += t.kind.signed(t.amount); }
        let (Some(symbol), Some(units)) = (&t.symbol, t.units) else { continue };
        let units = units.abs();
        let lot = book.lots.entry((t.account, symbol.clone())).or_default();
        match t.kind {
            Kind::Buy => {
                lot.units += units;
                lot.book += t.amount.abs();
                if let Some(p) = t.price.filter(|p| p.is_sign_positive() && !p.is_zero()) {
                    book.last_buy_price.insert(symbol.clone(), p);
                }
            }
            Kind::Sell => {
                // Selling the whole lot clears the book exactly; no rounding crumbs are left behind.
                let cost = if units >= lot.units { lot.book } else { lot.book.mul_ratio(units, lot.units) };
                lot.units -= units;
                lot.book = lot.book - cost;
            }
            _ => {}
        }
    }
    book
}

#[derive(Serialize, Debug)]
pub struct PositionValue {
    pub symbol: String,
    pub units: Decimal,
    pub price: Decimal,
    pub book: Money,
    pub market: Money,
    pub gain: Money,
    pub is_cash_equiv: bool,
}

#[derive(Serialize, Debug)]
pub struct AccountValue {
    pub account: i64,
    pub positions: Vec<PositionValue>,
    /// Uninvested cash plus money parked in cash-equivalent funds.
    pub cash: Money,
    pub invested: Money,
    pub book: Money,
    /// Investment gain only. Cash is capital, not a return.
    pub gain: Money,
    pub total: Money,
}

/// Values every open position. Cash-equivalent funds count as cash, not as investments,
/// so their value appears in exactly one place.
pub fn valuate(book: &Book, prices: &HashMap<String, Decimal>, cash_equiv: &HashSet<String>) -> Vec<AccountValue> {
    let accounts: BTreeSet<i64> = book.cash.keys().copied().chain(book.lots.keys().map(|(a, _)| *a)).collect();
    accounts
        .into_iter()
        .map(|account| {
            let mut v = AccountValue {
                account,
                positions: vec![],
                cash: book.cash.get(&account).copied().unwrap_or_default(),
                invested: Money::ZERO,
                book: Money::ZERO,
                gain: Money::ZERO,
                total: Money::ZERO,
            };
            for ((_, symbol), lot) in book.lots.range((account, String::new())..(account + 1, String::new())) {
                if lot.units.is_zero() {
                    continue;
                }
                let is_cash_equiv = cash_equiv.contains(symbol);
                let price = prices
                    .get(symbol)
                    .or_else(|| book.last_buy_price.get(symbol))
                    .copied()
                    .unwrap_or_else(|| lot.book.dollars() / lot.units);
                let market = Money::from_dollars(lot.units * price);
                if is_cash_equiv {
                    v.cash += market;
                } else {
                    v.invested += market;
                    v.book += lot.book;
                }
                v.positions.push(PositionValue { symbol: symbol.clone(), units: lot.units, price, book: lot.book, market, gain: market - lot.book, is_cash_equiv });
            }
            v.gain = v.invested - v.book;
            v.total = v.invested + v.cash;
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn t(kind: Kind, symbol: Option<&str>, units: Option<&str>, dollars: &str) -> Txn {
        let units = units.map(d);
        let amount = Money::from_dollars(d(dollars));
        let price = units.filter(|u| !u.is_zero()).map(|u| amount.dollars() / u);
        Txn { usd_amount: None, account: 1, kind, symbol: symbol.map(str::to_owned), units, amount, price }
    }

    #[test]
    fn average_cost_survives_a_partial_sale() {
        let book = positions(&[
            t(Kind::Deposit, None, None, "3000"),
            t(Kind::Buy, Some("VFV.TO"), Some("10"), "1000"),
            t(Kind::Buy, Some("VFV.TO"), Some("10"), "1400"), // average cost is now 120
            t(Kind::Sell, Some("VFV.TO"), Some("5"), "700"),
        ]);
        let lot = &book.lots[&(1, "VFV.TO".to_string())];
        assert_eq!(lot.units, d("15"));
        assert_eq!(lot.book, Money::from_cents(180_000)); // 15 units at 120
        assert_eq!(book.cash[&1], Money::from_cents(130_000)); // 3000 - 1000 - 1400 + 700
    }

    #[test]
    fn selling_everything_leaves_no_book_value() {
        let book = positions(&[
            t(Kind::Buy, Some("X"), Some("3"), "100"),
            t(Kind::Sell, Some("X"), Some("1"), "40"),
            t(Kind::Sell, Some("X"), Some("2"), "80"),
        ]);
        assert_eq!(book.lots[&(1, "X".to_string())], Lot { units: Decimal::ZERO, book: Money::ZERO });
    }

    #[test]
    fn signs_follow_the_kind_not_the_source() {
        // Brokers send buys as negatives; manual entry sends positives. Both mean the same.
        let book = positions(&[t(Kind::Deposit, None, None, "100"), t(Kind::Fee, None, None, "5"), t(Kind::Buy, Some("X"), Some("1"), "-50")]);
        assert_eq!(book.cash[&1], Money::from_cents(4_500));
    }

    #[test]
    fn cash_equivalent_funds_count_once_as_cash() {
        let book = positions(&[
            t(Kind::Deposit, None, None, "2000"),
            t(Kind::Buy, Some("VFV.TO"), Some("10"), "1000"),
            t(Kind::Buy, Some("ZMMK.TO"), Some("10"), "500"),
        ]);
        let prices = HashMap::from([("VFV.TO".to_string(), d("120")), ("ZMMK.TO".to_string(), d("50.10"))]);
        let v = &valuate(&book, &prices, &HashSet::from(["ZMMK.TO".to_string()]))[0];
        assert_eq!(v.invested, Money::from_cents(120_000));
        assert_eq!(v.cash, Money::from_cents(50_000 + 50_100)); // uninvested + money market
        assert_eq!(v.gain, Money::from_cents(20_000)); // the money market's 1.00 is not a gain
        assert_eq!(v.total, Money::from_cents(220_100));
    }

    #[test]
    fn unpriced_funds_fall_back_to_the_last_buy_price() {
        let book = positions(&[t(Kind::Buy, Some("PENSION"), Some("4"), "100"), t(Kind::Buy, Some("PENSION"), Some("4"), "120")]);
        let v = &valuate(&book, &HashMap::new(), &HashSet::new())[0];
        assert_eq!(v.positions[0].price, d("30"));
        assert_eq!(v.invested, Money::from_cents(24_000));
    }
}
