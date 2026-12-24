//! Loan projections are estimates. Only a lender statement changes a balance.
use chrono::{Datelike, Days, Months, NaiveDate};
use serde::{Deserialize, Serialize};

pub const LIMIT: i64 = 100_000_000_000;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Terms {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fx: Option<ForeignDebt>,
    pub category: String,
    pub initial: Option<i64>,
    pub rate: Option<f64>,
    pub variable: bool,
    pub basis: u32,
    pub frequency: u32,
    pub payment: i64,
    pub due: Option<NaiveDate>,
    pub term: Option<NaiveDate>,
    /// Day of month a monthly payment is due, so the 31st survives February and the 28th stays the 28th.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<u32>,
}

/// Original inputs at the saved rate. Activity and forecasts stay in CAD.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ForeignDebt {
    pub currency: String,
    pub micros: i64,
    pub quoted: NaiveDate,
    pub balance: i64,
    pub initial: Option<i64>,
    pub payment: i64,
}

impl ForeignDebt {
    pub fn cad(&self, cents: i64) -> Result<i64, &'static str> {
        if !matches!(self.currency.as_str(), "MYR" | "CNY" | "EUR" | "AUD")
            || !(1..=10_000_000).contains(&self.micros) || !(0..=LIMIT).contains(&cents) {
            return Err("Check the foreign amount, currency and CAD rate.");
        }
        let cad = (cents * self.micros + 500_000) / 1_000_000;
        if cents > 0 && cad == 0 { return Err("The converted amount is below one CAD cent."); }
        Ok(cad)
    }
}

#[derive(Serialize)]
pub struct Instalment {
    pub date: NaiveDate,
    pub paid: i64,
    pub interest: i64,
    pub closing: i64,
}

#[derive(Serialize, Default)]
pub struct Forecast {
    pub rows: Vec<Instalment>,
    pub cost: i64,
    pub error: Option<&'static str>,
}

impl Terms {
    pub fn validate(&self, balance: i64, since: NaiveDate) -> Result<(), &'static str> {
        if !matches!(self.category.as_str(), "Loan" | "Mortgage" | "Line of credit")
            || !matches!(self.frequency, 12 | 26 | 52) || !matches!(self.basis, 0 | 2 | 12 | 365)
            || !valid_rate(self.rate) || !(0..=LIMIT).contains(&self.payment)
            || !(0..=LIMIT).contains(&balance)
            || self.initial.is_some_and(|n| !(balance.max(1)..=LIMIT).contains(&n)) {
            return Err("Check the balance, original amount or credit limit, rate and payment terms.");
        }
        if self.due.is_some_and(|d| d < since || d.year() > 2200)
            || self.term.is_some_and(|d| !(1900..=2200).contains(&d.year())) {
            return Err("Check the next payment and term dates.");
        }
        Ok(())
    }

    /// Keep the stored due day across edits; take it from the due date when that date changes.
    pub fn keep_day(&mut self, old: Option<&Terms>) {
        self.day = match old {
            Some(o) if o.due == self.due && o.day.is_some() => o.day,
            _ => self.due.map(|d| d.day()),
        };
    }

    fn advance(&self, date: NaiveDate, periods: u32) -> NaiveDate {
        if self.frequency == 12 {
            let next = date + Months::new(periods);
            let Some(day) = self.day else { return next };
            let last = (next.with_day(1).unwrap() + Months::new(1) - Days::new(1)).day();
            next.with_day(day.min(last)).unwrap_or(next)
        } else {
            date + Days::new(u64::from(periods) * if self.frequency == 26 { 14 } else { 7 })
        }
    }

    pub fn next_due(&self, posted: NaiveDate, paid: i64, closing: i64) -> Option<NaiveDate> {
        if closing == 0 && self.category != "Line of credit" { return None; }
        let due = self.due?;
        if paid == 0 { return Some(due.max(posted)); }
        let mut n = 0;
        while self.advance(due, n) <= posted { n += 1; }
        Some(self.advance(due, n))
    }

    pub fn interest(&self, balance: i64, from: NaiveDate, to: NaiveDate, rate: f64) -> i64 {
        let annual = rate / 100.0;
        let frequency = f64::from(self.frequency);
        let factor = match self.basis {
            365 => annual * (to - from).num_days() as f64 / 365.0,
            0 => annual / frequency,
            n if n == self.frequency => annual / frequency,
            n => (1.0 + annual / f64::from(n)).powf(f64::from(n) / frequency) - 1.0,
        };
        (balance as f64 * factor + 1e-7).round() as i64
    }

    pub fn forecast(&self, mut balance: i64, mut from: NaiveDate, payment: i64, renewal: Option<f64>) -> Forecast {
        let mut result = Forecast::default();
        let (Some(rate), Some(first)) = (self.rate, self.due) else {
            result.error = Some("Set the annual rate and next payment date for a projection.");
            return result;
        };
        for n in 0..60 * self.frequency {
            if balance == 0 { return result; }
            let date = self.advance(first, n);
            let rate = renewal.filter(|_| self.term.is_some_and(|end| date > end)).unwrap_or(rate);
            let interest = self.interest(balance, from, date, rate);
            let paid = payment.min(balance + interest);
            if paid <= interest {
                result.error = Some("This payment does not reduce principal. Try a higher payment.");
                return result;
            }
            balance -= paid - interest;
            result.cost += interest;
            result.rows.push(Instalment { date, paid, interest, closing: balance });
            from = date;
        }
        if balance > 0 { result.error = Some("No payoff within 60 years at this payment."); }
        result
    }
}

