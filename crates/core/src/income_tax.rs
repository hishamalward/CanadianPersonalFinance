//! Annual Ontario employee estimate using CRA T4127 (2026 and January 2027, indexed forward for 2028+).
//! Standard personal and employment credits, one employer, CPP and EI for a full year.
use crate::Money;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;

#[derive(Clone, Copy)]
struct Rates {
    federal: [i64; 4],
    ontario: [i64; 4],
    personal: [i64; 2],
    provincial_personal: i64,
    employment: i64,
    surtax: [i64; 2],
    reduction: i64,
    ympe: i64,
    yampe: i64,
    cpp: i64,
    ei_max: i64,
    ei: i64,
}

const R2026: Rates = Rates {
    federal: [58_523,117_045,181_440,258_482], ontario: [53_891,107_785,150_000,220_000],
    personal: [16_452,14_829], provincial_personal: 12_989, employment: 1_501,
    surtax: [5_818,7_446], reduction: 300, ympe: 74_600, yampe: 85_000, cpp: 495, ei_max: 68_900, ei: 163,
};
const R2027: Rates = Rates {
    federal: [60_044,120_088,186_157,265_203], ontario: [55_023,110_049,150_000,220_000],
    personal: [16_879,15_214], provincial_personal: 13_261, employment: 1_540,
    surtax: [5_940,7_603], reduction: 306, ympe: 76_700, yampe: 87_400, cpp: 475, ei_max: 70_800, ei: 164,
};

fn rates_for(year: i32, index_pct: Decimal) -> Rates {
    if year == 2026 {
        return R2026;
    }
    if year <= 2027 || index_pct <= Decimal::ZERO {
        return R2027;
    }
    let step = Decimal::ONE + index_pct / Decimal::ONE_HUNDRED;
    let mut factor = Decimal::ONE;
    for _ in 0..(year - 2027) {
        factor *= step;
    }
    let scale = |v: i64| {
        (Decimal::from(v) * factor)
            .round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
            .to_i64()
            .unwrap_or(v)
    };
    Rates {
        federal: R2027.federal.map(scale),
        // Ontario's $150k and $220k top brackets are not indexed in statute.
        ontario: [scale(R2027.ontario[0]), scale(R2027.ontario[1]), R2027.ontario[2], R2027.ontario[3]],
        personal: R2027.personal.map(scale),
        provincial_personal: scale(R2027.provincial_personal),
        employment: scale(R2027.employment),
        surtax: R2027.surtax.map(scale),
        reduction: scale(R2027.reduction),
        ympe: scale(R2027.ympe),
        yampe: scale(R2027.yampe),
        ei_max: scale(R2027.ei_max),
        ..R2027
    }
}

fn bracket_tax(income: Decimal, thresholds: &[i64; 4], rates: [i64; 5]) -> Decimal {
    let mut floor = Decimal::ZERO;
    let mut tax = Decimal::ZERO;
    for (ceiling, rate) in thresholds.iter().copied().chain([i64::MAX]).zip(rates) {
        tax += (income.min(ceiling.into()) - floor).max(Decimal::ZERO) * Decimal::new(rate,4);
        floor = ceiling.into();
    }
    tax
}

pub fn ontario(year: i32, employment: Money, other_taxable: Money, deductions: Money) -> Money {
    ontario_indexed(year, employment, other_taxable, deductions, Decimal::ZERO)
}

pub fn ontario_indexed(year: i32, employment: Money, other_taxable: Money, deductions: Money, index_pct: Decimal) -> Money {
    let r = rates_for(year, index_pct);
    let d = Decimal::from;
    let pos = |x: Decimal| x.max(Decimal::ZERO);
    let gross = employment.dollars();
    let pensionable = pos(gross.min(d(r.ympe)) - d(3_500));
    let cpp_base = pensionable * Decimal::new(r.cpp,4);
    let cpp_enhanced = pensionable * Decimal::new(1,2) + pos(gross.min(d(r.yampe)) - d(r.ympe)) * Decimal::new(4,2);
    let ei = gross.min(d(r.ei_max)) * Decimal::new(r.ei,4);
    let net = pos(gross + other_taxable.dollars() - cpp_enhanced - deductions.dollars());
    let phaseout = (pos(net - d(r.federal[2])) / d(r.federal[3] - r.federal[2])).min(Decimal::ONE);
    let bpa = d(r.personal[0]) - d(r.personal[0] - r.personal[1]) * phaseout;
    let federal = pos(bracket_tax(net,&r.federal,[1400,2050,2600,2900,3300]) - (bpa + gross.min(d(r.employment)) + cpp_base + ei) * Decimal::new(14,2));
    let basic = pos(bracket_tax(net,&r.ontario,[505,915,1116,1216,1316]) - (d(r.provincial_personal) + cpp_base + ei) * Decimal::new(505,4));
    let provincial = basic + pos(basic - d(r.surtax[0])) * Decimal::new(20,2) + pos(basic - d(r.surtax[1])) * Decimal::new(36,2);
    let reduction = pos(d(2*r.reduction) - provincial);
    let premium: Decimal = [(20_000,300,6),(36_000,150,6),(48_000,150,25),(72_000,150,25),(200_000,150,25)]
        .iter().map(|&(threshold,limit,rate)| (pos(net-d(threshold))*Decimal::new(rate,2)).min(d(limit))).sum();
    Money::from_dollars(federal + pos(provincial - reduction) + premium)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_employee_fixture_and_low_income_floor() {
        let income = Money::from_cents(19_000_000);
        let z = Money::ZERO;
        let base = ontario(2027,income,z,z);
        for (claimed,expected) in [(3_900_000,1_762_410),(5_019_328,2_248_298),(6_553_043,2_914_080)] {
            let saved = base - ontario(2027,income,z,Money::from_cents(claimed));
            assert_eq!(saved.mul_ratio(Decimal::ONE,26.into()).cents() * 26, expected);
        }
        assert_eq!(ontario(2026,Money::from_cents(1_000_000),z,z),z);
        // 2028 indexed brackets raise the threshold, lowering tax slightly at the same nominal income.
        assert!(ontario_indexed(2028, income, z, z, Decimal::TWO) < base);
        assert_eq!(ontario_indexed(2028, income, z, z, Decimal::ZERO), base);
    }
}
