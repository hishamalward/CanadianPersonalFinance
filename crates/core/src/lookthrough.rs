//! Looks through funds to the companies inside them.
//! A fund's published list rarely covers 100% of it; the uncovered part is kept visible as "Rest of FUND".

use std::collections::{BTreeMap, HashMap};

use rust_decimal::Decimal;
use serde::Serialize;

use crate::Money;

#[derive(Default, Clone)]
pub struct Fund {
    /// (symbol, weight 0..1), largest first.
    pub holdings: Vec<(String, Decimal)>,
    /// (sector, weight 0..1) for the whole fund, when the provider publishes it.
    pub sectors: Vec<(String, Decimal)>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Exposure {
    pub symbol: String,
    pub value: Money,
    /// The holdings of yours that carry it, and how much each carries.
    pub via: BTreeMap<String, Money>,
    /// True for the part of a fund its published list does not cover.
    pub rest: bool,
}

#[derive(Serialize, Debug)]
pub struct Breakdown {
    pub total: Money,
    pub stocks: Vec<Exposure>,
    pub sectors: Vec<(String, Money)>,
    pub countries: Vec<(String, Money)>,
    pub sector_sources: BTreeMap<String, BTreeMap<String, Money>>,
    pub country_sources: BTreeMap<String, BTreeMap<String, Money>>,
}

pub const UNKNOWN: &str = "Unclassified";
const MAX_DEPTH: u8 = 4; // guards against a fund that lists itself

/// Two share classes of one company count as one company.
fn canonical(symbol: &str) -> &str {
    match symbol {
        "GOOG" => "GOOGL",
        "BRK-A" | "BRK.A" | "BRK.B" => "BRK-B",
        s => s,
    }
}

pub struct Lookup<'a> {
    pub funds: &'a HashMap<String, Fund>,
    pub sector_of: &'a dyn Fn(&str) -> Option<String>,
    pub country_of: &'a dyn Fn(&str) -> Option<String>,
}

type Parts = BTreeMap<String, Decimal>;

fn add(into: &mut Parts, key: &str, value: Decimal) {
    if !value.is_zero() {
        *into.entry(key.to_owned()).or_default() += value;
    }
}

