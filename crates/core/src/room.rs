//! Registered contribution room: TFSA, FHSA and RRSP, carried forward year by year.
//!
//! Rules encoded here (ported from the old tracker, where they were worked out and tested):
//! - TFSA: unused room carries forward; a withdrawal gives room back the *next* year.
//! - FHSA: yearly room is the annual limit plus up to one year of unused carry, never more than
//!   what is left of the lifetime limit.
//! - RRSP: deposits consume room in their calendar year. A receipt through the first-60-day
//!   deadline can support a prior-year deduction, subject to that return's deduction limit.
//!
//! What goes in next, and which return claims it, is the `plan` module's subject.
//! - Pension (DCPP) contributions count once, as a pension adjustment against the *next* year's new room.

use std::ops::RangeInclusive;
use chrono::{Datelike, Duration, NaiveDate, Weekday};

use rust_decimal::Decimal;
use serde::Serialize;

use crate::Money;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bucket {
    Tfsa,
    Fhsa,
    Rrsp,
    RrspEmployer,
    Dcpp,
    NonSheltered,
}

/// RRSP contributions received through the first 60 days can be reported for the prior return.
pub fn rrsp_deadline(receipt_year: i32) -> NaiveDate {
    let day = NaiveDate::from_yo_opt(receipt_year, 60).unwrap();
    day + Duration::days(match day.weekday() { Weekday::Sat => 2, Weekday::Sun => 1, _ => 0 })
}

/// One deposit or withdrawal, already in CAD. `amount` is positive.
pub struct Flow {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub bucket: Bucket,
    pub deposit: bool,
    pub amount: Money,
    /// Paid in by the employer or straight from payroll, before tax: it uses room but earns no refund.
    pub untaxed: bool,
    pub fhsa_transfer: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ByBucket {
    pub tfsa: Money,
    pub fhsa: Money,
    pub rrsp: Money,
    pub rrsp_employer: Money,
    pub dcpp: Money,
    pub non_sheltered: Money,
}

impl ByBucket {
    pub fn total(&self) -> Money {
        self.tfsa + self.fhsa + self.rrsp + self.rrsp_employer + self.dcpp + self.non_sheltered
    }
}

/// Room at the start of the base year, as the user read it off their CRA account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Room {
    pub tfsa: Money,
    pub fhsa_yearly: Money,
    pub fhsa_lifetime: Money,
    pub rrsp: Money,
}

#[derive(Clone, Debug, Serialize)]
pub struct Assumptions {
    pub tfsa_eligible: bool,
    pub fhsa_open: bool,
    pub ontario_year: Option<i32>,
    pub gross_income: Money,
    pub marginal_tax_rate: Decimal,
    pub new_tfsa_room: Money,
    pub fhsa_annual_limit: Money,
    pub fhsa_lifetime_limit: Money,
    pub rrsp_room_pct: Decimal,
    /// Cap on the RRSP room this year's income earns (the next year's dollar limit).
    pub rrsp_annual_cap: Money,
    /// Pension contributions that reduce next year's new RRSP room.
    pub employer_dcpp_annual: Money,
    /// The province's tax table. With one, refunds follow the brackets; without, the single typed rate.
    #[serde(skip)]
    pub brackets: Option<Brackets>,
    #[serde(skip)]
    pub ontario_index_pct: Decimal,
    #[serde(skip)]
    pub rrsp_earned_override: Option<Money>,
}

impl Assumptions {
    /// RRSP room this year's income earns for the next: 18% of income up to the dollar limit, and what the pension adjustment leaves of it.
    pub fn rrsp_earned(&self) -> (Money, Money) {
        let base = self.rrsp_earned_override.unwrap_or(self.gross_income);
        let gross = base.mul_ratio(self.rrsp_room_pct, Decimal::ONE).min(self.rrsp_annual_cap);
        (gross, floor0(gross - self.employer_dcpp_annual))
    }
}

/// Statutory figures by year. Later years fall back to the latest known; users can override any year.
/// Both are what `year` adds to the room of `year + 1`.
pub fn statutory(year: i32) -> (Money, Money) {
    // RRSP dollar limit that applies to room earned in `year` (i.e. the limit for year + 1).
    // CRA RRSP dollar limits, indexed by the year the room becomes available.
    const CAPS: [i64; 20] = [21_000, 22_000, 22_450, 22_970, 23_820, 24_270, 24_930,
        25_370, 26_010, 26_230, 26_500, 27_230, 27_830, 29_210, 30_780, 31_560,
        32_490, 33_810, 35_390, 36_390];
    let rrsp_cap = CAPS[(year + 1 - 2009).clamp(0, 19) as usize];
    (tfsa_limit(year + 1), Money::from_cents(rrsp_cap * 100))
}

