//! Dated personal savings and withholding forecasts. All amounts are CAD cents.
use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use crate::{plan::{allocate, refund, Account, Claim, MonthRow, Payer}, room::{Assumptions, Room}, Money};

#[derive(Clone, Copy, Default, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum Policy { #[default] Baseline, BaselineRefund, Full, Manual, Off }

#[derive(Clone, Copy, Default, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum Frequency { Weekly, #[default] Biweekly, Semimonthly, Monthly, Custom }

#[derive(Clone, Default, Deserialize, Serialize, Debug, PartialEq)]
#[serde(default)]
pub struct Calendar {
    pub first_pay: Option<NaiveDate>,
    pub next_unposted_pay: Option<NaiveDate>,
    pub frequency: Frequency,
    pub custom_dates: Vec<NaiveDate>,
    pub per_pay: i64,
    pub catch_up_after: Option<NaiveDate>,
    pub catch_up_cents: i64,
    pub savings_end: Option<NaiveDate>,
    pub weights: Option<[u8; 3]>,
    pub keep_overflow: bool,
    pub refund_date: Option<NaiveDate>,
    pub refund_cents: i64,
    pub use_filing_refund: bool,
    pub refund_percent: u8,
    pub relief_percent: u8,
    pub policy: Policy,
    pub effective: Option<NaiveDate>,
    pub authorization: String,
    pub approved_per_pay: Option<i64>,
    pub withholding_per_pay: Option<i64>,
    pub actual_relief: i64,
    pub taxable_benefit: Option<i64>,
    pub tax_adjustment: i64,
    pub tax_withheld: Option<i64>,
    pub assessed_liability: Option<i64>,
    pub net_per_pay: Option<i64>,
    pub prior_take_home: Option<i64>,
    pub prior_savings: Option<i64>,
    pub prior_pays: Option<u16>,
    pub spending_floor: Option<i64>,
    pub stress_deduction: Option<i64>,
    pub t_factor: Option<u8>,
    pub t_coverage_full: bool,
    pub other_income: i64,
    pub other_payroll: i64,
    pub earned_override: Option<i64>,
}

impl Calendar {
    pub fn check(&self, year: i32) -> Result<(),String> {
        if !(2009..=2100).contains(&year) || self.first_pay.is_some_and(|d| d.year()!=year)
            || self.prior_pays.is_some_and(|n| !(1..=366).contains(&n))
            || self.weights.is_some_and(|w| w.iter().map(|v| u16::from(*v)).sum::<u16>() != 100)
            || self.custom_dates.len()>366 || self.custom_dates.iter().any(|d|d.year()!=year)
            || !(-10_000_000_000..=10_000_000_000).contains(&self.tax_adjustment)
            || self.refund_percent>100 || self.relief_percent>100 || self.t_factor.is_some_and(|f| f>100)
            || !["","draft","submitted","approved","denied","expired"].contains(&self.authorization.as_str())
            || [Some(self.per_pay),Some(self.catch_up_cents),Some(self.refund_cents),Some(self.actual_relief),Some(self.other_income),Some(self.other_payroll),self.earned_override,self.taxable_benefit,self.tax_withheld,self.assessed_liability,self.approved_per_pay,self.withholding_per_pay,self.net_per_pay,self.prior_take_home,self.prior_savings,self.spending_floor,self.stress_deduction].into_iter().flatten().any(|x| !(0..=10_000_000_000).contains(&x)) {
            return Err("Check the calendar year, dates, amounts and reinvestment percentages.".into());
        }
        if self.tax_withheld.is_some() != self.assessed_liability.is_some() {
            return Err("Enter both annual tax withheld and final liability, or leave both blank.".into());
        }
        Ok(())
    }

