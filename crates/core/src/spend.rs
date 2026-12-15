//! Everyday spending: reading bank exports, guessing categories, and deciding what counts as spending.

use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::Money;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PayFrequency {
    Weekly,
    Biweekly,
    Semimonthly,
    Monthly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PayrollSchedule {
    pub frequency: PayFrequency,
    pub amount: Money,
    pub anchor: NaiveDate,
    pub first_day: u32,
    pub second_day: u32,
}

impl PayrollSchedule {
    /// Actual calendar pay dates inside `(year, month)` without assuming 26 paydays a year.
    pub fn paydays_in_month(&self, year: i32, month: u32) -> Vec<NaiveDate> {
        let Some(start) = NaiveDate::from_ymd_opt(year, month, 1) else { return vec![] };
        let next_month = if month == 12 {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)
        } else {
            NaiveDate::from_ymd_opt(year, month + 1, 1)
        }.unwrap();
        let last_day = next_month.pred_opt().unwrap().day();
        match self.frequency {
            PayFrequency::Weekly | PayFrequency::Biweekly => {
                let step = if self.frequency == PayFrequency::Weekly { 7 } else { 14 };
                let diff = (start - self.anchor).num_days();
                let k = if diff >= 0 { (diff + step - 1) / step } else { diff / step };
                let mut d = self.anchor + chrono::Duration::days(k * step);
                let mut dates = Vec::new();
                while d < next_month {
                    dates.push(d);
                    d += chrono::Duration::days(step);
                }
                dates
            }
            PayFrequency::Semimonthly => {
                let d1 = NaiveDate::from_ymd_opt(year, month, self.first_day.clamp(1, 31).min(last_day)).unwrap();
                let d2 = NaiveDate::from_ymd_opt(year, month, self.second_day.clamp(1, 31).min(last_day)).unwrap();
                if d1 == d2 { vec![d1] } else if d1 < d2 { vec![d1, d2] } else { vec![d2, d1] }
            }
            PayFrequency::Monthly => {
                vec![NaiveDate::from_ymd_opt(year, month, self.anchor.day().min(last_day)).unwrap()]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Auto,
    Bank,
    Credit,
}

#[derive(Debug, PartialEq, Clone)]
pub struct DetailedRow {
    pub row: Row,
    pub detail: String,
    pub txn_type: String,
    pub category: Option<String>,
    pub group: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct DetailedParsed {
    pub bank: &'static str,
    pub detected: SourceKind,
    pub accounts: Vec<String>,
    pub rows: Vec<DetailedRow>,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Row {
    pub date: NaiveDate,
    pub description: String,
    /// Negative is money out.
    pub amount: Money,
}

#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub bank: &'static str,
    pub accounts: Vec<String>,
    pub rows: Vec<Row>,
}

/// Splits CSV text into rows of fields, honouring quotes (including quoted commas, newlines and "" escapes).
pub fn records(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field).trim().to_owned()),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field).trim().to_owned());
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            c => field.push(c),
        }
    }
    row.push(field.trim().to_owned());
    rows.push(row);
    rows
}

/// Canadian banks write dates as 2025-01-31, 20250131, 01/31/2025 or 31-Jan-2025.
pub fn date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    let s = s.split('T').next().unwrap_or(s);
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        return NaiveDate::parse_from_str(s, "%Y%m%d").ok();
    }
    ["%Y-%m-%d", "%Y-%m-%d %H:%M:%S", "%m/%d/%Y", "%d/%m/%Y", "%Y/%m/%d", "%m-%d-%Y", "%d-%b-%Y", "%b %d, %Y", "%d %b %Y"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(s, f).ok())
}

fn amount(s: &str) -> Option<Money> {
    let s = s.trim().trim_start_matches('$').replace(',', "");
    let s = if let Some(v) = s.strip_prefix('(').and_then(|v| v.strip_suffix(')')) { format!("-{v}") } else { s };
    let value: Decimal = s.parse().ok()?;
    (value.abs() <= Decimal::from(1_000_000_000i64)).then(|| Money::from_dollars(value))
}

