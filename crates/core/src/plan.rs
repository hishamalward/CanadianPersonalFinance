//! The contribution plan as a timeline. Jobs, deposits and claims go in; room month by month, each year's refund
//! and a value projection come out. Real deposits from the ledger and planned ones share the one timeline:
//! months before `planned_from` use the ledger, later months use the plan.
//!
//! Rules encoded here:
//! - RRSP room is one pool. Every deposit draws on it the month it lands; new room is added each January.
//! - An RRSP deposit can be claimed on the return of its contribution period (through the next first-60-day deadline) or any later one,
//!   in any portion, up to that year's deduction limit. FHSA deposits can be held for a later year the same way.
//! - A deposit paid in before tax is income of the year it lands with no tax taken off, so a year's refund is the
//!   tax on what was claimed less the tax on what came in untaxed.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use crate::calendar::{Basis, Calendar, Event, Outcome};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::room::{floor0, tax_saved, Assumptions, Bucket, Flow, Room};
use crate::Money;

/// A year and month, written "2027-01".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Ym(pub i32, pub u32);

impl TryFrom<String> for Ym {
    type Error = String;
    fn try_from(s: String) -> Result<Ym, String> {
        let parsed = s.split_once('-').and_then(|(y, m)| Some(Ym(y.parse().ok()?, m.parse().ok()?)));
        parsed.filter(|ym| (2000..=2100).contains(&ym.0) && (1..=12).contains(&ym.1)).ok_or_else(|| format!("{s} is not a month like 2027-01"))
    }
}