impl Lookup<'_> {
    fn fund(&self, symbol: &str, depth: u8) -> Option<&Fund> {
        self.funds.get(symbol).filter(|f| depth < MAX_DEPTH && !f.holdings.is_empty())
    }

    fn stocks(&self, symbol: &str, value: Decimal, depth: u8, out: &mut BTreeMap<(String, bool), Decimal>) {
        let Some(fund) = self.fund(symbol, depth) else {
            *out.entry((canonical(symbol).to_owned(), false)).or_default() += value;
            return;
        };
        let covered: Decimal = fund.holdings.iter().map(|(_, w)| *w).sum();
        for (holding, weight) in &fund.holdings {
            self.stocks(holding, value * weight, depth + 1, out);
        }
        if covered < Decimal::ONE {
            *out.entry((symbol.to_owned(), true)).or_default() += value * (Decimal::ONE - covered);
        }
    }

    fn sectors(&self, symbol: &str, value: Decimal, depth: u8, out: &mut Parts) {
        let Some(fund) = self.funds.get(symbol).filter(|_| depth < MAX_DEPTH) else {
            return add(out, &(self.sector_of)(symbol).unwrap_or_else(|| UNKNOWN.into()), value);
        };
        // The provider's own sector split covers the whole fund, so it beats adding up a partial list.
        let parts: Vec<(&str, Decimal)> = if fund.sectors.is_empty() { vec![] } else { fund.sectors.iter().map(|(s, w)| (s.as_str(), *w)).collect() };
        let mut covered = Decimal::ZERO;
        if parts.is_empty() {
            for (holding, weight) in &fund.holdings {
                self.sectors(holding, value * weight, depth + 1, out);
                covered += weight;
            }
        } else {
            for (sector, weight) in parts {
                add(out, sector, value * weight);
                covered += weight;
            }
        }
        add(out, UNKNOWN, value * (Decimal::ONE - covered).max(Decimal::ZERO));
    }

    /// Countries of a holding. The part of a fund we cannot see is assumed to follow the mix of the part we can.
    fn countries(&self, symbol: &str, value: Decimal, depth: u8) -> Parts {
        let mut out = Parts::new();
        let Some(fund) = self.fund(symbol, depth) else {
            add(&mut out, &(self.country_of)(symbol).unwrap_or_else(|| UNKNOWN.into()), value);
            return out;
        };
        for (holding, weight) in &fund.holdings {
            for (country, v) in self.countries(holding, value * weight, depth + 1) {
                add(&mut out, &country, v);
            }
        }
        out.remove(UNKNOWN);
        let known: Decimal = out.values().copied().sum();
        if known.is_zero() {
            return Parts::from([(UNKNOWN.to_owned(), value)]);
        }
        out.values_mut().for_each(|v| *v = *v * value / known);
        out
    }

    /// `positions` are your holdings at today's value: (symbol, value).
    pub fn breakdown(&self, positions: &[(String, Money)]) -> Breakdown {
        let (mut stocks, mut sectors, mut countries) = (BTreeMap::<(String, bool), BTreeMap<String, Decimal>>::new(), Parts::new(), Parts::new());
        let mut sector_sources = BTreeMap::new();
        let mut country_sources = BTreeMap::new();
        let collect = |values: Parts, symbol: &str, totals: &mut Parts, sources: &mut BTreeMap<String, BTreeMap<String, Money>>| {
            for (name, amount) in values {
                add(totals, &name, amount);
                *sources.entry(name).or_default().entry(symbol.to_owned()).or_default() += Money::from_dollars(amount);
            }
        };
        for (symbol, value) in positions {
            let mut found = BTreeMap::new();
            self.stocks(symbol, value.dollars(), 0, &mut found);
            for (key, v) in found {
                *stocks.entry(key).or_default().entry(symbol.clone()).or_default() += v;
            }
            let mut split = Parts::new();
            self.sectors(symbol, value.dollars(), 0, &mut split);
            collect(split, symbol, &mut sectors, &mut sector_sources);
            collect(self.countries(symbol, value.dollars(), 0), symbol, &mut countries, &mut country_sources);
        }
        let sorted = |parts: Parts| {
            let mut v: Vec<(String, Money)> = parts.into_iter().map(|(k, v)| (k, Money::from_dollars(v))).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            v
        };
        let mut stocks: Vec<Exposure> = stocks.into_iter().map(|((symbol, rest), via)| Exposure { symbol, value: Money::from_dollars(via.values().copied().sum()), via: via.into_iter().map(|(k, v)| (k, Money::from_dollars(v))).collect(), rest }).collect();
        stocks.sort_by(|a, b| b.value.cmp(&a.value));
        Breakdown { total: positions.iter().map(|(_, v)| *v).sum(), stocks, sectors: sorted(sectors), countries: sorted(countries), sector_sources, country_sources }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn fund(holdings: &[(&str, &str)], sectors: &[(&str, &str)]) -> Fund {
        let own = |v: &[(&str, &str)]| v.iter().map(|(s, w)| (s.to_string(), dec(w))).collect();
        Fund { holdings: own(holdings), sectors: own(sectors) }
    }

    fn m(dollars: i64) -> Money {
        Money::from_cents(dollars * 100)
    }

    fn sample() -> HashMap<String, Fund> {
        HashMap::from([
            // A fund of funds: 60% US fund, 40% Canadian fund.
            ("ALL".to_string(), fund(&[("USF", "0.6"), ("CAF", "0.4")], &[])),
            ("USF".to_string(), fund(&[("AAPL", "0.5"), ("GOOG", "0.1"), ("GOOGL", "0.1")], &[("Technology", "0.9"), ("Energy", "0.1")])),
            ("CAF".to_string(), fund(&[("RY.TO", "0.25")], &[])),
        ])
    }

    fn country(s: &str) -> Option<String> {
        match s {
            "AAPL" | "GOOG" | "GOOGL" => Some("United States".into()),
            "RY.TO" | "SHOP.TO" => Some("Canada".into()),
            _ => None,
        }
    }

    fn sector(s: &str) -> Option<String> {
        (s == "RY.TO").then(|| "Financials".into())
    }

    #[test]
    fn looks_through_nested_funds_and_merges_overlap() {
        let funds = sample();
        let look = Lookup { funds: &funds, sector_of: &sector, country_of: &country };
        let b = look.breakdown(&[("ALL".into(), m(1000)), ("AAPL".into(), m(100))]);

        assert_eq!(b.total, m(1100));
        let get = |s: &str, rest: bool| b.stocks.iter().find(|e| e.symbol == s && e.rest == rest).map(|e| e.value);
        assert_eq!(get("AAPL", false), Some(m(400)), "300 through the funds plus 100 held directly");
        assert_eq!(b.stocks[0].via, BTreeMap::from([("AAPL".to_string(), m(100)), ("ALL".to_string(), m(300))]), "and how much came through each");
        assert_eq!(get("GOOGL", false), Some(m(120)), "both share classes count as one company");
        assert_eq!(get("RY.TO", false), Some(m(100)));
        assert_eq!(get("USF", true), Some(m(180)), "the 30% of the US fund outside its published list");
        assert_eq!(get("CAF", true), Some(m(300)));
        assert_eq!(b.stocks.iter().map(|e| e.value).sum::<Money>(), b.total, "nothing is lost or counted twice");
    }

    #[test]
    fn sectors_prefer_the_funds_own_split() {
        let funds = sample();
        let look = Lookup { funds: &funds, sector_of: &sector, country_of: &country };
        let b = look.breakdown(&[("ALL".into(), m(1000))]);
        let get = |s: &str| b.sectors.iter().find(|(k, _)| k == s).map(|(_, v)| *v);
        assert_eq!(get("Technology"), Some(m(540)));
        assert_eq!(get("Energy"), Some(m(60)));
        assert_eq!(get("Financials"), Some(m(100)), "no fund split: built from the holdings we can see");
        assert_eq!(get(UNKNOWN), Some(m(300)));
    }

    #[test]
    fn unseen_part_of_a_fund_follows_the_countries_we_can_see() {
        let funds = sample();
        let look = Lookup { funds: &funds, sector_of: &sector, country_of: &country };
        let b = look.breakdown(&[("ALL".into(), m(1000)), ("MYSTERY".into(), m(50))]);
        assert_eq!(b.countries, vec![("United States".to_string(), m(600)), ("Canada".to_string(), m(400)), (UNKNOWN.to_string(), m(50))]);
    }
}