pub fn parse_bank_csv(text: &str) -> Result<Parsed, String> {
    if text.chars().filter(|c| *c == '"').count() % 2 != 0 { return Err("Unclosed quoted field in CSV.".into()); }
    parse_bank_rows(&records(text), 0)
}

pub fn parse_bank_csv_with_kind(text: &str, kind_override: SourceKind) -> Result<DetailedParsed, String> {
    if text.chars().filter(|c| *c == '"').count() % 2 != 0 { return Err("Unclosed quoted field in CSV.".into()); }
    parse_bank_rows_detailed(&records(text), 0, kind_override)
}

pub fn parse_bank_rows(rows: &[Vec<String>], first_row: u32) -> Result<Parsed, String> {
    let detailed = parse_bank_rows_detailed(rows, first_row, SourceKind::Auto)?;
    Ok(Parsed {
        bank: detailed.bank,
        accounts: detailed.accounts,
        rows: detailed.rows.into_iter().map(|d| d.row).collect(),
    })
}

pub fn parse_bank_rows_detailed(rows: &[Vec<String>], first_row: u32, kind_override: SourceKind) -> Result<DetailedParsed, String> {
    let lower = |r: &Vec<String>| r.iter().map(|f| f.trim().to_lowercase()).collect::<Vec<_>>();
    let header = rows.iter().take(10).position(|r| lower(r).iter().any(|f| f.contains("date")) && r.len() >= 3);
    let fallback = vec!["date".into(), "description".into(), "debit".into(), "credit".into()];
    let names = lower(header.map(|h| &rows[h]).unwrap_or(&fallback));
    let col = |options: &[&str]| options.iter().find_map(|o| names.iter().position(|n| n == o)).or_else(|| options.iter().find_map(|o| names.iter().position(|n| n.contains(o))));
    let date_col = col(&["transaction date", "date posted", "posted date", "date"]).ok_or("No date column found.")?;
    let primary_desc: Vec<usize> = names.iter().enumerate().filter(|(_, n)| n.contains("description") || n.contains("payee") || n.contains("merchant")).map(|(i, _)| i).collect();
    let desc: Vec<usize> = if !primary_desc.is_empty() {
        primary_desc
    } else {
        names.iter().enumerate().filter(|(_, n)| matches!(n.as_str(), "item" | "vendor" | "name" | "title")).map(|(i, _)| i).collect()
    };
    let detail_col = col(&["sub-description", "description 2", "memo", "detail", "notes", "note"]);
    let (debit, credit) = (col(&["debit", "withdrawal", "money out"]), col(&["credit", "deposit", "money in"]));
    let signed = col(&["cad$", "transaction amount", "amount"]);
    let kind = col(&["type of transaction", "transaction type", "type"]);
    let cat_col = col(&["category", "label"]);
    let grp_col = col(&["group", "bucket", "section"]);
    if desc.is_empty() || (signed.is_none() && debit.is_none() && credit.is_none()) {
        return Err("The file needs a description column and an amount column.".into());
    }
    let bank = match () {
        _ if header.is_none() => "TD or CIBC",
        _ if names.iter().any(|n| n.contains("first bank card")) => "BMO",
        _ if names.iter().any(|n| n == "account type") && names.iter().any(|n| n == "cad$") => "RBC",
        _ if kind.is_some() && names.iter().any(|n| n.contains("sub-description")) => "Scotiabank",
        _ => "bank",
    };
    let detected = match kind_override {
        SourceKind::Bank => SourceKind::Bank,
        SourceKind::Credit => SourceKind::Credit,
        SourceKind::Auto => {
            if names.iter().any(|n| n == "status" || n.contains("associated card")) {
                SourceKind::Credit
            } else {
                SourceKind::Bank
            }
        }
    };

    fn get(r: &[String], i: Option<usize>) -> &str {
        i.and_then(|i| r.get(i)).map(String::as_str).unwrap_or("")
    }
    let account = col(&["account number", "first bank card", "card number", "associated card number", "source", "account"]);
    let usd = col(&["usd$", "usd amount", "amount (usd)"]);
    let currency = col(&["currency"]);
    let cad = col(&["cad$", "cad amount", "amount (cad)"]);
    let mut rejected = 0;
    let mut errors = vec![];
    let mut parsed = DetailedParsed { bank, detected, rows: vec![], accounts: vec![] };
    for (i, row) in rows.iter().enumerate().skip(header.map_or(0, |h| h + 1)) {
        if row.iter().all(|v| v.trim().is_empty()) { continue; }
        let read = || -> Result<DetailedRow,String> {
            let error = |msg: &str| format!("Row {}: {msg}", first_row as usize + i + 1);
            let when = date(get(row, Some(date_col))).ok_or_else(|| error("invalid transaction date"))?;
            let description = desc.iter().map(|i| get(row, Some(*i))).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            if description.is_empty() || description.chars().count() > 200 { return Err(error("enter a description of 1–200 characters")); }
            if (!get(row, usd).is_empty() || (!get(row, currency).is_empty() && !get(row, currency).eq_ignore_ascii_case("CAD"))) && get(row,cad).is_empty() {
                return Err(error("this foreign-currency transaction needs its posted CAD amount"));
            }
            let raw_type = get(row, kind).trim().to_owned();
            let value = if signed.is_some() {
                let v = amount(get(row, cad.or(signed))).ok_or_else(|| error("invalid CAD amount"))?;
                match raw_type.to_lowercase().as_str() {
                    "debit" => -v.abs(),
                    "credit" => v.abs(),
                    _ if detected == SourceKind::Credit => -v,
                    _ => v,
                }
            } else {
                let side = |i| match get(row, i) { "" => Ok(Money::ZERO), s => amount(s).map(Money::abs).ok_or_else(|| error("invalid debit or credit amount")) };
                side(credit)? - side(debit)?
            };
            if value == Money::ZERO { return Err(error("enter a non-zero transaction amount")); }
            let detail = get(row, detail_col).trim().chars().take(200).collect();
            let cat_opt = match get(row, cat_col).trim() {
                "" => None,
                s => Some(s.chars().take(40).collect()),
            };
            let grp_opt = match get(row, grp_col).trim() {
                "" => None,
                s => Some(s.chars().take(40).collect()),
            };
            Ok(DetailedRow {
                row: Row { date: when, description, amount: value },
                detail,
                txn_type: raw_type,
                category: cat_opt,
                group: grp_opt,
            })
        };
        match read() {
            Ok(r) => {
                parsed.rows.push(r);
                parsed.accounts.push(get(row, account).trim_matches('\'').trim().to_owned());
            }
            Err(error) => { rejected += 1; if errors.len() < 8 { errors.push(error); } }
        }
    }
    if rejected > 0 {
        return Err(format!("{} rows read, {rejected} rejected, 0 imported. {}", parsed.rows.len()+rejected, errors.join(". ")));
    }
    if parsed.rows.is_empty() { return Err("No transactions were found.".into()); }
    Ok(parsed)
}