/// The TFSA dollar limit of a year. Later years fall back to the latest known.
pub fn tfsa_limit(year: i32) -> Money {
    let dollars = match year {
        ..=2008 => 0,
        2009..=2012 => 5_000,
        2013 | 2014 => 5_500,
        2015 => 10_000,
        2016..=2018 => 5_500,
        2019..=2022 => 6_000,
        2023 => 6_500,
        2024..=2026 => 7_000,
        _ => 7_500,
    };
    Money::from_cents(dollars * 100)
}

/// An account counted from its first year: its room comes from every deposit on record, not from a typed figure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Since {
    pub year: i32,
    /// Deposits, net of withdrawals, from before the records begin.
    pub before: Money,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Line {
    pub room: Money,
    pub used: Money,
    pub remaining: Money,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Penalty {
    pub rrsp_excess: Money,
    pub rrsp_monthly: Money,
    pub tfsa_excess: Money,
    pub tfsa_monthly: Money,
    pub tfsa_tax_to_date: Money,
    pub fhsa_excess: Money,
    pub fhsa_monthly: Money,
    pub total_monthly: Money,
}

#[derive(Debug, Serialize)]
pub struct YearSummary {
    pub year: i32,
    pub contributions: ByBucket,
    pub withdrawals: ByBucket,
    /// RRSP contributions counted for this tax year (March to the following February), yours and the employer's.
    pub rrsp_tax_year: Money,
    pub tfsa: Line,
    pub fhsa_yearly: Line,
    pub fhsa_lifetime: Line,
    pub rrsp: Line,
    pub penalty: Penalty,
    pub assumptions: Assumptions,
}

const RRSP_GRACE: Money = Money::from_cents(200_000);

pub(crate) fn floor0(m: Money) -> Money {
    m.max(Money::ZERO)
}

fn one_percent(m: Money) -> Money {
    m.mul_ratio(Decimal::ONE, Decimal::ONE_HUNDRED)
}

/// Monthly penalty tax: 1% of the excess. Only the RRSP has a $2,000 grace amount.
fn penalty(room: &Room, c: &ByBucket, tfsa_excess: Money, tfsa_tax_to_date: Money) -> Penalty {
    let rrsp_excess = floor0(c.rrsp + c.rrsp_employer - room.rrsp);
    let fhsa_excess = floor0(c.fhsa - room.fhsa_yearly);
    let (rrsp_monthly, tfsa_monthly, fhsa_monthly) = (one_percent(floor0(rrsp_excess - RRSP_GRACE)), one_percent(tfsa_excess), one_percent(fhsa_excess));
    Penalty { rrsp_excess, rrsp_monthly, tfsa_excess, tfsa_monthly, tfsa_tax_to_date, fhsa_excess, fhsa_monthly, total_monthly: rrsp_monthly + tfsa_monthly + fhsa_monthly }
}

/// Combined federal and provincial marginal rates on ordinary income: (from this many dollars of income, rate in hundredths of a percent).
pub type Brackets = &'static [(i64, i64)];

/// 2026 tables, surtaxes included, as published by taxtips.ca. Used for every year: thresholds move a little each year.
/// Ontario leaves out the health premium; Quebec is net of the federal abatement.
pub fn brackets(province: &str) -> Option<Brackets> {
    Some(match province {
        "AB" => &[(0, 2200), (58523, 2850), (61200, 3050), (117045, 3600), (154259, 3800), (181440, 4129), (185111, 4229), (246813, 4329), (258482, 4700), (370220, 4800)],
        "BC" => &[(0, 1960), (50363, 2170), (58523, 2820), (100728, 3100), (115648, 3279), (117045, 3829), (140430, 4070), (181440, 4399), (190405, 4609), (258482, 4980), (265545, 5350)],
        "MB" => &[(0, 2480), (47000, 2675), (58523, 3325), (100000, 3790), (117045, 4340), (181440, 4669), (200000, 4754), (258482, 5125), (400000, 5040)],
        "NB" => &[(0, 2340), (52333, 2800), (58523, 3450), (104666, 3650), (117045, 4200), (181440, 4529), (193861, 4879), (258482, 5250)],
        "NL" => &[(0, 2270), (44678, 2850), (58523, 3500), (89354, 3630), (117045, 4180), (159528, 4380), (181440, 4709), (223340, 4909), (258482, 5280), (285319, 5380), (570638, 5430), (1141275, 5480)],
        "NS" => &[(0, 2279), (30995, 2895), (58523, 3545), (61991, 3717), (97417, 3800), (117045, 4350), (157124, 4700), (181440, 5029), (258482, 5400)],
        "NT" => &[(0, 1990), (53003, 2260), (58523, 2910), (106009, 3270), (117045, 3820), (172346, 4005), (181440, 4334), (258482, 4705)],
        "NU" => &[(0, 1800), (55801, 2100), (58523, 2750), (111602, 2950), (117045, 3500), (181439, 4079), (258482, 4450)],
        "ON" => &[(0, 1905), (53891, 2315), (58523, 2965), (94907, 3148), (107785, 3389), (111814, 3791), (117045, 4341), (150000, 4497), (181440, 4826), (220000, 4982), (258482, 5353)],
        "PE" => &[(0, 2350), (33928, 2747), (58523, 3397), (65820, 3710), (106890, 3812), (117045, 4362), (142250, 4500), (181440, 4829), (200000, 4929), (258482, 5300)],
        "QC" => &[(0, 2569), (54345, 3069), (58523, 3612), (108680, 4112), (117045, 4571), (132245, 4746), (181440, 5021), (258482, 5331)],
        "SK" => &[(0, 2450), (54532, 2650), (58523, 3300), (117045, 3850), (155805, 4050), (181440, 4379), (258482, 4750)],
        "YT" => &[(0, 2040), (58523, 2950), (117045, 3690), (181440, 4222), (258482, 4580), (500000, 4800)],
        _ => return None,
    })
}

/// The tax a deduction saves, as slices from the top of `income` down: (dollars deducted in this bracket, its rate as a fraction).
pub fn tax_saved(income: Money, deduction: Money, table: Brackets) -> Vec<(Money, Decimal)> {
    let (mut top, floor) = (income, floor0(income - deduction));
    let mut slices = vec![];
    for (from, rate) in table.iter().rev() {
        let from = Money::from_cents(from * 100);
        if top > from && top > floor {
            let bottom = from.max(floor);
            slices.push((top - bottom, Decimal::new(*rate, 4)));
            top = bottom;
        }
    }
    slices
}

/// How one year's activity turns the room at its start into the room at the start of the next.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Step {
    pub year: i32,
    pub start: Room,
    pub tfsa_in: Money,
    pub tfsa_out: Money,
    pub tfsa_new: Money,
    pub fhsa_in: Money,
    pub fhsa_carry: Money,
    pub fhsa_new: Money,
    /// Personal deposits counted for this tax year.
    pub rrsp_in: Money,
    pub rrsp_employer: Money,
    /// 18% of income, up to the dollar limit.
    pub rrsp_earned: Money,
    pub pension_adjustment: Money,
    pub end: Room,
}