impl From<Ym> for String {
    fn from(ym: Ym) -> String {
        format!("{:04}-{:02}", ym.0, ym.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Account {
    #[serde(rename = "RRSP")]
    Rrsp,
    #[serde(rename = "FHSA")]
    Fhsa,
    #[serde(rename = "TFSA")]
    Tfsa,
    #[serde(rename = "NON_REG")]
    NonReg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Payer {
    Me,
    Employer,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Amount {
    Fixed { cents: i64 },
    /// A share of the salary of the job held that month; `pct` is a fraction. Yearly for a lump, a twelfth each month otherwise.
    Salary { pct: Decimal },
    /// The latest refund worked out. Only for a lump.
    Refund,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum When {
    Paycheque,
    Monthly,
    Once { at: Ym },
    Yearly { month: u32 },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub name: String,
    pub from: Option<Ym>,
    pub to: Option<Ym>,
    pub salary_cents: i64,
    pub pay_periods: u32,
    /// Yearly pension contributions, yours plus the employer's: the pension adjustment.
    pub pension_cents: i64,
    pub pension_adjustment_cents: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deposit {
    #[serde(default)]
    pub day: Option<u32>,
    #[serde(default)]
    pub prior_salary: bool,
    pub label: String,
    pub payer: Payer,
    pub amount: Amount,
    pub when: When,
    /// One account, or `None` for the accounts in the fill order.
    #[serde(default)]
    pub into: Option<Account>,
    /// Paid in straight from payroll with no tax taken off.
    #[serde(default)]
    pub before_tax: bool,
    #[serde(default)]
    pub from: Option<Ym>,
    #[serde(default)]
    pub to: Option<Ym>,
}

/// How much to deduct on one year's return. `None` claims everything allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Claim {
    pub rrsp_cents: Option<i64>,
    pub fhsa_cents: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarlyElection { #[default] All, Employer, None }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedYear {
    pub rrsp_ded_cents: Option<i64>,
    pub fhsa_ded_cents: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomOverride {
    pub rrsp_cents: Option<i64>,
    pub fhsa_cents: Option<i64>,
    pub tfsa_cents: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scenario {
    pub nonresident_years: std::collections::BTreeSet<i32>,
    /// Already deposited when opening room was measured.
    pub opening_unclaimed_rrsp: i64,
    pub opening_unclaimed_fhsa: i64,
    pub opening_deduction_limit: Option<i64>,
    /// Choose which first-60-day receipts to offer to the previous return.
    pub early_rrsp: BTreeMap<i32, EarlyElection>,
    pub jobs: Vec<Job>,
    pub deposits: Vec<Deposit>,
    /// Registered accounts in the order they are filled. What they have no room for goes to the non-registered account.
    pub order: Vec<Account>,
    pub claims: BTreeMap<i32, Claim>,
    pub calendars: BTreeMap<i32, Calendar>,
    pub closed_years: BTreeMap<i32, ClosedYear>,
    pub room_overrides: BTreeMap<i32, RoomOverride>,
    /// Annual inflation rate % applied to Ontario T4127 tax parameters after 2027.
    pub tax_index_pct: Option<Decimal>,
    /// Room to leave available at year end for a future employer RRSP deposit.
    pub rrsp_reserve_cents: BTreeMap<i32, i64>,
    pub reserve_expected_employer: std::collections::BTreeSet<i32>,
    /// Assumed growth a year, a fraction.
    pub growth: Decimal,
    /// The years the plan covers. Blank is this year to two years on; a year before this one gives it a target to be measured against.
    pub first_year: Option<i32>,
    pub last_year: Option<i32>,
}

const MAX_CENTS: i64 = 10_000_000_000;

/// Allocate an annual integer amount across months without losing residual cents.
pub fn monthly_share(annual: Money, month: u32) -> Money {
    let cents = annual.cents();
    Money::from_cents(cents/12 + i64::from(i64::from(month) <= cents%12))
}

impl Scenario {
    /// Refuses a plan that makes no sense, with a sentence the user can act on.
    pub fn check(&self) -> Result<(), String> {
        let money = |c: i64, what: &str| if (0..=MAX_CENTS).contains(&c) { Ok(()) } else { Err(format!("{what} must be zero or more.")) };
        let span = |from: Option<Ym>, to: Option<Ym>, what: &str| if from.zip(to).is_some_and(|(f, t)| f > t) { Err(format!("{what} ends before it starts.")) } else { Ok(()) };
        if self.jobs.len() > 20 || self.deposits.len() > 50 || self.claims.len() > 50 {
            return Err("That is more jobs, deposits or claims than a plan can hold.".into());
        }
        money(self.opening_unclaimed_rrsp, "Previously unclaimed RRSP deposits")?;
        money(self.opening_unclaimed_fhsa, "Previously unclaimed FHSA deposits")?;
        money(self.opening_deduction_limit.unwrap_or(0), "Opening RRSP deduction limit")?;
        for j in &self.jobs {
            money(j.salary_cents, "A salary")?;
            money(j.pension_adjustment_cents.unwrap_or(0), "Pension adjustment")?;
            money(j.pension_cents, "Pension contributions")?;
            span(j.from, j.to, "A job")?;
            if !(1..=52).contains(&j.pay_periods) || j.name.len() > 60 {
                return Err("A job needs a short name and 1 to 52 paycheques a year.".into());
            }
        }
        for d in &self.deposits {
            if d.day.is_some_and(|n| !(1..=31).contains(&n)) { return Err("Choose a payment day between 1 and 31.".into()); }
            span(d.from, d.to, "A deposit")?;
            if d.label.trim().is_empty() || d.label.len() > 60 {
                return Err("Each deposit needs a short name.".into());
            }
            match (&d.amount, &d.when) {
                (Amount::Fixed { cents }, _) => money(*cents, "A deposit")?,
                (Amount::Salary { pct }, _) if pct.is_sign_negative() || *pct > Decimal::ONE => return Err("A share of salary must be between 0% and 100%.".into()),
                (Amount::Refund, When::Paycheque | When::Monthly) => return Err("A refund arrives once a year, so it needs a month.".into()),
                _ => {}
            }
            if matches!(d.when, When::Yearly { month } if !(1..=12).contains(&month)) {
                return Err("A yearly deposit needs a month from 1 to 12.".into());
            }
        }
        let mut order = self.order.clone();
        order.dedup();
        if order.len() != self.order.len() || self.order.len() > 3 || self.order.contains(&Account::NonReg) || (0..self.order.len()).any(|i| self.order[i + 1..].contains(&self.order[i])) {
            return Err("The fill order names RRSP, FHSA and TFSA at most once each.".into());
        }
        for (&year, calendar) in &self.calendars { calendar.check(year)?; }
        for (year, closed) in &self.closed_years {
            if !(2009..=2100).contains(year) { return Err("A closed year is out of range.".into()); }
            money(closed.rrsp_ded_cents.unwrap_or(0), "Final RRSP deduction")?;
            money(closed.fhsa_ded_cents.unwrap_or(0), "Final FHSA deduction")?;
        }
        for (year, ov) in &self.room_overrides {
            if !(2009..=2100).contains(year) { return Err("A room override year is out of range.".into()); }
            if [ov.rrsp_cents, ov.fhsa_cents, ov.tfsa_cents].into_iter().flatten().any(|c| !(-MAX_CENTS..=MAX_CENTS).contains(&c)) {
                return Err("Check the verified CRA opening room amounts.".into());
            }
        }
        if let Some(pct) = self.tax_index_pct {
            if pct.is_sign_negative() || pct > Decimal::from(20) {
                return Err("Tax bracket inflation indexation must be between 0% and 20%.".into());
            }
        }
        for (year, reserve) in &self.rrsp_reserve_cents {
            money(*reserve, "The RRSP reserve")?;
            if !(2009..=2100).contains(year) {
                return Err("The RRSP reserve needs a valid planning year.".into());
            }
        }
        for (year, c) in &self.claims {
            money(c.rrsp_cents.unwrap_or(0), "A claim")?;
            money(c.fhsa_cents.unwrap_or(0), "A claim")?;
            if !(2009..=2100).contains(year) {
                return Err("A claim is for an unknown year.".into());
            }
        }
        if [self.first_year, self.last_year].iter().flatten().any(|y| !(2009..=2100).contains(y)) || self.first_year.zip(self.last_year).is_some_and(|(a, b)| a > b) {
            return Err("The plan's years must run from an earlier year to a later one.".into());
        }
        if self.growth < Decimal::new(-5, 1) || self.growth > Decimal::new(5, 1) {
            return Err("Growth must be between -50% and 50% a year.".into());
        }
        Ok(())
    }

    /// The job held in a month: the first one whose dates cover it.
    pub fn job_at(&self, at: Ym) -> Option<&Job> {
        self.jobs.iter().find(|j| j.from.is_none_or(|f| f <= at) && j.to.is_none_or(|t| at <= t))
    }

    /// Salary and pension contributions over a calendar year, a twelfth for each month a job is held.
    pub fn year_income(&self, year: i32) -> (Money, Money) {
        (1..=12).filter_map(|month| self.job_at(Ym(year,month)).map(|job|(month,job)))
            .fold((Money::ZERO,Money::ZERO), |(salary,pension),(month,job)| (
                salary + monthly_share(Money::from_cents(job.salary_cents),month),
                pension + monthly_share(Money::from_cents(job.pension_adjustment_cents.unwrap_or(job.pension_cents)),month)))
    }
}

impl Deposit {
    /// What this deposit puts in during one month, if anything.
    fn due(&self, at: Ym, job: Option<&Job>, previous_salary: Money, refund: Money) -> Option<Money> {
        if self.from.is_some_and(|f| at < f) || self.to.is_some_and(|t| at > t) {
            return None;
        }
        let lump = match self.when {
            When::Once { at: when } => (when == at).then_some(true)?,
            When::Yearly { month } => (month == at.1).then_some(true)?,
            _ => false,
        };
        let amount = match &self.amount {
            Amount::Fixed { cents } if self.when == When::Paycheque => monthly_share(Money::from_cents(*cents * i64::from(job?.pay_periods)),at.1),
            Amount::Fixed { cents } => Money::from_cents(*cents),
            Amount::Salary { pct } => {
                let annual = (if self.prior_salary { previous_salary } else { Money::from_cents(job?.salary_cents) }).mul_ratio(*pct,Decimal::ONE);
                if lump { annual } else { monthly_share(annual,at.1) }
            },
            Amount::Refund => lump.then_some(refund)?,
        };
        (amount > Money::ZERO).then_some(amount)
    }
}

/// One month on the timeline: what went into each account and the room left afterwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct MonthRow {
    pub year: i32,
    pub month: u32,
    /// From the plan, not the ledger.
    pub planned: bool,
    pub fhsa: Money,
    pub rrsp: Money,
    pub rrsp_employer: Money,
    pub tfsa: Money,
    pub non_reg: Money,
    /// Below zero is an over-contribution.
    pub rrsp_room: Money,
    pub tfsa_room: Money,
    pub fhsa_room: Money,
}

impl MonthRow {
    pub(crate) fn add_deposits(&mut self, other: &MonthRow) {
        self.fhsa += other.fhsa;
        self.rrsp += other.rrsp;
        self.rrsp_employer += other.rrsp_employer;
        self.tfsa += other.tfsa;
        self.non_reg += other.non_reg;
    }

    pub fn total(&self) -> Money {
        self.fhsa + self.rrsp + self.rrsp_employer + self.tfsa + self.non_reg
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct YearRow {
    pub year: i32,
    /// How many of its months come from the plan: 0 is all real, 12 all projected.
    pub planned_months: u32,
    pub fhsa: Money,
    pub rrsp: Money,
    pub rrsp_employer: Money,
    pub tfsa: Money,
    pub non_reg: Money,
    /// Meant for a registered account, but there was no room.
    pub spilled: Money,
    /// Came in with no tax taken off.
    pub before_tax: Money,
    pub income: Money,
    pub payroll_relief: Money,
    pub fhsa_transfers: Money,
    /// The most that can be deducted on this year's return, and what the plan deducts.
    pub claimable_rrsp: Money,
    pub claim_rrsp: Money,
    pub claimable_fhsa: Money,
    pub claim_fhsa: Money,
    /// Deposited but not yet deducted, waiting for a later year.
    pub carried_rrsp: Money,
    pub carried_fhsa: Money,
    /// Negative is tax to pay.
    pub refund: Money,
    /// Room on January 1 and after December.
    pub start: Room,
    pub end: Room,
    pub rrsp_reserve: Money,
    pub rrsp_low: Money,
    pub rrsp_low_month: u32,
}

pub struct Timeline {
    pub calendars: BTreeMap<i32, Outcome>,
    pub forecast: Vec<MonthRow>,
    /// Every month from January of the starting year to December of the year after `until`.
    pub months: Vec<MonthRow>,
    /// The starting year to `until`.
    pub years: Vec<YearRow>,
}

pub struct Inputs<'a> {
    pub base_year: i32,
    pub opening: Room,
    pub flows: &'a [Flow],
    pub scenario: &'a Scenario,
    pub assume: &'a dyn Fn(i32) -> Assumptions,
    /// The first month taken from the plan.
    pub planned_from: Ym,
    pub until: i32,
}

/// A year's refund: tax saved by what is claimed, less tax on what came in untaxed. Negative is tax to pay.
pub fn refund(a: &Assumptions, claimed: Money, untaxed: Money) -> Money {
    if let Some(year) = a.ontario_year {
        return crate::income_tax::ontario_indexed(year, a.gross_income, Money::ZERO, Money::ZERO, a.ontario_index_pct)
            - crate::income_tax::ontario_indexed(year, a.gross_income, untaxed, claimed, a.ontario_index_pct);
    }
    // Tax on the top `slice` of `income`.
    let top = |income: Money, slice: Money| -> Money {
        match a.brackets.filter(|_| income > Money::ZERO) {
            Some(table) => tax_saved(income, slice, table).iter().map(|(amount, rate)| amount.mul_ratio(*rate, Decimal::ONE)).sum(),
            None => slice.mul_ratio(a.marginal_tax_rate, Decimal::ONE),
        }
    };
    let net = claimed - untaxed;
    if net >= Money::ZERO {
        top(a.gross_income, net)
    } else {
        -top(a.gross_income - net, -net)
    }
}

pub(crate) fn allocate(room: &mut Room, targets: &[Account], payer: Payer, mut cash: Money, reserve: Money, tfsa_eligible: bool) -> (MonthRow, Money) {
    let mut row = MonthRow::default();
    for account in targets {
        let take = match account {
            Account::Fhsa => cash.min(floor0(room.fhsa_yearly.min(room.fhsa_lifetime))),
            Account::Tfsa if tfsa_eligible => cash.min(floor0(room.tfsa)),
            Account::Tfsa => Money::ZERO,
            // The employer pays in whether or not there is room; that is how an over-contribution shows up.
            Account::Rrsp if payer == Payer::Employer => cash,
            Account::Rrsp => cash.min(floor0(room.rrsp - reserve)),
            Account::NonReg => cash,
        };
        cash = cash - take;
        match account {
            Account::Fhsa => (row.fhsa, room.fhsa_yearly, room.fhsa_lifetime) = (row.fhsa + take, room.fhsa_yearly - take, room.fhsa_lifetime - take),
            Account::Tfsa => (row.tfsa, room.tfsa) = (row.tfsa + take, room.tfsa - take),
            Account::Rrsp if payer == Payer::Employer => (row.rrsp_employer, room.rrsp) = (row.rrsp_employer + take, room.rrsp - take),
            Account::Rrsp => (row.rrsp, room.rrsp) = (row.rrsp + take, room.rrsp - take),
            Account::NonReg => row.non_reg += take,
        }
    }
    row.non_reg += cash;
    (row, cash)
}

pub fn simulate(i: &Inputs) -> Timeline {
    let first = NaiveDate::from_ymd_opt(i.planned_from.0, i.planned_from.1, 1).unwrap();
    simulate_as_of(i, first.pred_opt().unwrap())
}

pub fn simulate_as_of(i: &Inputs, cutoff: NaiveDate) -> Timeline {
    let mut settlement = BTreeMap::new();
    let linked = i.scenario.calendars.values().filter(|c| c.use_filing_refund).count();
    for pass in 0..=linked {
        let t = project_timeline(i,cutoff,&settlement);
        let next: BTreeMap<_,_> = t.years.iter().map(|r| (r.year,r.refund.cents().max(0))).collect();
        if pass == linked || next == settlement { return t }
        settlement = next;
    }
    unreachable!()
}

fn project_timeline(i: &Inputs, cutoff: NaiveDate, settlement: &BTreeMap<i32,i64>) -> Timeline {
    let mut calendars = BTreeMap::new();
    let mut forecast = Vec::new();
    let s = i.scenario;
    let mut room = i.opening;
    // The deduction limit: room granted less what has been claimed. `closing_limit` is last year's, for the claim that closes in February.
    let mut limit = s.opening_deduction_limit.map(Money::from_cents).unwrap_or(i.opening.rrsp + Money::from_cents(s.opening_unclaimed_rrsp));
    let mut closing_limit = limit;
    let (mut unclaimed_rrsp, mut unclaimed_fhsa) = (Money::from_cents(s.opening_unclaimed_rrsp), Money::from_cents(s.opening_unclaimed_fhsa));
    // RRSP deposits of the tax year still open, and of the one that closes this February.
    let (mut window, mut window_prev) = (Money::ZERO, Money::ZERO);
    let (mut last_refund, mut tfsa_back) = (Money::ZERO, Money::ZERO);
    let (mut months, mut years) = (Vec::<MonthRow>::new(), Vec::<YearRow>::new());

    for year in i.base_year..=i.until + 1 {
        if year > i.base_year {
            let prev = (i.assume)(year - 1);
            room.tfsa = room.tfsa + tfsa_back + prev.new_tfsa_room;
            tfsa_back = Money::ZERO;
            room.fhsa_lifetime = floor0(room.fhsa_lifetime);
            room.fhsa_yearly = (prev.fhsa_annual_limit + floor0(room.fhsa_yearly).min(prev.fhsa_annual_limit)).min(room.fhsa_lifetime);
            if !(i.assume)(year).fhsa_open { room.fhsa_yearly = Money::ZERO; }
            let new = prev.rrsp_earned().1;
            closing_limit = limit;
            (room.rrsp, limit) = (room.rrsp + new, limit + new);
            (window_prev, window) = (window, Money::ZERO);
            if let Some(ov) = s.room_overrides.get(&year) {
                if let Some(v) = ov.rrsp_cents {
                    let next_rrsp = Money::from_cents(v);
                    limit += next_rrsp - room.rrsp;
                    room.rrsp = next_rrsp;
                }
                if let Some(v) = ov.fhsa_cents { room.fhsa_yearly = Money::from_cents(v); }
                if let Some(v) = ov.tfsa_cents { room.tfsa = Money::from_cents(v); }
            }
        }
        let year_closed = s.closed_years.contains_key(&year);
        let year_cutoff = if year_closed { NaiveDate::from_ymd_opt(year, 12, 31).unwrap() } else { cutoff };
        let mut y = YearRow { year, start: room, rrsp_low: room.rrsp, rrsp_low_month: 1, income: (i.assume)(year).gross_income, ..Default::default() };

        let reserve = if s.reserve_expected_employer.contains(&year) {
            let deadline = crate::room::rrsp_deadline(year+1);
            (1..=deadline.month()).map(|month| {
                let at = Ym(year+1,month);
                s.deposits.iter().filter(|d| d.payer==Payer::Employer && d.into==Some(Account::Rrsp)
                    && (month < deadline.month() || d.day.is_some_and(|day| day <= deadline.day())))
                    .filter_map(|d| d.due(at,s.job_at(at),y.income,Money::ZERO)).sum::<Money>()
            }).sum()
        } else { Money::from_cents(s.rrsp_reserve_cents.get(&year).copied().unwrap_or(0)) };
        y.rrsp_reserve = reserve;
        let calendar = s.calendars.get(&year);
        let previous_salary = (i.assume)(year-1).gross_income;
        if let Some(c) = calendar {
            // Posted deposits through the cutoff have first claim on statutory room.
            let mut available = room;
            let mut already = Claim::default();
            for f in i.flows.iter().filter(|f| f.deposit && f.year == year && Ym(year, f.month) < i.planned_from) {
                match f.bucket {
                    Bucket::Rrsp | Bucket::RrspEmployer => {
                        available.rrsp = available.rrsp - f.amount;
                        *already.rrsp_cents.get_or_insert(0) += f.amount.cents();
                    }
                    Bucket::Fhsa => {
                        available.fhsa_yearly = available.fhsa_yearly - f.amount;
                        available.fhsa_lifetime = available.fhsa_lifetime - f.amount;
                        if !f.fhsa_transfer { *already.fhsa_cents.get_or_insert(0) += f.amount.cents(); }
                    }
                    Bucket::Tfsa => available.tfsa = available.tfsa - f.amount,
                    _ => {}
                }
            }
            let mut other = Vec::new();
            let mut posted_employer: Vec<_> = i.flows.iter().filter(|f| f.deposit && f.year == year && f.bucket == Bucket::RrspEmployer && Ym(year,f.month) < i.planned_from).collect();
            for month in 1..=12 {
                let at = Ym(year, month);
                let date = if month == 12 { NaiveDate::from_ymd_opt(year, 12, 31).unwrap() }
                    else { NaiveDate::from_ymd_opt(year, month + 1, 1).unwrap().pred_opt().unwrap() };
                for d in &s.deposits {
                    let date = d.day.and_then(|n| date.with_day(n.min(date.day()))).unwrap_or(date);
                    if d.payer == Payer::Me && (matches!(d.when, When::Paycheque) || matches!(d.amount, Amount::Refund)) { continue }
                    if let Some(cash) = d.due(at, s.job_at(at), previous_salary, last_refund) {
                        if d.payer == Payer::Employer && d.into == Some(Account::Rrsp) {
                            if let Some(index) = posted_employer.iter().position(|f| f.month == month && f.amount == cash) {
                                posted_employer.remove(index);
                                continue;
                            }
                        }
                        if date <= year_cutoff { continue; }
                        let mut event = Event::new(date, d.label.clone(), d.payer, d.into, d.before_tax);
                        event.additional = cash.cents();
                        other.push(event);
                    }
                }
            }
            let mut previous_return_capacity = Money::ZERO;
            if year > i.base_year && s.early_rrsp.get(&(year-1)).copied().unwrap_or_default() == EarlyElection::All {
                let intended = s.claims.get(&(year-1)).and_then(|c|c.rrsp_cents).map(Money::from_cents).unwrap_or(closing_limit);
                let capacity = floor0(intended.min(closing_limit) - unclaimed_rrsp - window_prev);
                let deadline = crate::room::rrsp_deadline(year);
                let posted: Money = i.flows.iter().filter(|f| f.year == year && f.deposit &&
                    matches!(f.bucket,Bucket::Rrsp|Bucket::RrspEmployer) && Ym(year,f.month) < i.planned_from &&
                    NaiveDate::from_ymd_opt(year,f.month,f.day).is_some_and(|d| d <= deadline)).map(|f|f.amount).sum();
                previous_return_capacity = floor0(capacity-posted);
                if let Some(amount) = &mut already.rrsp_cents { *amount -= capacity.min(posted).cents(); }
            }
            let mut claim = s.claims.get(&year).copied().unwrap_or_default();
            claim.rrsp_cents = claim.rrsp_cents.map(|limit| (limit - already.rrsp_cents.unwrap_or(0)).max(0));
            claim.fhsa_cents = claim.fhsa_cents.map(|limit| (limit - already.fhsa_cents.unwrap_or(0)).max(0));
            let mut config = c.clone();
            if config.use_filing_refund { config.refund_cents = settlement.get(&(year-1)).copied().unwrap_or(0); }
            let projection = config.project(year, year_cutoff, Basis { room: available, reserve, previous_return_capacity, order: &s.order, claim, assumptions: &(i.assume)(year), other });
            y.payroll_relief = Money::from_cents(projection.relief + if year <= cutoff.year() { c.actual_relief } else { 0 });
            calendars.insert(year, projection);
        }
        for month in 1..=12 {
            let at = Ym(year, month);
            let mut row = MonthRow { year, month, planned: !year_closed && at >= i.planned_from, ..Default::default() };
            let mut untaxed = Money::ZERO;
            if row.planned {
                y.planned_months += 1;
                let job = s.job_at(at);
                for d in s.deposits.iter().filter(|_| calendar.is_none()) {
                    let Some(cash) = d.due(at, job, previous_salary, last_refund) else { continue };
                    let targets = d.into.as_ref().map_or(&s.order[..], std::slice::from_ref);
                    let (allocation, spilled) = allocate(&mut room, targets, d.payer, cash, reserve, (i.assume)(year).tfsa_eligible);
                    row.add_deposits(&allocation);
                    y.spilled += spilled;
                    if d.before_tax { untaxed += allocation.rrsp + allocation.rrsp_employer + allocation.fhsa; }
                }
            } else {
                for f in i.flows.iter().filter(|f| f.year == year && f.month == month) {
                    match (f.deposit, f.bucket) {
                        (true, Bucket::Tfsa) => row.tfsa += f.amount,
                        (true, Bucket::Fhsa) => row.fhsa += f.amount,
                        (true, Bucket::Rrsp) => row.rrsp += f.amount,
                        (true, Bucket::RrspEmployer) => row.rrsp_employer += f.amount,
                        (true, Bucket::NonSheltered) => row.non_reg += f.amount,
                        (false, Bucket::Tfsa) => tfsa_back += f.amount,
                        _ => {}
                    }
                    if f.fhsa_transfer { y.fhsa_transfers += f.amount; }
                    if f.deposit && !f.fhsa_transfer && (f.bucket == Bucket::RrspEmployer || (f.untaxed && f.bucket == Bucket::Fhsa)) {
                        untaxed += f.amount;
                    }
                }
                room = Room { tfsa: room.tfsa - row.tfsa, fhsa_yearly: room.fhsa_yearly - row.fhsa, fhsa_lifetime: room.fhsa_lifetime - row.fhsa, rrsp: room.rrsp - row.rrsp - row.rrsp_employer };
            }

            let mut pending = MonthRow { year, month, planned: true, ..Default::default() };
            if let Some(projection) = calendars.get(&year) {
                for e in projection.events.iter().filter(|e| e.date.month() == month) {
                    pending.add_deposits(&e.allocation);
                    y.spilled += e.overflow - Money::from_cents(e.unallocated);
                    untaxed += e.before_tax;
                }
                row.add_deposits(&pending);
                room.fhsa_yearly = room.fhsa_yearly - pending.fhsa;
                room.fhsa_lifetime = room.fhsa_lifetime - pending.fhsa;
                room.tfsa = room.tfsa - pending.tfsa;
                room.rrsp = room.rrsp - pending.rrsp - pending.rrsp_employer;
            } else if row.planned {
                pending = row;
            }
            if row.planned || pending.total() > Money::ZERO { forecast.push(pending); }

            // A first-60-day receipt can support the previous return without debiting its room.
            let rrsp_in = row.rrsp + row.rrsp_employer;
            let mut prior = Money::ZERO;
            if year > i.base_year && month <= 3 {
                let deadline = crate::room::rrsp_deadline(year);
                let elect = |personal: Money, employer: Money| match s.early_rrsp.get(&(year-1)).copied().unwrap_or_default() {
                    EarlyElection::All => personal + employer,
                    EarlyElection::Employer => employer,
                    EarlyElection::None => Money::ZERO,
                };
                if month <= 2 { prior = elect(row.rrsp, row.rrsp_employer); }
                else {
                    if !row.planned {
                        for f in i.flows.iter().filter(|f| f.deposit && f.year == year && f.month == month && f.day <= deadline.day() && deadline.month() == month) {
                            prior += match f.bucket {
                                Bucket::Rrsp => elect(f.amount, Money::ZERO),
                                Bucket::RrspEmployer => elect(Money::ZERO, f.amount),
                                _ => Money::ZERO,
                            };
                        }
                    }
                    if let Some(cal) = calendars.get(&year) {
                        prior += cal.events.iter().filter(|e| e.date.month() == month && e.date <= deadline)
                            .map(|e| elect(e.allocation.rrsp, e.allocation.rrsp_employer)).sum::<Money>();
                    }
                }
            }
            window_prev += prior;
            window += rrsp_in - prior;
            (y.fhsa, y.rrsp, y.rrsp_employer, y.tfsa, y.non_reg, y.before_tax) = (y.fhsa + row.fhsa, y.rrsp + row.rrsp, y.rrsp_employer + row.rrsp_employer, y.tfsa + row.tfsa, y.non_reg + row.non_reg, y.before_tax + untaxed);
            (row.rrsp_room, row.tfsa_room, row.fhsa_room) = (room.rrsp, room.tfsa, room.fhsa_yearly);
            if room.rrsp < y.rrsp_low {
                (y.rrsp_low, y.rrsp_low_month) = (room.rrsp, month);
            }
            months.push(row);

// The receipt deadline closes last year's deduction window.
            if month == crate::room::rrsp_deadline(year).month() && year > i.base_year {
                let done = &mut years[(year - 1 - i.base_year) as usize];
                let claim = s.claims.get(&done.year).copied().unwrap_or_default();
                let closed = s.closed_years.get(&done.year).copied();
                let chosen = |want: Option<i64>, most: Money| want.map_or(most, |c| Money::from_cents(c).min(most));
                let (all_rrsp, all_fhsa) = (unclaimed_rrsp + window_prev, unclaimed_fhsa + done.fhsa - done.fhsa_transfers);
                done.claimable_rrsp = all_rrsp.min(floor0(closing_limit));
                done.claim_rrsp = chosen(closed.and_then(|c| c.rrsp_ded_cents).or(claim.rrsp_cents), done.claimable_rrsp);
                done.claimable_fhsa = all_fhsa;
                done.claim_fhsa = chosen(closed.and_then(|c| c.fhsa_ded_cents).or(claim.fhsa_cents), all_fhsa);
                (unclaimed_rrsp, unclaimed_fhsa) = (all_rrsp - done.claim_rrsp, all_fhsa - done.claim_fhsa);
                (done.carried_rrsp, done.carried_fhsa) = (unclaimed_rrsp, unclaimed_fhsa);
                limit = limit - done.claim_rrsp;
                let tax_config = s.calendars.get(&done.year);
                if let Some(benefit) = tax_config.and_then(|c| c.taxable_benefit) { done.before_tax = Money::from_cents(benefit); }
                let adjustment = Money::from_cents(tax_config.map_or(0, |c| c.tax_adjustment));
                let mut tax_a = (i.assume)(done.year);
                tax_a.gross_income += Money::from_cents(tax_config.map_or(0, |c| c.other_income));
                done.refund = adjustment + refund(&tax_a, done.claim_rrsp + done.claim_fhsa, done.before_tax) - done.payroll_relief;
                if let Some((withheld, liability)) = s.calendars.get(&done.year).and_then(|c| c.tax_withheld.zip(c.assessed_liability)) {
                    done.refund = Money::from_cents(withheld - liability);
                }
                if let Some(o) = calendars.get_mut(&done.year) {
                    let at = |cents| adjustment + refund(&tax_a,Money::from_cents(cents),done.before_tax) - done.payroll_relief;
                    let (mut low,mut high) = (0,(done.claimable_rrsp + done.claimable_fhsa).cents());
                    if at(high) >= Money::ZERO {
                        while low < high {
                            let mid = low + (high-low)/2;
                            if at(mid) >= Money::ZERO { high = mid; } else { low = mid+1; }
                        }
                        o.break_even = Some(low);
                    }
                    o.stress_settlement = s.calendars[&done.year].stress_deduction.map(|v| at(v.min((done.claimable_rrsp + done.claimable_fhsa).cents())).cents());
                }
                last_refund = floor0(done.refund);
            }
        }
        y.end = room;
        years.push(y);
    }
    years.pop();
    Timeline { months, years, calendars, forecast }
}

/// Value at the end of each month: last month's value grown by a twelfth of the yearly rate, plus that month's deposits.
pub fn project_value(start: Money, deposits: &[Money], yearly: Decimal) -> Vec<Money> {
    let mut value = start;
    deposits
        .iter()
        .map(|d| {
            value = value + value.mul_ratio(yearly, Decimal::from(12)) + *d;
            value
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Plan;

    fn m(dollars: i64) -> Money {
        Money::from_cents(dollars * 100)
    }

    /// 180,000 of income earns 32,400 of RRSP room; a flat 40% tax rate keeps the refunds easy to read.
    fn assume(_: i32) -> Assumptions {
        Assumptions {
            gross_income: m(180_000),
            marginal_tax_rate: "0.40".parse().unwrap(),
            new_tfsa_room: m(7_000),
            fhsa_annual_limit: m(8_000),
            fhsa_lifetime_limit: m(40_000),
            rrsp_room_pct: "0.18".parse().unwrap(),
            rrsp_annual_cap: m(35_390),
            employer_dcpp_annual: Money::ZERO,
            brackets: None, tfsa_eligible:true, fhsa_open:true, ontario_year: None,
            ontario_index_pct: Decimal::ZERO, rrsp_earned_override: None,
        }
    }

    const OPENING: Room = Room { tfsa: Money::from_cents(2_000_000), fhsa_yearly: Money::from_cents(800_000), fhsa_lifetime: Money::from_cents(1_600_000), rrsp: Money::from_cents(4_000_000) };

    fn flow(date: (i32, u32), bucket: Bucket, dollars: i64) -> Flow {
        Flow { year: date.0, month: date.1, day: 15, bucket, deposit: true, amount: m(dollars), untaxed: false, fhsa_transfer: false }
    }

    fn deposit(label: &str, payer: Payer, amount: Amount, when: When, into: Option<Account>) -> Deposit {
        Deposit { day:None, prior_salary:false, label: label.into(), payer, amount, when, into, before_tax: payer == Payer::Employer, from: None, to: None }
    }

    fn job(salary: i64, from: Option<Ym>, to: Option<Ym>) -> Job {
        Job { name: "Work".into(), from, to, salary_cents: salary * 100, pay_periods: 24, pension_cents: 0, pension_adjustment_cents: None }
    }

    /// 1,000 a paycheque in fill order, a 15% match every January and a 5,000 bonus in January 2028, both before tax.
    fn scenario() -> Scenario {
        Scenario {
            jobs: vec![job(180_000, None, None)],
            deposits: vec![
                deposit("Saving", Payer::Me, Amount::Fixed { cents: 100_000 }, When::Paycheque, None),
                deposit("Match", Payer::Employer, Amount::Salary { pct: "0.15".parse().unwrap() }, When::Yearly { month: 1 }, Some(Account::Rrsp)),
                deposit("Bonus", Payer::Employer, Amount::Fixed { cents: 500_000 }, When::Once { at: Ym(2028, 1) }, Some(Account::Rrsp)),
            ],
            order: vec![Account::Fhsa, Account::Rrsp, Account::Tfsa],
            ..Default::default()
        }
    }

    /// The ledger up to November 2026: the FHSA filled in March, last year's bonus paid into the RRSP in April, 6,000 of your own in June.
    fn ledger() -> Vec<Flow> {
        vec![flow((2026, 3), Bucket::Fhsa, 8_000), flow((2026, 4), Bucket::RrspEmployer, 4_000), flow((2026, 6), Bucket::Rrsp, 6_000)]
    }

    fn run(flows: &[Flow], s: &Scenario) -> Timeline {
        simulate(&Inputs { base_year: 2026, opening: OPENING, flows, scenario: s, assume: &assume, planned_from: Ym(2026, 12), until: 2028 })
    }

    fn month(t: &Timeline, year: i32, month: u32) -> MonthRow {
        *t.months.iter().find(|r| r.year == year && r.month == month).unwrap()
    }

    #[test]
    fn prior_return_election_changes_the_application_but_not_the_deposit() {
        let mut s = Scenario { order:vec![Account::Rrsp], ..Default::default() };
        s.calendars.insert(2027,Calendar { frequency:crate::calendar::Frequency::Custom,
            custom_dates:vec![NaiveDate::from_ymd_opt(2027,3,1).unwrap()],per_pay:125_000,..Default::default() });
        let early=run(&[],&s);
        assert_eq!(early.years[0].claim_rrsp.cents(),125_000);
        assert_eq!(early.calendars[&2027].requested_rrsp,0);
        s.early_rrsp.insert(2026,EarlyElection::None);
        let later=run(&[],&s);
        assert_eq!(later.calendars[&2027].requested_rrsp,125_000);
        assert_eq!(early.years[1].end.rrsp,later.years[1].end.rrsp);
    }

    #[test]
    fn an_employer_receipt_posted_early_replaces_one_pending_match() {
        let mut plan = Scenario::default();
        plan.deposits.push(deposit("Employer",Payer::Employer,Amount::Fixed{cents:150_000},When::Monthly,Some(Account::Rrsp)));
        plan.calendars.insert(2026,Calendar::default());
        let flows = [flow((2026,6),Bucket::RrspEmployer,1_500)];
        let i = Inputs {base_year:2026,opening:OPENING,flows:&flows,scenario:&plan,assume:&assume,planned_from:Ym(2026,7),until:2026};
        let t=simulate_as_of(&i,NaiveDate::from_ymd_opt(2026,6,16).unwrap());
        assert_eq!(month(&t,2026,6).rrsp_employer,m(1_500));
        assert_eq!(month(&t,2026,7).rrsp_employer,m(1_500));
        assert!(t.calendars[&2026].events.iter().all(|e|e.date.month()>6));
    }

    #[test]
    fn calendar_and_opening_room_match_worked_multi_year_example() {
        let mut s = Scenario { order:vec![Account::Fhsa,Account::Rrsp,Account::Tfsa], ..Default::default() };
        let mut calendar = Calendar {first_pay:NaiveDate::from_ymd_opt(2027,1,12),per_pay:150_000,
            refund_date:NaiveDate::from_ymd_opt(2027,4,15), use_filing_refund:true,refund_percent:100,relief_percent:100,..Default::default()};
        s.calendars.insert(2027,calendar.clone());
        s.early_rrsp.insert(2026,EarlyElection::None);
        s.early_rrsp.insert(2027,EarlyElection::Employer);
        s.reserve_expected_employer.insert(2027);
        s.deposits.push(deposit("Group RRSP",Payer::Employer,Amount::Fixed {cents:1_520_000},When::Once{at:Ym(2028,1)},Some(Account::Rrsp)));
        let a = |y:i32| Assumptions {gross_income:m(if y==2026 {132_000} else {190_000}),ontario_year:Some(y.min(2027)),
            new_tfsa_room:m(7_500), employer_dcpp_annual:Money::from_cents(if y==2026 {510_657} else {0}),rrsp_annual_cap:m(36_390), ontario_index_pct:Decimal::ZERO, rrsp_earned_override:None, ..assume(y)};
        let opening = Room {rrsp:m(53_084),fhsa_yearly:m(15_000),fhsa_lifetime:m(31_000),tfsa:m(27_314)};
        let flows=[flow((2026,5),Bucket::Rrsp,19_207),flow((2026,6),Bucket::Fhsa,10_000)];
        let run=|s: &Scenario| simulate(&Inputs{base_year:2026,opening,flows:&flows,scenario:s,assume:&a,planned_from:Ym(2027,1),until:2028});
        let t=run(&s);
        let y=t.years[1];
        assert_eq!((y.start.rrsp.cents(),y.start.fhsa_yearly.cents(),y.start.tfsa.cents()),(5_253_043,1_300_000,3_481_400));
        assert_eq!(t.years[0].refund.cents(),1_119_328);
        assert_eq!((y.claim_rrsp+y.claim_fhsa).cents(),6_553_043);
        assert_eq!(y.tfsa.cents(),1_748_695);
        assert_eq!(y.end.fhsa_lifetime,m(8_000));
        assert_eq!(month(&t,2028,1).rrsp_room,m(34_200));
        s.reserve_expected_employer.clear();
        s.early_rrsp.insert(2027,EarlyElection::None);
        calendar.policy=crate::calendar::Policy::Full;
        s.calendars.insert(2027,calendar);
        let t=run(&s);
        assert_eq!(month(&t,2028,1).rrsp_room,m(19_000));
        assert_eq!(t.years[1].tfsa.cents(),1_380_365);
    }

    #[test]
    fn year_end_reserve_redirects_only_planned_personal_deposits() {
        let mut s = scenario();
        s.rrsp_reserve_cents.insert(2026, 2_950_000);
        let timeline = run(&ledger(), &s);
        let december = month(&timeline, 2026, 12);
        assert_eq!(month(&timeline, 2026, 6).rrsp, m(6_000));
        assert_eq!((december.rrsp, december.tfsa, december.rrsp_room), (m(500), m(1_500), m(29_500)));
        assert_eq!(month(&timeline, 2027, 1).rrsp_employer, m(27_000));
    }

    #[test]
    fn real_deposits_then_planned_ones_draw_on_one_pool_of_room() {
        let t = run(&ledger(), &scenario());
        // 2026 is real up to November: the April bonus and June deposit leave 30,000. December's planned 2,000 finds the FHSA full and goes to the RRSP.
        assert_eq!((month(&t, 2026, 6).rrsp_room, month(&t, 2026, 6).planned, month(&t, 2026, 12).rrsp, month(&t, 2026, 12).rrsp_room), (m(30_000), false, m(2_000), m(28_000)));
        // January 2027: 32,400 of new room, 2,000 into the reopened FHSA, then the employer's 27,000.
        let jan = month(&t, 2027, 1);
        assert_eq!((jan.fhsa, jan.rrsp_employer, jan.rrsp_room, jan.fhsa_room, jan.tfsa_room), (m(2_000), m(27_000), m(33_400), m(6_000), m(27_000)));
        // The FHSA's last 8,000 of lifetime room is gone by April; from May the saving goes to the RRSP.
        let y = t.years[1];
        assert_eq!((y.fhsa, y.rrsp, y.rrsp_employer, y.end.fhsa_lifetime, y.end.rrsp, y.planned_months), (m(8_000), m(16_000), m(27_000), m(0), m(17_400), 12));
        // January 2028: the match and the bonus land together and leave the year's lowest point.
        assert_eq!((month(&t, 2028, 1).rrsp_employer, month(&t, 2028, 1).rrsp_room), (m(32_000), m(15_800)));
        assert_eq!((t.years.len(), t.years[0].planned_months, t.months.len()), (3, 1, 48));
    }

    #[test]
    fn a_january_deposit_can_be_claimed_for_either_year_in_any_portion() {
        // 2026's return: 12,000 from its own months plus January's 27,000, all within the 40,000 limit. The 4,000 April bonus
        // and the FHSA's 8,000 are claimed in the year they came in, so only the bonus is netted off.
        let t = run(&ledger(), &scenario());
        let y = t.years[0];
        assert_eq!((y.claimable_rrsp, y.claim_rrsp, y.claim_fhsa, y.before_tax, y.refund), (m(39_000), m(39_000), m(8_000), m(4_000), m(17_200)));
        // 2027: 52,000 could be claimed (16,000 of yours, then 36,000 landing in January and February 2028) but the limit left is 33,400.
        let y = t.years[1];
        assert_eq!((y.claimable_rrsp, y.claim_rrsp, y.carried_rrsp, y.before_tax, y.refund), (m(33_400), m(33_400), m(18_600), m(27_000), m(5_760)));

        // Claim only 20,000 for 2027: less back now, and 32,000 waits for 2028, whose limit is the larger for it.
        let mut s = scenario();
        s.claims.insert(2027, Claim { rrsp_cents: Some(2_000_000), fhsa_cents: None });
        let held = run(&ledger(), &s);
        assert_eq!((held.years[1].claim_rrsp, held.years[1].carried_rrsp, held.years[1].refund), (m(20_000), m(32_000), m(400)));
        assert_eq!(held.years[1].end, t.years[1].end, "a claim moves no money, so room is the same");

        // A before-tax deposit claimed in the year it lands neither earns nor costs anything: without the April bonus the refund is the same.
        let without: Vec<Flow> = ledger().into_iter().filter(|f| f.bucket != Bucket::RrspEmployer).collect();
        assert_eq!(run(&without, &scenario()).years[0].refund, m(17_200));
    }

    #[test]
    fn a_new_job_changes_income_and_what_a_share_of_salary_pays() {
        let mut s = Scenario { jobs: vec![job(120_000, None, Some(Ym(2027, 6))), job(180_000, Some(Ym(2027, 7)), None)], ..Default::default() };
        s.deposits = vec![deposit("Match", Payer::Employer, Amount::Salary { pct: "0.10".parse().unwrap() }, When::Monthly, Some(Account::Rrsp))];
        assert_eq!((s.year_income(2026).0, s.year_income(2027).0, s.year_income(2028).0), (m(120_000), m(150_000), m(180_000)));
        let t = run(&[], &s);
        assert_eq!((month(&t, 2027, 6).rrsp_employer, month(&t, 2027, 7).rrsp_employer), (m(1_000), m(1_500)));
        // A share of salary with no job that month pays nothing.
        s.jobs.remove(1);
        assert_eq!(month(&run(&[], &s), 2027, 7).total(), m(0));
    }

    #[test]
    fn saving_with_no_room_spills_to_non_registered_and_a_refund_can_be_put_to_work() {
        let mut s = scenario();
        s.deposits = vec![
            deposit("TFSA", Payer::Me, Amount::Fixed { cents: 1_000_000 }, When::Monthly, Some(Account::Tfsa)),
            deposit("Refund", Payer::Me, Amount::Refund, When::Yearly { month: 4 }, Some(Account::Rrsp)),
        ];
        let t = run(&ledger(), &s);
        // 20,000 of TFSA room in 2026: December takes 10,000. 2027 opens with 17,000: January 10,000, February 7,000 and 3,000 spilled.
        assert_eq!((month(&t, 2027, 2).tfsa, month(&t, 2027, 2).non_reg, month(&t, 2027, 3).non_reg, t.years[1].spilled), (m(7_000), m(3_000), m(10_000), m(103_000)));
        // 2026's return claims the 10,000 RRSP and 8,000 FHSA against the 4,000 bonus: 5,600 back, paid into the RRSP in April.
        assert_eq!((t.years[0].refund, month(&t, 2027, 4).rrsp), (m(5_600), m(5_600)));
    }

    #[test]
    fn the_timeline_agrees_with_the_yearly_room_rules() {
        // January and February receipts consume room in the year they land.
        let flows = vec![flow((2026, 5), Bucket::Rrsp, 5_000), flow((2026, 8), Bucket::Tfsa, 3_000), flow((2027, 1), Bucket::RrspEmployer, 3_000), flow((2027, 2), Bucket::Rrsp, 2_000), flow((2027, 6), Bucket::Rrsp, 1_000)];
        let t = simulate(&Inputs { base_year: 2026, opening: OPENING, flows: &flows, scenario: &Scenario::default(), assume: &assume, planned_from: Ym(2100, 1), until: 2027 });
        let yearly = Plan { base_year: 2026, opening: OPENING, flows: &flows, assume: &assume, tfsa_since: None, fhsa_since: None }.room(2027);
        let feb = month(&t, 2027, 2);
        assert_eq!((feb.rrsp_room, feb.tfsa_room, feb.fhsa_room), (yearly.rrsp - m(5_000), yearly.tfsa, yearly.fhsa_yearly));
        assert_eq!(feb.rrsp_room, m(62_400));
    }

    #[test]
    fn a_plan_that_makes_no_sense_is_refused_and_months_read_as_text() {
        assert!(scenario().check().is_ok());
        let broken = |change: fn(&mut Scenario)| {
            let mut s = scenario();
            change(&mut s);
            s.check().is_err()
        };
        assert!(broken(|s| s.order.push(Account::Fhsa)), "an account twice in the order");
        assert!(broken(|s| s.deposits[0].amount = Amount::Fixed { cents: -1 }));
        assert!(broken(|s| s.deposits[0].amount = Amount::Refund), "a refund on every paycheque");
        assert!(broken(|s| s.jobs[0].pay_periods = 0));
        assert!(broken(|s| (s.jobs[0].from, s.jobs[0].to) = (Some(Ym(2028, 1)), Some(Ym(2027, 1)))));
        assert_eq!((Ym::try_from("2027-01".to_string()), String::from(Ym(2028, 12))), (Ok(Ym(2027, 1)), "2028-12".to_string()));
        assert!(Ym::try_from("2027-13".to_string()).is_err() && Ym::try_from("soon".to_string()).is_err());
    }

    #[test]
    fn value_grows_a_twelfth_of_the_rate_each_month_plus_what_goes_in() {
        let v = project_value(m(100_000), &[m(1_000), m(1_000)], "0.12".parse().unwrap());
        assert_eq!(v, vec![m(102_000), m(104_020)]);
    }

    #[test]
    fn closed_years_use_actuals_only_and_room_overrides_apply_forward() {
        let mut s = scenario();
        s.closed_years.insert(2026, ClosedYear { rrsp_ded_cents: Some(400_000), fhsa_ded_cents: None });
        s.room_overrides.insert(2027, RoomOverride { rrsp_cents: Some(5_000_000), fhsa_cents: None, tfsa_cents: Some(3_000_000) });
        let t = run(&ledger(), &s);
        assert_eq!(t.years[0].planned_months, 0);
        assert_eq!(t.years[0].claim_rrsp, m(4_000));
        assert_eq!((t.years[1].start.rrsp, t.years[1].start.tfsa), (m(50_000), m(30_000)));
    }
}