/// Lowercase words only, so "UBER* EATS #1234" and "Uber Eats" compare equal.
pub fn normalize(description: &str) -> String {
    description.to_lowercase().split(|c: char| !c.is_alphabetic() && c != '&').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The words a saved rule remembers a merchant by: the first two of its description.
pub fn merchant_key(description: &str) -> String {
    normalize(description).split(' ').filter(|w| w.len() > 1).take(2).collect::<Vec<_>>().join(" ")
}

/// Picks the merchant keyword for a learned rule, skipping generic bank-verb prefixes so merchants like "Bill Payment Wyse Meter" learn "wyse meter".
pub fn rule_keyword(description: &str, detail: &str) -> String {
    let norm_desc = normalize(description);
    let generic_prefixes = [
        "pos purchase", "pos return", "bill payment", "debit memo", "credit memo",
        "customer transfer dr", "customer transfer cr", "pre authorized debit",
        "miscellaneous payment", "accounts payable", "withdrawal", "deposit",
    ];
    let stripped = generic_prefixes
        .iter()
        .find_map(|p| norm_desc.strip_prefix(p).map(str::trim))
        .filter(|rest| !rest.is_empty());
    let clean_detail = normalize(detail);
    let source = if generic_prefixes.iter().any(|p| norm_desc == *p || norm_desc.starts_with(&format!("{p} "))) {
        if !clean_detail.is_empty() {
            clean_detail.as_str()
        } else {
            stripped.unwrap_or(norm_desc.as_str())
        }
    } else {
        return merchant_key(description);
    };
    let k: String = source
        .split(' ')
        .filter(|w| w.len() > 1 && !matches!(*w, "opos" | "apos" | "aips" | "fpos" | "mb"))
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    if k.is_empty() { merchant_key(description) } else { k }
}

/// A charge that comes back on a steady rhythm for a steady amount: a bill or a subscription.
#[derive(Debug, PartialEq)]
pub struct Recurring {
    /// The most recent description.
    pub name: String,
    /// The most recent charge, as a positive amount.
    pub amount: Money,
    /// "week", "two weeks", "month" or "year".
    pub every: &'static str,
    pub next: NaiveDate,
    /// The charge spread over a month, so different rhythms can be added up.
    pub monthly: Money,
    /// When the price last moved: (new less old, date of the first charge at the new price).
    pub change: Option<(Money, NaiveDate)>,
}

impl Recurring {
    /// What this bill is still expected to take up to and including `until`.
    pub fn due_by(&self, until: NaiveDate) -> Money {
        let step = |d: NaiveDate| match self.every {
            "week" => d + chrono::Days::new(7),
            "two weeks" => d + chrono::Days::new(14),
            "year" => d + chrono::Months::new(12),
            _ => d + chrono::Months::new(1),
        };
        let times = std::iter::successors(Some(self.next), |d| Some(step(*d))).take_while(|d| *d <= until).count();
        Money::from_cents(self.amount.cents() * times as i64)
    }
}

/// Running spend through a month, day by day, next to the average of earlier months.
#[derive(Debug, PartialEq)]
pub struct Pace {
    /// Spent by the end of each day. After `as_of` the line carries on the way a typical month does.
    pub line: Vec<Money>,
    pub typical: Vec<Money>,
}

/// `this` and each of `earlier` are (day of month, spending) pairs; `days` is the length of this month.
/// None when there is no earlier month to compare with.
pub fn pace(this: &[(u32, Money)], earlier: &[Vec<(u32, Money)>], days: u32, as_of: u32) -> Option<Pace> {
    if earlier.is_empty() {
        return None;
    }
    // A longer earlier month folds its last days into this month's last day.
    let by = |rows: &[(u32, Money)], day: u32| rows.iter().filter(|(d, _)| (*d).min(days) <= day).map(|(_, v)| v.cents()).sum::<i64>();
    let typical: Vec<i64> = (1..=days).map(|day| earlier.iter().map(|m| by(m, day)).sum::<i64>() / earlier.len() as i64).collect();
    let at = as_of.clamp(1, days) as usize - 1;
    let so_far = by(this, as_of);
    let line = (1..=days).map(|day| if day <= as_of { by(this, day) } else { so_far + typical[day as usize - 1] - typical[at] });
    Some(Pace { line: line.map(Money::from_cents).collect(), typical: typical.into_iter().map(Money::from_cents).collect() })
}

/// Finds bills and subscriptions among money-out rows. A merchant counts when its charges are evenly spaced,
/// nearly the same amount each time (one price change is tolerated once there are four charges), and have not stopped.
/// "Stopped" is judged against the newest row, not today, because files are imported now and then.
pub fn recurring(rows: &[Row]) -> Vec<Recurring> {
    let Some(newest) = rows.iter().map(|r| r.date).max() else { return vec![] };
    let mut groups = std::collections::BTreeMap::<String, Vec<&Row>>::new();
    for r in rows.iter().filter(|r| r.amount < Money::ZERO) {
        groups.entry(merchant_key(&r.description)).or_default().push(r);
    }
    let mut found: Vec<Recurring> = groups
        .into_iter()
        .filter(|(key, _)| !key.is_empty())
        .filter_map(|(_, mut g)| {
            g.sort_by_key(|r| r.date);
            let g = &g[g.len().saturating_sub(8)..];
            let gaps: Vec<i64> = g.windows(2).map(|w| (w[1].date - w[0].date).num_days()).collect();
            let mut sorted = gaps.clone();
            sorted.sort();
            // (shortest gap, longest gap, typical gap, name, charges a year)
            let (lo, hi, days, every, yearly) = match *sorted.get(sorted.len() / 2)? {
                6..=8 => (6, 8, 7, "week", 52),
                13..=16 => (13, 16, 14, "two weeks", 26),
                26..=35 => (26, 35, 30, "month", 12),
                350..=380 => (350, 380, 365, "year", 1),
                _ => return None,
            };
            let cents: Vec<i64> = g.iter().map(|r| r.amount.abs().cents()).collect();
            let steady = cents.windows(2).filter(|w| (w[1] - w[0]).abs() * 20 <= w[0]).count();
            let (last, enough) = (g.last()?, g.len() >= if every == "year" { 2 } else { 3 });
            if !enough || gaps.iter().filter(|d| (lo..=hi).contains(*d)).count() * 5 < gaps.len() * 4 || steady + usize::from(gaps.len() >= 3) < gaps.len() || (newest - last.date).num_days() > days * 3 / 2 {
                return None;
            }
            let moved = (1..g.len()).rev().find(|&i| (cents[i] - cents[i - 1]).abs() * 100 > cents[i - 1]);
            Some(Recurring {
                name: last.description.clone(),
                amount: last.amount.abs(),
                every,
                next: match every {
                    "month" => last.date + chrono::Months::new(1),
                    "year" => last.date + chrono::Months::new(12),
                    _ => last.date + chrono::Duration::days(days),
                },
                monthly: last.amount.abs().mul_ratio(Decimal::from(yearly), Decimal::from(12)),
                change: moved.map(|i| (Money::from_cents(cents[i] - cents[i - 1]), g[i].date)),
            })
        })
        .collect();
    found.sort_by(|a, b| a.next.cmp(&b.next).then(b.amount.cmp(&a.amount)));
    found
}

/// True for ambiguous generic transfers (Interac e-Transfers, ATM/ABM withdrawals) that should never auto-create blanket rules.
pub fn is_generic_transfer(description: &str) -> bool {
    let d = format!(" {} ", normalize(description));
    ["e-transfer", "etransfer", "interac", "abm withdrawal", "atm withdrawal", "cash advance"]
        .iter()
        .any(|w| d.contains(&format!(" {w}")))
}

pub const DEFAULT_CATEGORIES: [(&str, &str); 18] = [
    ("Groceries", "EXPENSE"), ("Dining", "EXPENSE"), ("Food delivery", "EXPENSE"), ("Transport", "EXPENSE"), ("Housing and bills", "EXPENSE"),
    ("Health", "EXPENSE"), ("Fitness", "EXPENSE"), ("Shopping", "EXPENSE"), ("Entertainment", "EXPENSE"), ("Subscriptions", "EXPENSE"),
    ("Pets", "EXPENSE"), ("Education", "EXPENSE"), ("Personal care", "EXPENSE"), ("Travel", "EXPENSE"), ("Other", "EXPENSE"),
    ("Investments", "ALLOCATION"), ("Income", "INCOME"), ("Transfers", "TRANSFER"),
];

// First match wins, so narrow names ("uber eats") sit above broad ones ("uber").
const RULES: [(&str, &[&str]); 15] = [
    ("Investments", &["questrade", "wealthsimple", "investment"]),
    ("Transfers", &["payment thank you", "payment received", "credit card payment", "transfer", "e-transfer", "etransfer"]),
    ("Income", &["payroll", "direct deposit", "salary", "tax refund", "canada revenue", "interest paid"]),
    ("Food delivery", &["uber eats", "ubereats", "doordash", "skip the dishes", "skipthedishes", "instacart"]),
    ("Subscriptions", &["netflix", "spotify", "apple com bill", "google one", "youtube", "disney", "amazon prime", "prime video", "openai", "anthropic", "icloud", "microsoft", "adobe", "dropbox", "crave"]),
    ("Groceries", &["metro", "farm boy", "loblaw", "sobeys", "no frills", "freshco", "food basics", "superstore", "costco", "walmart", "whole foods", "t&t", "bulk barn", "grocery", "supermarket", "save on foods", "safeway", "iga"]),
    ("Dining", &["restaurant", "tim hortons", "starbucks", "mcdonald", "subway", "pizza", "sushi", "cafe", "coffee", "burger", "pub", "grill", "bistro", "kitchen", "bakery", "a&w", "wendy", "popeyes", "chipotle"]),
    ("Travel", &["air canada", "westjet", "airbnb", "hotel", "expedia", "booking com", "via rail", "porter air", "flair air"]),
    ("Transport", &["uber", "lyft", "taxi", "presto", "ttc", "translink", "stm", "go transit", "esso", "shell", "petro", "ultramar", "parking", "gas bar"]),
    ("Fitness", &["goodlife", "gym", "yoga", "fitness", "crossfit", "climbing"]),
    ("Pets", &["pet valu", "petsmart", "veterinar", "animal hospital"]),
    ("Health", &["shoppers drug", "rexall", "pharma", "dental", "medical", "clinic", "optom", "physio", "lifelabs"]),
    ("Entertainment", &["ticketmaster", "cineplex", "theatre", "cinema", "steam", "playstation", "nintendo", "concert"]),
    ("Housing and bills", &["rogers", "bell canada", "telus", "fido", "koodo", "hydro", "enbridge", "insurance", "rent", "internet", "property tax", "condo fee"]),
    ("Shopping", &["amazon", "amzn", "dollarama", "ikea", "winners", "best buy", "canadian tire", "home depot", "indigo", "sport chek", "uniqlo", "lululemon", "staples", "apple store"]),
];

/// A first guess at the category, from well-known Canadian merchant names.
pub fn guess_category(description: &str) -> Option<&'static str> {
    let d = format!(" {} ", normalize(description));
    RULES.iter().find(|(_, words)| words.iter().any(|w| d.contains(&format!(" {w}")))).map(|(category, _)| *category)
}