    fn paydays(&self,year:i32)->Vec<NaiveDate> {
        if self.frequency==Frequency::Custom {
            let mut dates=self.custom_dates.clone(); dates.sort(); dates.dedup(); return dates;
        }
        let Some(first)=self.first_pay else {return vec![]};
        if matches!(self.frequency, Frequency::Weekly|Frequency::Biweekly) {
            let step=Duration::days(if self.frequency==Frequency::Weekly {7} else {14});
            return std::iter::successors(Some(first),|d|Some(*d+step)).take_while(|d|d.year()==year).collect()
        }
        let mut dates=Vec::new();
        for month in first.month()..=12 {
            let last=NaiveDate::from_ymd_opt(year+(month==12) as i32,month%12+1,1).unwrap()-Duration::days(1);
            let day=|n:u32|NaiveDate::from_ymd_opt(year,month,n.min(last.day())).unwrap();
            if self.frequency==Frequency::Semimonthly {
                dates.extend([day(15),last].into_iter().filter(|d|*d>=first));
            } else {dates.push(day(first.day()))}
        }
        dates
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub date: NaiveDate,
    pub label: String,
    pub salary: i64,
    pub relief: i64,
    pub refund: i64,
    pub additional: i64,
    pub allocation: MonthRow,
    pub remaining_room: Room,
    pub reinvested_relief: i64,
    pub unallocated: i64,
    pub before_tax: Money,
    pub overflow: Money,
    #[serde(skip)]
    pub payer: Payer,
    #[serde(skip)]
    pub into: Option<Account>,
    #[serde(skip)]
    pub payroll: bool,
}

impl Event {
    pub fn new(date: NaiveDate, label: String, payer: Payer, into: Option<Account>, payroll: bool) -> Self {
        Self { date, label, payer, into, payroll, salary: 0, relief: 0, refund: 0, additional: 0, remaining_room: Room::default(), reinvested_relief: 0, unallocated: 0, allocation: MonthRow::default(), overflow: Money::ZERO, before_tax: Money::ZERO }
    }
}

#[derive(Clone, Default, Serialize, Debug)]
pub struct Outcome {
    pub policy: Policy,
    pub basis: i64,
    pub requested_rrsp: i64,
    pub requested_fhsa: i64,
    pub relief: i64,
    pub break_even: Option<i64>,
    pub stress_settlement: Option<i64>,
    pub spending_per_pay: Option<i64>,
    pub spending_change_monthly: Option<i64>,
    pub converged: bool,
    pub events: Vec<Event>,
}

fn percent(cents: i64, rate: u8) -> i64 {
    (cents / 100) * i64::from(rate) + (cents % 100 * i64::from(rate) + 50) / 100
}

pub struct Basis<'a> {
    pub room: Room,
    pub reserve: Money,
    pub order: &'a [Account],
    pub claim: Claim,
    pub previous_return_capacity: Money,
    pub assumptions: &'a Assumptions,
    pub other: Vec<Event>,
}