pub fn valid_rate(rate: Option<f64>) -> bool {
    rate.is_none_or(|r| (0.0..=100.0).contains(&r))
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Statement {
    pub paid: i64,
    pub interest: i64,
    pub fees: i64,
    pub draw: i64,
    pub closing: Option<i64>,
}

impl Statement {
    pub fn reconcile(&self, terms: &Terms, balance: i64, cash: i64) -> Result<(i64, i64), &'static str> {
        if [self.paid, self.interest, self.fees, self.draw].iter().any(|n| !(0..=LIMIT).contains(n))
            || self.paid + self.draw == 0 || self.paid < self.interest + self.fees {
            return Err("Check the payment, interest, fees and draw.");
        }
        if self.draw > 0 && (terms.category != "Line of credit" || balance + self.draw > terms.initial.unwrap_or(LIMIT)) {
            return Err("Draws require a line of credit with enough available credit.");
        }
        let closing = balance + self.draw - (self.paid - self.interest - self.fees);
        let remaining = cash + self.draw - self.paid;
        if !(0..=LIMIT).contains(&closing) || self.closing.is_some_and(|n| n != closing) {
            return Err("Check the closing balance and principal paid.");
        }
        if !(0..=LIMIT).contains(&remaining) { return Err("Check the available cash balance."); }
        Ok((closing, remaining))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lender_split_and_payoff() {
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        let start = date("2026-01-31");
        let mut loan = Terms { comments: String::new(), fx: None, category: "Loan".into(), initial: None, rate: Some(6.0), variable: false,
            basis: 0, payment: 46000, due: Some(date("2026-02-28")), term: None, frequency: 12, day: Some(31) };
        let mut s = Statement { paid: 46000, interest: 6000, fees: 0, draw: 0, closing: Some(1160000) };
        assert_eq!(s.reconcile(&loan, 1200000, 100000), Ok((1160000, 54000)));
        s.draw = 1;
        assert!(s.reconcile(&loan, 1200000, 100000).is_err());
        let base = loan.forecast(1200000, start, 46000, None);
        let extra = loan.forecast(1200000, start, 56000, None);
        assert_eq!((base.rows.len(), extra.rows.len(), base.cost - extra.cost), (29, 23, 16547));
        assert_eq!(base.rows[1].date, date("2026-03-31"));
        assert_eq!(base.rows.last().unwrap().closing, 0);
        assert!(loan.forecast(1200000, start, 6000, None).error.is_some());
        loan.basis = 365;
        assert_eq!(loan.interest(365000, start, date("2026-02-28"), 10.0), 2800);
        loan.rate = None;
        assert!(loan.forecast(10000, start, 5000, None).error.is_some());
        loan.rate = Some(0.0);
        assert_eq!(loan.forecast(10000, start, 5000, None).rows.len(), 2);
    }

    #[test]
    fn due_day_survives_short_months() {
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        let mut loan = Terms { comments: String::new(), fx: None, category: "Loan".into(), initial: None, rate: Some(6.0), variable: false,
            basis: 0, payment: 46000, due: Some(date("2027-01-28")), term: None, frequency: 12, day: None };
        loan.keep_day(None);
        assert_eq!(loan.day, Some(28));
        loan.due = loan.next_due(date("2027-01-28"), 46000, 1);
        assert_eq!(loan.due, Some(date("2027-02-28")));
        let dates: Vec<_> = loan.forecast(1200000, date("2027-02-01"), 46000, None).rows.iter().take(3).map(|r| r.date).collect();
        assert_eq!(dates, [date("2027-02-28"), date("2027-03-28"), date("2027-04-28")]);
        assert_eq!(loan.next_due(date("2027-02-28"), 46000, 1), Some(date("2027-03-28")));

        let mut end = Terms { due: Some(date("2027-01-31")), day: None, ..loan.clone() };
        end.keep_day(None);
        end.due = end.next_due(date("2027-01-31"), 46000, 1);
        assert_eq!(end.due, Some(date("2027-02-28")));
        let mut edited = Terms { payment: 50000, ..end.clone() };
        edited.keep_day(Some(&end));
        assert_eq!(edited.next_due(date("2027-02-28"), 50000, 1), Some(date("2027-03-31")));
        edited.due = Some(date("2027-03-15"));
        edited.keep_day(Some(&end));
        assert_eq!(edited.day, Some(15));
    }

    #[test]
    fn line_draws_and_mortgage_renewal() {
        let start: NaiveDate = "2026-01-01".parse().unwrap();
        let mut terms = Terms { comments: String::new(), fx: None, category: "Line of credit".into(), initial: Some(100000),
            rate: Some(6.0), variable: true, basis: 365, payment: 40000,
            due: Some(start + Days::new(14)), term: None, frequency: 26, day: None };
        let draw = Statement { paid: 0, interest: 0, fees: 0, draw: 20000, closing: None };
        assert_eq!(draw.reconcile(&terms,80000,0),Ok((100000,20000)));
        assert!(draw.reconcile(&terms,80001,0).is_err());
        terms.category = "Mortgage".into();
        terms.basis = 2;
        terms.term = terms.due;
        assert!(draw.reconcile(&terms,80000,0).is_err());
        let plan = terms.forecast(100000,start,40000,Some(0.0));
        assert_eq!(plan.rows[0].interest,228);
        assert_eq!(plan.rows[1].interest,0);
        assert_eq!(plan.rows[1].date,start + Days::new(28));
        assert_eq!(plan.rows.last().unwrap().closing,0);
    }
}