#[derive(Debug, PartialEq)]
pub enum Flow {
    Spending(Money),
    Allocation(Money),
    Income(Money),
    /// Transfers between your own accounts, and deposits nobody has labelled yet.
    Ignored,
}

/// What a transaction means for the monthly totals. A refund in an expense category lowers spending.
pub fn flow(amount: Money, category_kind: Option<&str>) -> Flow {
    match category_kind {
        Some("EXPENSE") => Flow::Spending(-amount),
        Some("ALLOCATION") => Flow::Allocation(-amount),
        Some("INCOME") => Flow::Income(amount),
        None if amount < Money::ZERO => Flow::Spending(-amount),
        _ => Flow::Ignored,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(date: &str, description: &str, cents: i64) -> Row {
        Row { date: date.parse().unwrap(), description: description.into(), amount: Money::from_cents(cents) }
    }

    #[test]
    fn reads_scotiabank_with_a_debit_credit_column() {
        let csv = "Filter,Date,Description,Sub-description,Status,Type of Transaction,Amount\n,2025-03-02,\"METRO #123, TORONTO\",Groceries,Posted,Debit,54.20\n,2025-03-03,PAYROLL DEP,ACME,Posted,Credit,2000.00\n";
        assert_eq!(parse_bank_csv(csv).unwrap(), Parsed { bank: "Scotiabank", accounts: vec![String::new(); 2], rows: vec![row("2025-03-02", "METRO #123, TORONTO Groceries", -5420), row("2025-03-03", "PAYROLL DEP ACME", 200_000)] });
    }

    #[test]
    fn reads_rbc_signed_amounts_and_bmo_with_a_note_above_the_header() {
        let rbc = "Account Type,Account Number,Transaction Date,Cheque Number,Description 1,Description 2,CAD$,USD$\nChequing,123,3/5/2025,,UBER EATS,TORONTO,-23.10,\nChequing,123,3/6/2025,,PAYROLL,,\"1,500.00\",\n";
        assert_eq!(parse_bank_csv(rbc).unwrap(), Parsed { bank: "RBC", accounts: vec!["123".into(); 2], rows: vec![row("2025-03-05", "UBER EATS TORONTO", -2310), row("2025-03-06", "PAYROLL", 150_000)] });

        let bmo = "Following data is valid as of 20250310\n\nFirst Bank Card,Transaction Type,Date Posted, Transaction Amount,Description\n'500766',DEBIT,20250307,-12.5,TIM HORTONS\n";
        assert_eq!(parse_bank_csv(bmo).unwrap(), Parsed { bank: "BMO", accounts: vec!["500766".into()], rows: vec![row("2025-03-07", "TIM HORTONS", -1250)] });
    }

    #[test]
    fn reads_files_with_no_header_row() {
        let td = "03/08/2025,SHOPPERS DRUG MART,18.99,,1200.00\n03/09/2025,E-TRANSFER,,250.00,1450.00\n";
        assert_eq!(parse_bank_csv(td).unwrap().rows, vec![row("2025-03-08", "SHOPPERS DRUG MART", -1899), row("2025-03-09", "E-TRANSFER", 25_000)]);
        assert!(parse_bank_csv("hello,world\n").is_err());
    }

    #[test]
    fn guesses_categories_narrow_names_first() {
        assert_eq!(guess_category("UBER* EATS 8842 TORONTO"), Some("Food delivery"));
        assert_eq!(guess_category("UBER TRIP HELP.UBER.COM"), Some("Transport"));
        assert_eq!(guess_category("METRO #123"), Some("Groceries"));
        assert_eq!(guess_category("SUBMETRO SUPPLY"), None, "matches from the start of a word, not fragments inside one");
        assert_eq!(guess_category("PAYMENT THANK YOU"), Some("Transfers"));
        assert_eq!(merchant_key("SHOPPERS DRUG MART #1234 TORONTO ON"), "shoppers drug");
    }

    #[test]
    fn finds_bills_by_their_rhythm_and_steady_amount() {
        let monthly = |name: &str, months: std::ops::Range<u32>, cents: i64| months.map(|m| row(&format!("2025-{m:02}-05"), name, cents)).collect::<Vec<_>>();
        let mut rows = monthly("NETFLIX.COM", 1..5, -1799);
        rows.extend(monthly("NETFLIX.COM", 5..10, -2099)); // the price went up in May
        rows.extend(monthly("OLD GYM", 1..5, -5000)); // stopped in April
        rows.extend(monthly("METRO #1", 1..10, -9000).into_iter().enumerate().map(|(i, r)| Row { amount: Money::from_cents(-9000 - 2000 * (i as i64 % 3)), ..r })); // monthly, but a different amount each time
        rows.extend((1..10).flat_map(|m| [row(&format!("2025-{m:02}-02"), "CAFE X", -500), row(&format!("2025-{m:02}-23"), "CAFE X", -500)])); // no steady rhythm
        rows.extend(monthly("PAYROLL", 1..10, 300_000)); // money in is never a bill
        rows.extend([row("2024-09-20", "DOMAIN RENEWAL", -2500), row("2025-09-20", "DOMAIN RENEWAL", -2500)]);

        let found = recurring(&rows);
        assert_eq!(found.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), vec!["NETFLIX.COM", "DOMAIN RENEWAL"]);
        assert_eq!(found[0], Recurring { name: "NETFLIX.COM".into(), amount: Money::from_cents(2099), every: "month", next: "2025-10-05".parse().unwrap(), monthly: Money::from_cents(2099), change: Some((Money::from_cents(300), "2025-05-05".parse().unwrap())) });
        assert_eq!((found[1].every, found[1].monthly, found[1].change), ("year", Money::from_cents(208), None));
    }

    #[test]
    fn pace_follows_a_typical_month_after_today_and_bills_count_until_month_end() {
        let m = Money::from_cents;
        // Two earlier months: rent on the 1st, then 100 on the 10th or 300 on the 31st.
        let earlier = vec![vec![(1, m(1000)), (10, m(100))], vec![(1, m(1000)), (31, m(300))]];
        let p = pace(&[(1, m(1000)), (5, m(400))], &earlier, 30, 5).unwrap();
        assert_eq!((p.typical[0], p.typical[9], p.typical[29]), (m(1000), m(1050), m(1200)));
        assert_eq!((p.line[0], p.line[4], p.line[9], p.line[29]), (m(1000), m(1400), m(1450), m(1600)), "400 over so far, and the rest of the month as usual");
        assert_eq!(pace(&[], &[], 30, 5), None);

        let bill = |every, next: &str| Recurring { name: "X".into(), amount: m(500), every, next: next.parse().unwrap(), monthly: m(0), change: None };
        let end = "2025-03-31".parse().unwrap();
        assert_eq!((bill("week", "2025-03-12").due_by(end), bill("month", "2025-03-31").due_by(end), bill("month", "2025-04-01").due_by(end)), (m(1500), m(500), m(0)));
    }

    #[test]
    fn refunds_lower_spending_and_transfers_are_left_out() {
        let m = Money::from_cents;
        assert_eq!(flow(m(-5000), Some("EXPENSE")), Flow::Spending(m(5000)));
        assert_eq!(flow(m(2000), Some("EXPENSE")), Flow::Spending(m(-2000)));
        assert_eq!(flow(m(-5000), Some("ALLOCATION")), Flow::Allocation(m(5000)));
        assert_eq!(flow(m(-5000), None), Flow::Spending(m(5000)));
        assert_eq!(flow(m(5000), None), Flow::Ignored);
        assert_eq!(flow(m(-90_000), Some("TRANSFER")), Flow::Ignored);
        assert_eq!(flow(m(300_000), Some("INCOME")), Flow::Income(m(300_000)));
    }

    #[test]
    fn payroll_calendar_produces_27_paydays_and_3_pay_months_in_2027() {
        let sched = PayrollSchedule {
            frequency: PayFrequency::Biweekly,
            amount: Money::from_cents(381_741),
            anchor: "2026-12-04".parse().unwrap(),
            first_day: 15,
            second_day: 31,
        };
        let counts: Vec<usize> = (1..=12).map(|m| sched.paydays_in_month(2027, m).len()).collect();
        assert_eq!(counts, vec![3, 2, 2, 2, 2, 2, 3, 2, 2, 2, 2, 3]);
        assert_eq!(counts.iter().sum::<usize>(), 27);
        let semi = PayrollSchedule { frequency: PayFrequency::Semimonthly, ..sched };
        assert_eq!(semi.paydays_in_month(2024, 2), vec!["2024-02-15".parse().unwrap(), "2024-02-29".parse().unwrap()]);
    }

    #[test]
    fn rule_keyword_uses_detail_for_generic_bank_verbs() {
        assert_eq!(rule_keyword("POS Purchase", "Opos Questrade           Visa"), "questrade visa");
        assert_eq!(rule_keyword("Bill Payment Wyse Meter Solutions", "Wyse Meter Solutions"), "wyse meter");
        assert_eq!(rule_keyword("Bill Payment Wyse Meter Solutions", ""), "wyse meter");
        assert_eq!(rule_keyword("POPEYES #12372", "Toronto On (Apple Pay)"), "popeyes");
    }
}