pub struct Plan<'a> {
    pub base_year: i32,
    pub opening: Room,
    pub flows: &'a [Flow],
    pub assume: &'a dyn Fn(i32) -> Assumptions,
    /// When set, TFSA or FHSA room is counted from that year and the typed opening figure is ignored.
    pub tfsa_since: Option<Since>,
    pub fhsa_since: Option<Since>,
}

impl Plan<'_> {
    fn sum(&self, deposit: bool, bucket: Bucket, year: i32, months: RangeInclusive<u32>) -> Money {
        self.flows.iter().filter(|f| f.deposit == deposit && f.bucket == bucket && f.year == year && months.contains(&f.month)).map(|f| f.amount).sum()
    }

    pub fn by_bucket(&self, deposit: bool, year: i32) -> ByBucket {
        let s = |b| self.sum(deposit, b, year, 1..=12);
        ByBucket { tfsa: s(Bucket::Tfsa), fhsa: s(Bucket::Fhsa), rrsp: s(Bucket::Rrsp), rrsp_employer: s(Bucket::RrspEmployer), dcpp: s(Bucket::Dcpp), non_sheltered: s(Bucket::NonSheltered) }
    }

    /// Deposits of one RRSP bucket that belong to `year`'s tax return.
    fn window(&self, bucket: Bucket, year: i32) -> Money {
        self.flows.iter().filter(|f| {
            if !f.deposit || f.bucket != bucket || !(year..=year+1).contains(&f.year) { return false }
            let date = NaiveDate::from_ymd_opt(f.year, f.month, f.day).unwrap();
            if f.year == year { year == self.base_year || date > rrsp_deadline(year) }
            else { date <= rrsp_deadline(year+1) }
        }).map(|f| f.amount).sum()
    }

    /// RRSP deposits that belong to `year`'s tax return, yours and the employer's.
    pub fn rrsp_tax_year(&self, year: i32) -> Money {
        self.window(Bucket::Rrsp, year) + self.window(Bucket::RrspEmployer, year)
    }

    fn step(&self, start: Room, y: i32) -> Step {
        let a = (self.assume)(y);
        let (c, w) = (self.by_bucket(true, y), self.by_bucket(false, y));
        let (rrsp_earned, rrsp_new) = a.rrsp_earned();
        let (rrsp_in, rrsp_employer) = (c.rrsp, c.rrsp_employer);
        let fhsa_carry = floor0(start.fhsa_yearly - c.fhsa).min(a.fhsa_annual_limit);
        let fhsa_lifetime = floor0(start.fhsa_lifetime - c.fhsa);
        Step {
            year: y,
            start,
            tfsa_in: c.tfsa,
            tfsa_out: w.tfsa,
            tfsa_new: a.new_tfsa_room,
            fhsa_in: c.fhsa,
            fhsa_carry,
            fhsa_new: a.fhsa_annual_limit,
            rrsp_in,
            rrsp_employer,
            rrsp_earned,
            pension_adjustment: rrsp_earned - rrsp_new,
            end: Room {
                tfsa: start.tfsa - c.tfsa + w.tfsa + a.new_tfsa_room,
                fhsa_yearly: if (self.assume)(y+1).fhsa_open { (a.fhsa_annual_limit + fhsa_carry).min(fhsa_lifetime) } else { Money::ZERO },
                fhsa_lifetime,
                // Pension deposits are not taken off here: they already lowered the new room as the pension adjustment.
                rrsp: start.rrsp - rrsp_in - rrsp_employer + rrsp_new,
            },
        }
    }

    /// Room at the start of `year` with nothing folded in: the typed opening, or for an account counted from its first year,
    /// what its limits and every deposit before `year` leave. This is what lets a year before the starting year have room.
    fn counted(&self, year: i32) -> Room {
        let mut room = self.opening;
        if let Some(s) = self.tfsa_since {
            // A withdrawal comes back the next January, so by January 1 every earlier one is back.
            let net: Money = self.flows.iter().filter(|f| f.bucket == Bucket::Tfsa && f.year < year).map(|f| if f.deposit { f.amount } else { -f.amount }).sum();
            room.tfsa = if year < s.year { Money::ZERO } else { (s.year..=year).filter(|y| (self.assume)(*y).tfsa_eligible).map(tfsa_limit).sum::<Money>() - s.before - net };
        }
        if let Some(s) = self.fhsa_since {
            let a = (self.assume)(s.year);
            // shortcut: deposits from before the records count as made before the opening year, which only changes the unused room carried forward; ask for them year by year if that is ever wrong.
            let mut lifetime = floor0(a.fhsa_lifetime_limit - s.before);
            let mut yearly = if year < s.year { Money::ZERO } else { floor0(a.fhsa_annual_limit - s.before).min(lifetime) };
            for y in s.year..year {
                let (limit, put_in) = ((self.assume)(y).fhsa_annual_limit, self.sum(true, Bucket::Fhsa, y, 1..=12));
                lifetime = floor0(lifetime - put_in);
                yearly = (limit + floor0(yearly - put_in).min(limit)).min(lifetime);
            }
            (room.fhsa_yearly, room.fhsa_lifetime) = (yearly, lifetime);
        }
        if !(self.assume)(year).fhsa_open { room.fhsa_yearly = Money::ZERO; }
        room
    }

    /// Room available at the start of `year`.
    pub fn room(&self, year: i32) -> Room {
        let from = year.min(self.base_year);
        (from..year).fold(self.counted(from), |room, y| self.step(room, y).end)
    }

    /// The working behind `room(year)`. The starting year has none: its room was typed in.
    pub fn step_into(&self, year: i32) -> Option<Step> {
        (year > self.base_year).then(|| self.step(self.room(year - 1), year - 1))
    }

    pub fn year(&self, year: i32) -> YearSummary {
        self.year_through(year, 12)
    }

    pub fn year_through(&self, year: i32, month: u32) -> YearSummary {
        let assumptions = (self.assume)(year);
        let room = self.room(year);
        let (c, w) = (self.by_bucket(true, year), self.by_bucket(false, year));
        let rrsp_tax_year = self.rrsp_tax_year(year);
        let lifetime_left = floor0(room.fhsa_lifetime - c.fhsa);
        let line = |room: Money, used: Money| Line { room, used, remaining: floor0(room - used) };
        let mut available = room.tfsa;
        let month = month.clamp(1,12);
        let mut peaks = [Money::ZERO; 12];
        let mut receipts: Vec<_> = self.flows.iter().filter(|f| f.year == year && f.bucket == Bucket::Tfsa && f.month <= month).collect();
        receipts.sort_by_key(|f| (f.month, f.day));
        let mut receipts = receipts.into_iter().peekable();
        for m in 1..=month {
            let peak = &mut peaks[(m - 1) as usize];
            *peak = floor0(-available);
            while let Some(f) = receipts.next_if(|f| f.month == m) {
                if f.deposit { available = available - f.amount; }
                else { available += f.amount.min(floor0(-available)); }
                *peak = (*peak).max(-available);
            }
        }
        YearSummary {
            year,
            rrsp_tax_year,
            // A TFSA withdrawal does not free room until next January, so it is not netted here.
            tfsa: line(room.tfsa, c.tfsa),
            fhsa_yearly: line(room.fhsa_yearly, c.fhsa),
            fhsa_lifetime: Line { room: assumptions.fhsa_lifetime_limit, used: assumptions.fhsa_lifetime_limit - lifetime_left, remaining: lifetime_left },
            rrsp: line(room.rrsp, c.rrsp + c.rrsp_employer),
            penalty: penalty(&room, &c, floor0(-available), peaks.into_iter().map(one_percent).sum()),
            contributions: c,
            withdrawals: w,
            assumptions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(dollars: i64) -> Money {
        Money::from_cents(dollars * 100)
    }

    fn assume(_: i32) -> Assumptions {
        Assumptions {
            gross_income: m(130_000),
            marginal_tax_rate: "0.43".parse().unwrap(),
            new_tfsa_room: m(7_000),
            fhsa_annual_limit: m(8_000),
            fhsa_lifetime_limit: m(40_000),
            rrsp_room_pct: "0.18".parse().unwrap(),
            rrsp_annual_cap: m(32_000),
            employer_dcpp_annual: m(5_200),
            brackets: None, tfsa_eligible:true, fhsa_open:true, ontario_year: None,
            ontario_index_pct: Decimal::ZERO, rrsp_earned_override: None,
        }
    }

    const OPENING: Room = Room { tfsa: Money::from_cents(2_000_000), fhsa_yearly: Money::from_cents(1_600_000), fhsa_lifetime: Money::from_cents(4_000_000), rrsp: Money::from_cents(4_000_000) };

    fn flow(date: (i32, u32), bucket: Bucket, deposit: bool, dollars: i64) -> Flow {
        Flow { year: date.0, month: date.1, day: 15, bucket, deposit, amount: m(dollars), untaxed: false, fhsa_transfer: false }
    }

    #[test]
    fn deductions_save_tax_from_the_top_bracket_down() {
        let on = brackets("ON").unwrap();
        // 130,000 of income, 20,000 deducted: 12,955 sits above 117,045 at 43.41%, the rest in the next bracket down.
        assert_eq!(tax_saved(m(130_000), m(20_000), on), vec![(m(12_955), "0.4341".parse().unwrap()), (m(5_231), "0.3791".parse().unwrap()), (m(1_814), "0.3389".parse().unwrap())]);
        assert_eq!(tax_saved(m(30_000), m(50_000), on), vec![(m(30_000), "0.1905".parse().unwrap())], "a deduction cannot save more than the income it covers");
        assert!(brackets("XX").is_none());
    }

    #[test]
    fn the_working_behind_next_years_room_adds_up() {
        let flows = seeded(true);
        let p = plan(&flows);
        let s = p.step_into(2026).unwrap();
        assert_eq!((s.start, s.end), (OPENING, p.room(2026)));
        assert_eq!((s.tfsa_in, s.tfsa_out, s.tfsa_new, s.end.tfsa), (m(2_000), m(1_000), m(7_000), m(26_000)));
        assert_eq!((s.fhsa_in, s.fhsa_carry, s.fhsa_new, s.end.fhsa_yearly), (m(8_000), m(8_000), m(8_000), m(16_000)));
        assert_eq!((s.rrsp_in, s.rrsp_employer, s.rrsp_earned, s.pension_adjustment), (m(15_000), m(5_000), m(23_400), m(5_200)));
        assert_eq!(s.end.rrsp, m(40_000 - 15_000 - 5_000 + 23_400 - 5_200));
        assert!(p.step_into(2025).is_none(), "the starting year's room was typed in");
        // A pension bigger than the room earned leaves no new room, never a negative one.
        let small = |_| Assumptions { gross_income: m(10_000), ..assume(2025) };
        assert_eq!(Plan { assume: &small, ..plan(&flows) }.step_into(2026).unwrap().pension_adjustment, m(1_800));
        assert_eq!((statutory(2022).0, statutory(2023).0, statutory(2026).1), (m(6_500), m(7_000), m(35_390)));
    }

    /// Two years of activity, the same shape the old tracker's tests used.
    /// `employer` marks 5,000 of the June 2025 RRSP deposit as an employer contribution.
    fn seeded(employer: bool) -> Vec<Flow> {
        use Bucket::*;
        vec![
            flow((2025, 3), Fhsa, true, 2_000),
            flow((2025, 3), Rrsp, true, 5_000),
            flow((2025, 3), Dcpp, true, 5_200),
            flow((2025, 6), Fhsa, true, 3_000),
            flow((2025, 6), Rrsp, true, 5_000),
            flow((2025, 6), if employer { RrspEmployer } else { Rrsp }, true, 5_000),
            flow((2025, 6), Tfsa, true, 2_000),
            flow((2025, 10), Fhsa, true, 3_000),
            flow((2025, 10), Rrsp, true, 5_000),
            flow((2025, 7), Tfsa, false, 1_000),
            flow((2026, 1), Rrsp, true, 2_000), // counts toward 2025
            flow((2026, 2), Rrsp, true, 1_000), // counts toward 2025
            flow((2026, 4), Fhsa, true, 4_000),
            flow((2026, 4), Rrsp, true, 8_000),
            flow((2026, 4), Dcpp, true, 5_200),
            flow((2026, 8), Tfsa, true, 2_000),
            flow((2026, 9), Tfsa, false, 500),
        ]
    }

    fn plan(flows: &[Flow]) -> Plan<'_> {
        Plan { base_year: 2025, opening: OPENING, flows, assume: &assume, tfsa_since: None, fhsa_since: None }
    }

    #[test]
    fn base_year_uses_the_opening_room() {
        let flows = seeded(false);
        assert_eq!(plan(&flows).room(2025), OPENING);
    }

    #[test]
    fn tfsa_carries_forward_and_withdrawals_return_next_year() {
        let flows = seeded(false);
        let p = plan(&flows);
        assert_eq!(p.room(2026).tfsa, m(20_000 - 2_000 + 1_000 + 7_000));
        assert_eq!(p.room(2027).tfsa, m(26_000 - 2_000 + 500 + 7_000));
        // During 2025 the withdrawal has not freed anything yet.
        assert_eq!(p.year(2025).tfsa, Line { room: m(20_000), used: m(2_000), remaining: m(18_000) });
    }

    #[test]
    fn accounts_counted_from_their_first_year_include_deposits_before_the_starting_year() {
        use Bucket::*;
        let flows = vec![flow((2024, 5), Tfsa, true, 10_000), flow((2024, 9), Tfsa, false, 2_000), flow((2025, 3), Tfsa, true, 5_000), flow((2025, 6), Fhsa, true, 8_000), flow((2026, 2), Fhsa, true, 8_000)];
        let p = Plan { base_year: 2026, tfsa_since: Some(Since { year: 2019, before: m(1_500) }), fhsa_since: Some(Since { year: 2025, before: Money::ZERO }), ..plan(&flows) };
        // TFSA limits 2019 to 2026 add up to 51,500; the typed 20,000 is ignored.
        assert_eq!(p.room(2026).tfsa, m(51_500 - 1_500 - 10_000 + 2_000 - 5_000));
        assert_eq!(p.room(2025).tfsa, m(44_500 - 1_500 - 10_000 + 2_000), "a year before the starting year has room too");
        // The 2025 FHSA deposit counts against the lifetime limit even though room starts in 2026.
        assert_eq!((p.room(2024).fhsa_yearly, p.room(2025).fhsa_yearly, p.room(2026).fhsa_yearly, p.room(2026).fhsa_lifetime), (Money::ZERO, m(8_000), m(8_000), m(32_000)));
        assert_eq!(p.year(2026).fhsa_lifetime, Line { room: m(40_000), used: m(16_000), remaining: m(24_000) });
        assert_eq!(p.room(2027).tfsa, p.room(2026).tfsa + m(7_000), "later years fold on from the counted room");
        assert_eq!(tfsa_limit(2015), m(10_000));
    }

    #[test]
    fn fhsa_lifetime_only_falls_and_yearly_carry_is_capped() {
        let flows = seeded(false);
        let p = plan(&flows);
        assert_eq!(p.room(2026).fhsa_lifetime, m(32_000));
        assert_eq!(p.room(2027).fhsa_lifetime, m(28_000));
        // 12,000 went unused in 2026, but only one year's limit carries.
        assert_eq!(p.room(2027).fhsa_yearly, m(16_000));

        let none: Vec<Flow> = vec![];
        let nearly_done = Plan { opening: Room { fhsa_lifetime: m(100), ..OPENING }, ..plan(&none) };
        assert_eq!(nearly_done.room(2026).fhsa_yearly, m(100), "yearly room never exceeds what is left of the lifetime limit");
    }

    #[test]
    fn rrsp_room_uses_the_calendar_year() {
        let flows = seeded(false);
        let earned = 23_400 - 5_200; // 18% of income, under the cap, less the pension adjustment
        assert_eq!(plan(&flows).room(2026).rrsp, m(40_000 - 20_000 + earned));
    }

    #[test]
    fn rrsp_room_and_receipt_window_are_independent() {
        let flows = seeded(false);
        // 2026's January and February deposits were already used by 2025.
        assert_eq!(plan(&flows).room(2027).rrsp, m(38_200 - 11_000 + 18_200));
        assert_eq!(plan(&flows).rrsp_tax_year(2026), m(8_000));
    }

    #[test]
    fn pension_contributions_count_once_as_the_pension_adjustment() {
        let mut flows = seeded(false);
        let before = plan(&flows).room(2026).rrsp;
        // A pension deposit in the ledger takes no room by itself: the yearly pension figure already lowered the new room.
        flows.push(flow((2025, 11), Bucket::Dcpp, true, 1_000));
        assert_eq!(plan(&flows).room(2026).rrsp, before);
        let more = |_| Assumptions { employer_dcpp_annual: m(6_200), ..assume(2025) };
        assert_eq!(Plan { assume: &more, ..plan(&flows) }.room(2026).rrsp, before - m(1_000));
    }

    #[test]
    fn penalties_match_cra_rules() {
        let room = Room { rrsp: m(50_000), tfsa: m(7_000), fhsa_yearly: m(8_000), fhsa_lifetime: m(40_000) };
        let c = |rrsp, tfsa, fhsa| ByBucket { rrsp: m(rrsp), tfsa: m(tfsa), fhsa: m(fhsa), ..Default::default() };
        assert_eq!(penalty(&room, &c(52_500, 0, 0), Money::ZERO, Money::ZERO).rrsp_monthly, m(5));
        assert_eq!(penalty(&room, &c(51_500, 0, 0), Money::ZERO, Money::ZERO).rrsp_monthly, Money::ZERO);
        assert_eq!(penalty(&room, &c(0, 0, 9_000), Money::ZERO, Money::ZERO).fhsa_monthly, m(10));
        let receipts = [flow((2025, 4), Bucket::Tfsa, true, 7_000), flow((2025, 5), Bucket::Tfsa, false, 1_000),
            flow((2025, 6), Bucket::Tfsa, true, 1_000), flow((2025, 7), Bucket::Tfsa, false, 1_000)];
        let p = Plan { opening: room, ..plan(&receipts) };
        assert_eq!(p.year_through(2025,6).penalty.tfsa_excess, m(1_000));
        let july = p.year_through(2025,7).penalty;
        assert_eq!((july.tfsa_excess, july.tfsa_tax_to_date), (Money::ZERO, m(20)));
        assert_eq!(statutory(2015).1, m(25_370));
    }
}