impl Calendar {
    pub fn project(&self, year: i32, cutoff: NaiveDate, basis: Basis) -> Outcome {
        let all_dates = self.paydays(year);
        let yearly_pays = all_dates.len() as i64;
        let catchup_dates: Vec<_> = all_dates.iter().copied().filter(|d| self.catch_up_after.is_some_and(|start| *d > start) && self.savings_end.is_none_or(|end| *d <= end)).collect();
        let dates: Vec<_> = all_dates.into_iter().filter(|d| *d > cutoff && (cutoff.year() < year || self.next_unposted_pay.is_none_or(|next| *d >= next))).collect();
        let eligible = |d| self.effective.is_none_or(|start| d >= start);
        let pays = dates.iter().filter(|d| eligible(**d)).count() as i64;
        let factor = self.t_factor.unwrap_or(100);
        let denom = if self.t_coverage_full { pays } else { yearly_pays };
        let mut tax_assumptions = basis.assumptions.clone();
        tax_assumptions.gross_income += Money::from_cents(self.other_income);
        let tax = |deduction| percent(refund(&tax_assumptions, Money::from_cents(deduction), Money::ZERO).cents(), factor);
        let allocate_schedule = |relief: i64, with_refund: bool| {
            let mut events = basis.other.clone();
            let (mut remaining, mut count) = (relief, pays);
            for &date in &dates {
                let mut pay = Event::new(date, "Payday".into(), Payer::Me, None, false);
                pay.salary = if self.savings_end.is_none_or(|end| date <= end) { self.per_pay } else { 0 };
                if let Ok(index) = catchup_dates.binary_search(&date) {
                    let count = catchup_dates.len() as i64;
                    pay.salary += self.catch_up_cents/count + i64::from((index as i64) < self.catch_up_cents%count);
                }
                if eligible(date) {
                    pay.relief = remaining / count;
                    remaining -= pay.relief;
                    count -= 1;
                }
                events.push(pay);
            }
            if let Some(date) = self.refund_date.filter(|d| with_refund && d.year() == year && *d > cutoff) {
                let mut receipt = Event::new(date, "Prior-year refund".into(), Payer::Me, None, false);
                receipt.refund = percent(self.refund_cents, self.refund_percent);
                events.push(receipt);
            }
            events.sort_by_key(|e| e.date);
            let mut room = basis.room;
            let mut previous = basis.previous_return_capacity;
            let (mut rrsp, mut fhsa, mut funding) = (0, 0, 0);
            for e in &mut events {
                e.reinvested_relief = percent(e.relief, self.relief_percent);
                let personal = e.salary + e.reinvested_relief + e.refund;
                let targets = e.into.as_ref().map_or(basis.order, std::slice::from_ref);
                let mut cash = Money::from_cents(personal + e.additional);
                let mut allocation = MonthRow::default();
                if let Some(weights) = self.weights.filter(|_| e.into.is_none() && e.payer == Payer::Me) {
                    let original = cash;
                    let mut left = 100;
                    let mut unassigned = original;
                    for (account, weight) in [Account::Fhsa, Account::Rrsp, Account::Tfsa].into_iter().zip(weights) {
                        if weight == 0 { continue; }
                        let slice = if weight == left { unassigned } else { Money::from_cents(percent(original.cents(),weight)).min(unassigned) };
                        left -= weight;
                        unassigned = unassigned - slice;
                        let (mut part, excess) = allocate(&mut room,&[account],e.payer,slice,basis.reserve,basis.assumptions.tfsa_eligible);
                        part.non_reg = Money::ZERO;
                        allocation.add_deposits(&part);
                        cash = cash - (slice-excess);
                    }
                }
                let (mut rest, overflow) = allocate(&mut room,targets,e.payer,cash,basis.reserve,basis.assumptions.tfsa_eligible);
                if self.keep_overflow { e.unallocated = overflow.cents(); rest.non_reg = rest.non_reg-overflow; }
                allocation.add_deposits(&rest);
                e.remaining_room = room;
                e.overflow = overflow;
                if e.payroll {
                    e.before_tax = allocation.rrsp + allocation.rrsp_employer + allocation.fhsa;
                }
                let mut eligible_rrsp = allocation.rrsp;
                if e.date <= crate::room::rrsp_deadline(year) {
                    let early = previous.min(allocation.rrsp + allocation.rrsp_employer);
                    previous = previous - early;
                    eligible_rrsp = eligible_rrsp - early.min(eligible_rrsp);
                }
                if e.additional == 0 && e.payer == Payer::Me {
                    rrsp += eligible_rrsp.cents();
                    fhsa += allocation.fhsa.cents();
                    funding += personal;
                }
                e.allocation = allocation;
            }
            (events, rrsp.min(basis.claim.rrsp_cents.unwrap_or(i64::MAX)), fhsa.min(basis.claim.fhsa_cents.unwrap_or(i64::MAX)), funding)
        };

        let mut result = Outcome { policy: self.policy, ..Outcome::default() };
        let mut funding = 0;
        for _ in 0..80 {
            let (_, rrsp, fhsa, gross) = allocate_schedule(funding, self.policy != Policy::Baseline);
            result.basis = gross;
            let requested = match self.policy {
                Policy::Off => 0,
                Policy::Manual => self.approved_per_pay.unwrap_or(0) * pays,
                _ => {
                    result.requested_rrsp = rrsp;
                    result.requested_fhsa = fhsa;
                    if denom == 0 || pays == 0 { 0 } else {
                        (Money::from_cents(tax(rrsp + fhsa)).mul_ratio(1.into(), denom.into()).cents()) * pays
                    }
                }
            };
            result.relief = if pays == 0 || matches!(self.authorization.as_str(), "denied" | "expired") {
                0
            } else {
                let approved = if self.authorization == "approved" { self.approved_per_pay.map(|v| v * pays) } else { None };
                approved.filter(|_| self.policy != Policy::Off).unwrap_or(requested).min(self.withholding_per_pay.map_or(i64::MAX, |cap| cap * pays)).max(0)
            };
            if self.policy != Policy::Full || result.relief == funding {
                result.converged = true;
                break;
            }
            funding = result.relief;
        }
        result.events = allocate_schedule(result.relief, true).0;
        result.spending_per_pay = self.net_per_pay.filter(|_| !dates.is_empty()).map(|net| {
            let spent: i64 = result.events.iter().map(|e| e.relief - percent(e.relief, self.relief_percent)).sum();
            net - self.other_payroll + (spent - result.events.iter().map(|e| e.salary).sum::<i64>()) / dates.len() as i64
        });
        if let (Some(now),Some(prior_net),Some(prior_save),Some(prior_pays)) =
            (result.spending_per_pay,self.prior_take_home,self.prior_savings,self.prior_pays) {
            let change = now * yearly_pays - (prior_net - prior_save) * i64::from(prior_pays);
            result.spending_change_monthly = Some(Money::from_cents(change).mul_ratio(1.into(),12.into()).cents());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    fn date(month: u32, day: u32) -> NaiveDate { NaiveDate::from_ymd_opt(2027,month,day).unwrap() }
    fn run(c: &Calendar,reserve: i64,cutoff: NaiveDate,claim: Claim) -> Outcome {
        let a = Assumptions { tfsa_eligible:true,fhsa_open:true,ontario_year:Some(2027), gross_income:Money::from_cents(19_000_000),
            marginal_tax_rate:Decimal::ZERO, new_tfsa_room:Money::ZERO, fhsa_annual_limit:Money::ZERO,
            fhsa_lifetime_limit:Money::from_cents(4_000_000), rrsp_room_pct:Decimal::ZERO,rrsp_annual_cap:Money::ZERO,
            employer_dcpp_annual:Money::ZERO,brackets:None,ontario_index_pct:Decimal::ZERO,rrsp_earned_override:None };
        c.project(2027,cutoff,Basis {room: Room {tfsa:Money::from_cents(3_481_400),
            fhsa_yearly:Money::from_cents(1_300_000),fhsa_lifetime:Money::from_cents(2_100_000),rrsp:Money::from_cents(5_253_043)},
            reserve:Money::from_cents(reserve),previous_return_capacity:Money::ZERO,order:&[Account::Fhsa,Account::Rrsp,Account::Tfsa],claim,assumptions:&a,other:vec![]})
    }

    fn fixture() -> Calendar {
        Calendar {first_pay:Some(date(1,12)),per_pay:150_000,refund_date:Some(date(4,15)),refund_cents:1_119_328,
            refund_percent:100,relief_percent:100,net_per_pay:Some(400_000),..Default::default()}
    }
    #[test]
    fn dated_policy_fixture_and_reserve() {
        let start = date(1,1).pred_opt().unwrap();
        for (reserve,maximum) in [(0,6_553_043),(1_520_000,5_033_043)] {
            for (policy,requested) in [(Policy::Baseline,3_900_000),(Policy::BaselineRefund,5_019_328),(Policy::Full,maximum)] {
                let c = Calendar {policy,..fixture()};
                let o = run(&c,reserve,start,Claim::default());
                assert!(o.converged);
                assert_eq!(o.requested_rrsp + o.requested_fhsa,requested);
                assert_eq!(o.events.len(),27);
                assert_eq!(o.events.last().unwrap().date,date(12,28));
                assert_eq!(o.events.iter().map(|e|e.allocation.total().cents()).sum::<i64>(),5_019_328 + o.relief);
                assert_eq!(o.spending_per_pay,Some(250_000));
                assert!(o.events.iter().all(|e|e.refund==0 || e.date==date(4,15)));
            }
        }
    }

    #[test]
    fn percentages_and_cash_preserve_every_cent_after_caps() {
        let c = Calendar {frequency:Frequency::Custom,custom_dates:vec![date(12,30)],per_pay:20_000_003,
            policy:Policy::Off,weights:Some([10,40,50]),keep_overflow:true,..Default::default()};
        let outcome=run(&c,0,date(1,1),Claim::default());
        let e=&outcome.events[0];
        assert_eq!(e.allocation.total().cents() + e.unallocated,e.salary);
        assert_eq!(e.allocation.non_reg,Money::ZERO);
        assert_eq!(e.allocation.fhsa.cents(),1_300_000);
        assert!(e.unallocated > 0);
    }

    #[test]
    fn cutoff_deferral_and_actual_withholding_cap() {
        let cutoff = date(1,12);
        let mut c = Calendar {policy:Policy::Manual,approved_per_pay:Some(10_000),withholding_per_pay:Some(6_000),effective:Some(date(12,1)),..fixture()};
        assert_eq!(run(&c,0,cutoff,Claim::default()).relief,12_000);
        c.policy = Policy::Off;
        assert_eq!(run(&c,0,cutoff,Claim::default()).relief,0);
        c.policy = Policy::BaselineRefund;
        c.refund_date = Some(NaiveDate::from_ymd_opt(2028,4,15).unwrap());
        let o = run(&c,0,cutoff,Claim{rrsp_cents:Some(0),fhsa_cents:Some(0)});
        assert!(o.events.iter().all(|e| e.date > cutoff && e.refund == 0));
        assert_eq!((o.requested_fhsa,o.requested_rrsp,o.relief),(0,0,0));
        c.first_pay=Some(date(1,1));
        assert_eq!(c.paydays(2027).len(),27);

        let full = Calendar { t_factor: Some(50), t_coverage_full: true, effective: Some(date(7, 1)), other_payroll: 5_000, ..fixture() };
        let half = run(&full, 0, date(1, 1).pred_opt().unwrap(), Claim::default());
        assert_eq!(half.spending_per_pay, Some(245_000));
        assert!(half.relief > 0);
    }
}
