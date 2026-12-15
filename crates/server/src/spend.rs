//! Everyday spending: bank-file import, 2-tier budgets, payroll planning, and ledger search.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{body::Bytes, Json};
use calamine::{Data, DataType, Reader};
use chrono::{Datelike, Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use stash_core::spend::{
    flow, guess_category, is_generic_transfer, merchant_key, normalize, pace,
    parse_bank_csv_with_kind, parse_bank_rows_detailed, recurring, rule_keyword, DetailedParsed, Flow,
    PayFrequency, PayrollSchedule, SourceKind, DEFAULT_CATEGORIES,
};
use stash_core::Money;

use crate::auth::AuthUser;
use crate::xlsx::{build_workbook, csv_cell, Cell, Sheet};
use crate::{Api, ApiError, AppState};

#[derive(Serialize, sqlx::FromRow, Clone)]
struct CategoryGroup {
    id: i64,
    name: String,
    kind: String,
    color: String,
    sort_order: i32,
}

#[derive(Serialize, sqlx::FromRow, Clone)]
struct Category {
    id: i64,
    name: String,
    kind: String,
    budget_cents: Option<i64>,
    group_id: Option<i64>,
    basis: String,
    sort_order: i32,
}

const DEFAULT_GROUPS: [(&str, &str, &str, i32); 6] = [
    ("Essential living", "EXPENSE", "#2563eb", 1),
    ("Lifestyle", "EXPENSE", "#6a3fd0", 2),
    ("Travel", "EXPENSE", "#0d9488", 3),
    ("Investments & savings", "ALLOCATION", "#0c7d47", 4),
    ("Income", "INCOME", "#0c7d47", 5),
    ("Transfers", "TRANSFER", "#64748b", 6),
];

fn default_group_for(name: &str, kind: &str) -> &'static str {
    match (name, kind) {
        ("Groceries" | "Housing and bills" | "Transport" | "Health", _) => "Essential living",
        ("Travel", _) => "Travel",
        (_, "ALLOCATION") => "Investments & savings",
        (_, "INCOME") => "Income",
        (_, "TRANSFER") => "Transfers",
        _ => "Lifestyle",
    }
}

async fn groups(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<Vec<CategoryGroup>> {
    let load = || {
        sqlx::query_as("SELECT id, name, kind, color, sort_order FROM category_groups WHERE user_id = $1 ORDER BY sort_order, id")
            .bind(user_id)
            .fetch_all(db)
    };
    let found: Vec<CategoryGroup> = load().await?;
    if !found.is_empty() {
        return Ok(found);
    }
    let names: Vec<&str> = DEFAULT_GROUPS.iter().map(|g| g.0).collect();
    let kinds: Vec<&str> = DEFAULT_GROUPS.iter().map(|g| g.1).collect();
    let colors: Vec<&str> = DEFAULT_GROUPS.iter().map(|g| g.2).collect();
    let orders: Vec<i32> = DEFAULT_GROUPS.iter().map(|g| g.3).collect();
    sqlx::query("INSERT INTO category_groups (user_id, name, kind, color, sort_order) SELECT $1, * FROM UNNEST($2::text[], $3::text[], $4::text[], $5::int[]) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(&names)
        .bind(&kinds)
        .bind(&colors)
        .bind(&orders)
        .execute(db)
        .await?;
    load().await
}

/// The user's categories, created from the defaults the first time they are needed.
async fn categories(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<Vec<Category>> {
    let group_rows = groups(db, user_id).await?;
    let load = || {
        sqlx::query_as("SELECT id, name, kind, budget_cents, group_id, basis, sort_order FROM categories WHERE user_id = $1 ORDER BY sort_order, kind, name")
            .bind(user_id)
            .fetch_all(db)
    };
    let mut found: Vec<Category> = load().await?;
    if !found.is_empty() {
        if found.iter().any(|c| c.group_id.is_none()) {
            for c in &found {
                if c.group_id.is_none() {
                    let target = default_group_for(&c.name, &c.kind);
                    if let Some(gid) = group_rows.iter().find(|g| g.name == target).map(|g| g.id) {
                        sqlx::query("UPDATE categories SET group_id = $1 WHERE id = $2 AND user_id = $3 AND group_id IS NULL")
                            .bind(gid)
                            .bind(c.id)
                            .bind(user_id)
                            .execute(db)
                            .await?;
                    }
                }
            }
            found = load().await?;
        }
        return Ok(found);
    }
    let group_id_for = |name: &str, kind: &str| -> Option<i64> {
        let target = default_group_for(name, kind);
        group_rows.iter().find(|g| g.name == target).map(|g| g.id)
    };
    let names: Vec<&str> = DEFAULT_CATEGORIES.iter().map(|(n, _)| *n).collect();
    let kinds: Vec<&str> = DEFAULT_CATEGORIES.iter().map(|(_, k)| *k).collect();
    let group_ids: Vec<Option<i64>> = DEFAULT_CATEGORIES.iter().map(|(n, k)| group_id_for(n, k)).collect();
    let orders: Vec<i32> = (1..=DEFAULT_CATEGORIES.len() as i32).collect();
    sqlx::query("INSERT INTO categories (user_id, name, kind, group_id, sort_order) SELECT $1, * FROM UNNEST($2::text[], $3::text[], $4::bigint[], $5::int[]) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(&names)
        .bind(&kinds)
        .bind(&group_ids)
        .bind(&orders)
        .execute(db)
        .await?;
    load().await
}

async fn rules(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<Vec<(i64, String, i64)>> {
    sqlx::query_as("SELECT id, keyword, category_id FROM category_rules WHERE user_id = $1 ORDER BY length(keyword) DESC")
        .bind(user_id)
        .fetch_all(db)
        .await
}

async fn redirects(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<HashMap<String, i64>> {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT from_name, category_id FROM category_redirects WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().collect())
}

/// The user's own rules win; otherwise a guess from well-known merchant names (following redirects if deleted).
fn categorize(
    description: &str,
    detail: &str,
    amount: Money,
    rules: &[(i64, String, i64)],
    cats: &[Category],
    redirects: &HashMap<String, i64>,
) -> Option<i64> {
    let combined = if detail.is_empty() {
        description.to_owned()
    } else {
        format!("{description} {detail}")
    };
    let words = format!(" {}", normalize(&combined));
    if let Some((_, _, category)) = rules.iter().find(|(_, keyword, _)| words.contains(&format!(" {keyword}"))) {
        return Some(*category);
    }
    let guessed_name = guess_category(&combined)?;
    let cat = cats
        .iter()
        .find(|c| c.name == guessed_name)
        .or_else(|| redirects.get(guessed_name).and_then(|id| cats.iter().find(|c| c.id == *id)))?;
    // Money going out is never income, whatever the description says.
    (cat.kind != "INCOME" || amount > Money::ZERO).then_some(cat.id)
}

fn fingerprint(date: NaiveDate, amount: Money, description: &str) -> String {
    format!("{date}|{}|{}", amount.cents(), description.to_lowercase())
}

#[derive(sqlx::FromRow, Serialize)]
struct Row {
    id: i64,
    date: NaiveDate,
    description: String,
    detail: String,
    txn_type: String,
    amount_cents: i64,
    category_id: Option<i64>,
    source: String,
}

#[derive(sqlx::FromRow, Serialize)]
struct PayrollRow {
    frequency: String,
    amount_cents: i64,
    anchor_date: NaiveDate,
    first_day: i32,
    second_day: i32,
}

impl PayrollRow {
    fn to_schedule(&self) -> PayrollSchedule {
        let frequency = match self.frequency.as_str() {
            "weekly" => PayFrequency::Weekly,
            "semimonthly" => PayFrequency::Semimonthly,
            "monthly" => PayFrequency::Monthly,
            _ => PayFrequency::Biweekly,
        };
        PayrollSchedule {
            frequency,
            amount: Money::from_cents(self.amount_cents),
            anchor: self.anchor_date,
            first_day: self.first_day as u32,
            second_day: self.second_day as u32,
        }
    }
}

#[derive(sqlx::FromRow, Serialize)]
struct ExtraIncomeRow {
    id: i64,
    date: NaiveDate,
    label: String,
    amount_cents: i64,
}

async fn load_payroll(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<PayrollRow> {
    let row: Option<PayrollRow> = sqlx::query_as(
        "SELECT frequency, amount_cents, anchor_date, first_day, second_day FROM spend_payroll WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await?;
    Ok(row.unwrap_or(PayrollRow {
        frequency: "biweekly".into(),
        amount_cents: 0,
        anchor_date: NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(),
        first_day: 15,
        second_day: 31,
    }))
}

#[derive(Deserialize)]
pub struct OverviewQuery {
    month: Option<String>,
    period: Option<String>,
    year: Option<i32>,
}

pub async fn overview(State(st): State<AppState>, user: AuthUser, Query(q): Query<OverviewQuery>) -> Api<Json<Value>> {
    let group_rows = groups(&st.db, user.id).await?;
    let cats = categories(&st.db, user.id).await?;
    let payroll = load_payroll(&st.db, user.id).await?;
    let schedule = payroll.to_schedule();
    let extras: Vec<ExtraIncomeRow> = sqlx::query_as("SELECT id, date, label, amount_cents FROM spend_extra_income WHERE user_id = $1 ORDER BY date, id")
        .bind(user.id)
        .fetch_all(&st.db)
        .await?;

    let latest: (Option<NaiveDate>, Option<NaiveDate>, NaiveDate) = sqlx::query_as(
        "SELECT max(date), min(date), (now() AT TIME ZONE 'America/Toronto')::date FROM spend_txns WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_one(&st.db)
    .await?;
    let today = latest.2;

    let period = match q.period.as_deref() {
        Some("year") => "year",
        Some("all") => "all",
        _ => "month",
    };

    let first = q
        .month
        .as_deref()
        .and_then(|m| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok())
        .or_else(|| q.year.and_then(|y| NaiveDate::from_ymd_opt(y, 1, 1)))
        .or(latest.0)
        .unwrap_or(today)
        .with_day(1)
        .ok_or(ApiError::invalid("Unknown month."))?;
    let selected_year = q.year.unwrap_or_else(|| first.year()).clamp(1900, 2199);

    let (period_from, period_until) = match period {
        "year" => (
            NaiveDate::from_ymd_opt(selected_year, 1, 1).unwrap(),
            NaiveDate::from_ymd_opt(selected_year + 1, 1, 1).unwrap(),
        ),
        "all" => (
            latest.1.unwrap_or(first).with_day(1).unwrap(),
            latest.0.unwrap_or(first).with_day(1).unwrap() + Months::new(1),
        ),
        _ => (first, first + Months::new(1)),
    };

    // Load whichever is wider: the 12-month window ending at `first`, the selected `selected_year`, or `period_from..period_until`.
    let year_start = NaiveDate::from_ymd_opt(selected_year, 1, 1).unwrap();
    let year_end = NaiveDate::from_ymd_opt(selected_year + 1, 1, 1).unwrap();
    let (trend_from, trend_until) = (first - Months::new(11), first + Months::new(1));
    let load_from = trend_from.min(year_start).min(period_from);
    let load_until = trend_until.max(year_end).max(period_until);

    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, date, description, detail, txn_type, amount_cents, category_id, source FROM spend_txns WHERE user_id = $1 AND date >= $2 AND date < $3 ORDER BY date DESC, id DESC",
    )
    .bind(user.id)
    .bind(load_from)
    .bind(load_until)
    .fetch_all(&st.db)
    .await?;

    let kinds: HashMap<i64, &str> = cats.iter().map(|c| (c.id, c.kind.as_str())).collect();
    let key = |d: NaiveDate| d.format("%Y-%m").to_string();
    let mut trend: BTreeMap<String, (Money, Money, Money)> = (0..12)
        .map(|i| (key(trend_from + Months::new(i)), (Money::ZERO, Money::ZERO, Money::ZERO)))
        .collect();
    let mut spent = HashMap::<Option<i64>, Money>::new();
    let mut unlabelled = 0u32;
    let mut spending_total = Money::ZERO;
    let mut income_total = Money::ZERO;
    let mut allocated_total = Money::ZERO;
    let mut transfers_excluded = Money::ZERO;
    let mut daily = BTreeMap::<String, Vec<(u32, Money)>>::new();

    // Per-month actuals for the 12-month view of `selected_year`.
    let mut month_actuals = [(Money::ZERO, Money::ZERO, Money::ZERO, 0usize); 12]; // (spend, income, alloc, count)

    for r in &rows {
        let in_period = r.date >= period_from && r.date < period_until;
        let kind = r.category_id.and_then(|id| kinds.get(&id).copied());
        let flow_val = flow(Money::from_cents(r.amount_cents), kind);

        if r.date >= year_start && r.date < year_end {
            let idx = (r.date.month() - 1) as usize;
            month_actuals[idx].3 += 1;
            match flow_val {
                Flow::Spending(v) => month_actuals[idx].0 += v,
                Flow::Income(v) => month_actuals[idx].1 += v,
                Flow::Allocation(v) => month_actuals[idx].2 += v,
                Flow::Ignored => {}
            }
        }

        if let Some(m_entry) = trend.get_mut(&key(r.date)) {
            match flow_val {
                Flow::Spending(v) => {
                    m_entry.0 += v;
                    daily.entry(key(r.date)).or_default().push((r.date.day(), v));
                }
                Flow::Income(v) => m_entry.1 += v,
                Flow::Allocation(v) => m_entry.2 += v,
                Flow::Ignored => {}
            }
        }

        if in_period {
            unlabelled += u32::from(r.category_id.is_none());
            match flow_val {
                Flow::Spending(v) => {
                    spending_total += v;
                    *spent.entry(r.category_id).or_default() += v;
                }
                Flow::Income(v) => income_total += v,
                Flow::Allocation(v) => {
                    allocated_total += v;
                    *spent.entry(r.category_id).or_default() += v;
                }
                Flow::Ignored => {
                    if kind == Some("TRANSFER") {
                        transfers_excluded += Money::from_cents(r.amount_cents);
                    }
                }
            }
        }
    }

    let rule_rows = rules(&st.db, user.id).await?;

    // Count months and paydays inside `period_from..period_until` for target scaling.
    let changes: Vec<(i64, NaiveDate, Option<i64>, String)> = sqlx::query_as(
        "SELECT category_id, effective, budget_cents, basis FROM budget_months WHERE user_id = $1 ORDER BY effective")
        .bind(user.id).fetch_all(&st.db).await?;
    let mut history = HashMap::<i64, BTreeMap<NaiveDate, (Option<i64>, String)>>::new();
    for (id, date, cents, basis) in changes {
        history.entry(id).or_default().insert(date, (cents, basis));
    }
    let budget = |c: &Category, date: NaiveDate| {
        history.get(&c.id).and_then(|lines| lines.range(..=date).next_back())
            .map_or((c.budget_cents, c.basis == "PAYCHEQUE"), |(_, (v, basis))| (*v, basis == "PAYCHEQUE"))
    };
    let monthly_target = |c: &Category, date: NaiveDate, pays: i64| {
        let (cents, per_pay) = budget(c, date);
        cents.map(|v| if per_pay { v * pays } else { v })
    };
    let mut targets = HashMap::<i64,i64>::new();
    let mut period_months = 0i64;
    let mut period_paydays = 0i64;
    let mut cur = period_from;
    while cur < period_until {
        period_months += 1;
        let pays = schedule.paydays_in_month(cur.year(), cur.month()).len() as i64;
        period_paydays += pays;
        for c in &cats {
            if let Some(v) = monthly_target(c, cur, pays) {
                *targets.entry(c.id).or_default() += v;
            }
        }
        cur = cur + Months::new(1);
    }
    let extra_in_period: i64 = extras
        .iter()
        .filter(|e| e.date >= period_from && e.date < period_until)
        .map(|e| e.amount_cents)
        .sum();
    let planned_income_cents = period_paydays * payroll.amount_cents + extra_in_period;

    let planned_expenses_cents: i64 = cats
        .iter()
        .filter(|c| c.kind == "EXPENSE")
        .filter_map(|c| targets.get(&c.id).copied())
        .sum();
    let planned_allocations_cents: i64 = cats
        .iter()
        .filter(|c| c.kind == "ALLOCATION")
        .filter_map(|c| targets.get(&c.id).copied())
        .sum();

    // Bills and subscriptions, judged on the two years up to the newest row whatever month is on screen.
    let outgoing: Vec<(NaiveDate, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT date, description, amount_cents, category_id FROM spend_txns WHERE user_id = $1 AND amount_cents < 0 AND date > $2 ORDER BY date",
    )
    .bind(user.id)
    .bind(latest.0.unwrap_or(first) - Months::new(26))
    .fetch_all(&st.db)
    .await?;
    let bills = recurring(
        &outgoing
            .iter()
            .filter(|(_, _, _, category)| !matches!(category.and_then(|id| kinds.get(&id).copied()), Some("TRANSFER" | "INCOME" | "ALLOCATION")))
            .map(|(date, description, cents, _)| stash_core::spend::Row {
                date: *date,
                description: description.clone(),
                amount: Money::from_cents(*cents),
            })
            .collect::<Vec<_>>(),
    );
    let label_of = |name: &str| outgoing.iter().rev().find(|(_, d, _, _)| d == name).and_then(|(_, _, _, category)| *category);

    // Pace & Left to spend apply only to `month` view for the active month.
    let month_end = first + Months::new(1);
    let last_day = month_end.pred_opt().unwrap_or(first);
    let newest_here = Some(today).filter(|d| *d >= first && *d < month_end);
    let as_of = newest_here.unwrap_or(last_day).day();
    let this_month = daily.remove(&key(first)).unwrap_or_default();
    let earlier: Vec<Vec<(u32, Money)>> = daily.into_values().rev().take(6).collect();
    let paced = (period == "month" && first <= today).then(|| pace(&this_month, &earlier, last_day.day(), as_of)).flatten();

    let (month_spending, month_income, _) = trend.get(&key(first)).copied().unwrap_or_default();
    let left = match newest_here.filter(|d| period == "month" && *d < last_day && latest.0.is_some_and(|seen| seen >= first)) {
        Some(now_day) => {
            let expected = if payroll.amount_cents > 0 {
                let pays_here = schedule.paydays_in_month(first.year(), first.month()).len() as i64;
                let extra_here: i64 = extras.iter().filter(|e| e.date >= first && e.date < month_end).map(|e| e.amount_cents).sum();
                Money::from_cents(pays_here * payroll.amount_cents + extra_here).max(month_income)
            } else {
                let usual: Vec<i64> = trend.iter().rev().skip(1).map(|(_, (_, i, _))| i.cents()).filter(|c| *c > 0).take(3).collect();
                Money::from_cents(usual.iter().sum::<i64>() / usual.len().max(1) as i64).max(month_income)
            };
            let due: Money = bills.iter().map(|b| b.due_by(last_day)).sum();
            let (goals,): (i64,) = sqlx::query_as("SELECT (COALESCE(sum(amount_cents), 0) / 6)::bigint FROM transactions WHERE user_id = $1 AND kind IN ('DEPOSIT', 'WITHDRAWAL') AND date <= CURRENT_DATE AND date > CURRENT_DATE - 183 AND account_id IN (SELECT unnest(account_ids) FROM goals WHERE user_id = $1)")
                .bind(user.id)
                .fetch_one(&st.db)
                .await?;
            let goals = Money::from_cents(goals.max(0));
            let days_left = (last_day - now_day).num_days();
            let left = expected - month_spending - due - goals;
            (expected.cents() > 0).then(|| {
                json!({
                    "income_cents": expected, "income_is_expected": expected > month_income, "bills_cents": due, "goals_cents": goals,
                    "left_cents": left, "days_left": days_left, "per_day_cents": left.cents().max(0) / days_left,
                })
            })
        }
        None => None,
    };

    let months_12: Vec<Value> = (1..=12u32)
        .map(|m| {
            let m_start = NaiveDate::from_ymd_opt(selected_year, m, 1).unwrap();
            let m_end = m_start + Months::new(1);
            let paydays = schedule.paydays_in_month(selected_year, m);
            let extra_m: i64 = extras.iter().filter(|e| e.date >= m_start && e.date < m_end).map(|e| e.amount_cents).sum();
            let plan_inc = paydays.len() as i64 * payroll.amount_cents + extra_m;
            let exp_tgt: i64 = cats.iter().filter(|c| c.kind == "EXPENSE").filter_map(|c| monthly_target(c, m_start, paydays.len() as i64)).sum();
            let alloc_tgt: i64 = cats.iter().filter(|c| c.kind == "ALLOCATION").filter_map(|c| monthly_target(c, m_start, paydays.len() as i64)).sum();
            let (act_spend, act_inc, act_alloc, tx_count) = month_actuals[(m - 1) as usize];
            json!({
                "month": format!("{selected_year}-{m:02}"),
                "paydays": paydays,
                "payday_count": paydays.len(),
                "txn_count": tx_count,
                "future": tx_count == 0 && m_start > today.with_day(1).unwrap(),
                "planned_income_cents": plan_inc,
                "recorded_income_cents": act_inc,
                "expense_target_cents": exp_tgt,
                "actual_expenses_cents": act_spend,
                "allocation_target_cents": alloc_tgt,
                "actual_allocations_cents": act_alloc,
            })
        })
        .collect();

    Ok(Json(json!({
        "left": left,
        "coverage_date": latest.0,
        "pace": paced.map(|p| json!({ "as_of_day": as_of, "line": p.line, "typical": p.typical })),
        "recurring": {
            "monthly_cents": bills.iter().map(|b| b.monthly).sum::<Money>(),
            "items": bills.iter().map(|b| {
                let bkey = merchant_key(&b.name);
                let month_dates: Vec<NaiveDate> = outgoing
                    .iter()
                    .filter(|(d, desc, _, _)| *d >= period_from && *d < period_until && merchant_key(desc) == bkey)
                    .map(|(d, _, _, _)| *d)
                    .collect();
                let last_date = outgoing
                    .iter()
                    .rev()
                    .find(|(_, desc, _, _)| merchant_key(desc) == bkey)
                    .map(|(d, _, _, _)| *d);
                json!({
                    "name": b.name, "amount_cents": b.amount, "every": b.every, "next": b.next, "category_id": label_of(&b.name),
                    "month_dates": month_dates, "last_date": last_date,
                    "change_cents": b.change.map(|(by, _)| by), "changed_on": b.change.map(|(_, on)| on),
                })
            }).collect::<Vec<_>>(),
        },
        "month": key(first),
        "period": period,
        "year": selected_year,
        "period_months": period_months,
        "period_paydays": period_paydays,
        "spending_cents": spending_total,
        "income_cents": income_total,
        "allocated_cents": allocated_total,
        "saved_cents": income_total - spending_total,
        "savings_rate": (income_total.cents() > 0).then(|| (income_total - spending_total).cents() as f64 / income_total.cents() as f64),
        "planned_income_cents": planned_income_cents,
        "planned_expenses_cents": planned_expenses_cents,
        "planned_allocations_cents": planned_allocations_cents,
        "unlabelled": unlabelled,
        "unlabelled_spending_cents": spent.get(&None).copied().unwrap_or_default(),
        "reconciliation": {
            "transfers_cents": transfers_excluded,
            "unlabelled_count": unlabelled,
        },
        "groups": group_rows.iter().map(|g| {
            let group_cats: Vec<&Category> = cats.iter().filter(|c| c.group_id == Some(g.id)).collect();
            let target: i64 = group_cats.iter().filter_map(|c| targets.get(&c.id).copied()).sum();
            let actual: i64 = group_cats.iter().map(|c| spent.get(&Some(c.id)).copied().unwrap_or_default().cents()).sum();
            json!({
                "id": g.id, "name": g.name, "kind": g.kind, "color": g.color, "sort_order": g.sort_order,
                "target_cents": target, "spent_cents": actual,
            })
        }).collect::<Vec<_>>(),
        "categories": cats.iter().map(|c| json!({
            "id": c.id, "name": c.name, "kind": c.kind, "group_id": c.group_id, "basis": if budget(c, first).1 { "PAYCHEQUE" } else { "MONTHLY" }, "sort_order": c.sort_order,
            "budget_cents": budget(c, first).0,
            "target_cents": targets.get(&c.id).copied(),
            "spent_cents": spent.get(&Some(c.id)).copied().unwrap_or_default(),
        })).collect::<Vec<_>>(),
        "trend": trend.iter().map(|(m, (s, i, a))| json!({ "month": m, "spending_cents": s, "income_cents": i, "allocated_cents": a })).collect::<Vec<_>>(),
        "months_12": months_12,
        "payroll": payroll,
        "extra_income": extras,
        "txns": rows.iter().filter(|r| r.date >= period_from && r.date < period_until).take(500).collect::<Vec<_>>(),
        "rules": rule_rows.iter().map(|(id, keyword, category)| json!({ "id": id, "keyword": keyword, "category_id": category })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct TxnSearchQuery {
    q: Option<String>,
    source: Option<String>,
    category: Option<String>,
    month: Option<String>,
    year: Option<i32>,
    all_dates: Option<bool>,
    page: Option<i64>,
}

async fn query_txns(db: &sqlx::PgPool, user_id: i64, q: &TxnSearchQuery) -> Api<Vec<Row>> {
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT id, date, description, detail, txn_type, amount_cents, category_id, source FROM spend_txns WHERE user_id = $1 ORDER BY date DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?;

    if !q.all_dates.unwrap_or(false) {
        if let Some(m) = q.month.as_deref().and_then(|s| NaiveDate::parse_from_str(&format!("{s}-01"), "%Y-%m-%d").ok()) {
            let end = m + Months::new(1);
            rows.retain(|r| r.date >= m && r.date < end);
        } else if let Some(y) = q.year {
            rows.retain(|r| r.date.year() == y);
        }
    }
    if let Some(src) = q.source.as_deref().filter(|s| !s.is_empty()) {
        rows.retain(|r| r.source.eq_ignore_ascii_case(src));
    }
    if let Some(cat) = q.category.as_deref().filter(|s| !s.is_empty()) {
        if cat == "none" {
            rows.retain(|r| r.category_id.is_none());
        } else if let Ok(cid) = cat.parse::<i64>() {
            rows.retain(|r| r.category_id == Some(cid));
        }
    }
    if let Some(needle) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let lower = needle.to_lowercase();
        rows.retain(|r| {
            r.description.to_lowercase().contains(&lower)
                || r.detail.to_lowercase().contains(&lower)
                || r.date.to_string().contains(&lower)
        });
    }
    Ok(rows)
}

pub async fn search_txns(State(st): State<AppState>, user: AuthUser, Query(q): Query<TxnSearchQuery>) -> Api<Json<Value>> {
    let rows = query_txns(&st.db, user.id, &q).await?;
    let total = rows.len();
    let page_size = 40usize;
    let page = q.page.unwrap_or(1).max(1) as usize;
    let slice: Vec<&Row> = rows.iter().skip((page - 1) * page_size).take(page_size).collect();
    Ok(Json(json!({ "total": total, "page": page, "page_size": page_size, "rows": slice })))
}

pub async fn export_txns_csv(State(st): State<AppState>, user: AuthUser, Query(q): Query<TxnSearchQuery>) -> Api<impl IntoResponse> {
    let cats = categories(&st.db, user.id).await?;
    let names: HashMap<i64, &str> = cats.iter().map(|c| (c.id, c.name.as_str())).collect();
    let rows = query_txns(&st.db, user.id, &q).await?;
    let mut lines = vec!["Date,Source,Description,Detail,Type,Amount CAD,Category".to_owned()];
    for r in rows {
        let cat = r.category_id.and_then(|id| names.get(&id).copied()).unwrap_or("Unlabelled");
        lines.push(
            [
                r.date.to_string(),
                csv_cell(&r.source),
                csv_cell(&r.description),
                csv_cell(&r.detail),
                csv_cell(&r.txn_type),
                Money::from_cents(r.amount_cents).to_string(),
                csv_cell(cat),
            ]
            .join(","),
        );
    }
    Ok((
        [(CONTENT_TYPE, "text/csv;charset=utf-8"), (CONTENT_DISPOSITION, "attachment; filename=\"spending-ledger.csv\"")],
        lines.join("\r\n"),
    ))
}

pub async fn export_txns_xlsx(State(st): State<AppState>, user: AuthUser, Query(q): Query<TxnSearchQuery>) -> Api<impl IntoResponse> {
    let group_rows = groups(&st.db, user.id).await?;
    let cats = categories(&st.db, user.id).await?;
    let group_names: HashMap<i64, &str> = group_rows.iter().map(|g| (g.id, g.name.as_str())).collect();
    let cat_meta: HashMap<i64, (&str, &str)> = cats
        .iter()
        .map(|c| {
            let gname = c.group_id.and_then(|gid| group_names.get(&gid).copied()).unwrap_or("");
            (c.id, (c.name.as_str(), gname))
        })
        .collect();
    let rows = query_txns(&st.db, user.id, &q).await?;

    let mut tx_sheet = vec![vec![
        Cell::Text("Date".into()),
        Cell::Text("Source".into()),
        Cell::Text("Description".into()),
        Cell::Text("Detail".into()),
        Cell::Text("Type".into()),
        Cell::Text("Amount CAD".into()),
        Cell::Text("Category".into()),
        Cell::Text("Group".into()),
    ]];
    for r in rows {
        let (cat, grp) = r.category_id.and_then(|id| cat_meta.get(&id).copied()).unwrap_or(("Unlabelled", ""));
        tx_sheet.push(vec![
            Cell::Text(r.date.to_string()),
            Cell::Text(r.source),
            Cell::Text(r.description),
            Cell::Text(r.detail),
            Cell::Text(r.txn_type),
            Cell::cents(r.amount_cents),
            Cell::Text(cat.into()),
            Cell::Text(grp.into()),
        ]);
    }

    let mut budget_sheet = vec![vec![
        Cell::Text("Group".into()),
        Cell::Text("Group Type".into()),
        Cell::Text("Category".into()),
        Cell::Text("Basis".into()),
        Cell::Text("Budget CAD".into()),
    ]];
    for c in &cats {
        if !matches!(c.kind.as_str(), "EXPENSE" | "ALLOCATION") {
            continue;
        }
        let grp = c.group_id.and_then(|gid| group_names.get(&gid).copied()).unwrap_or("");
        budget_sheet.push(vec![
            Cell::Text(grp.into()),
            Cell::Text(c.kind.clone()),
            Cell::Text(c.name.clone()),
            Cell::Text(c.basis.clone()),
            c.budget_cents.map(Cell::cents).unwrap_or(Cell::Blank),
        ]);
    }

    let bytes = build_workbook(&[
        Sheet { name: "Transactions".into(), rows: tx_sheet },
        Sheet { name: "Budgets".into(), rows: budget_sheet },
    ])
    .map_err(ApiError::invalid)?;
    Ok((
        [
            (CONTENT_TYPE, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            (CONTENT_DISPOSITION, "attachment; filename=\"spending-ledger.xlsx\""),
        ],
        bytes,
    ))
}

#[derive(Deserialize)]
pub struct Import {
    csv: String,
    account: Option<String>,
    source_kind: Option<SourceKind>,
}

pub async fn import(State(st): State<AppState>, user: AuthUser, Json(body): Json<Import>) -> Api<Json<Value>> {
    let parsed = parse_bank_csv_with_kind(&body.csv, body.source_kind.unwrap_or(SourceKind::Auto)).map_err(ApiError::invalid)?;
    save_import(&st, user.id, parsed, body.account.as_deref()).await
}

#[derive(Deserialize)]
pub struct FileQuery {
    account: Option<String>,
    sheet: Option<String>,
    source_kind: Option<SourceKind>,
}

pub async fn import_file(State(st): State<AppState>, user: AuthUser, Query(q): Query<FileQuery>, bytes: Bytes) -> Api<Json<Value>> {
    let kind_override = q.source_kind.unwrap_or(SourceKind::Auto);
    let parsed = if bytes.starts_with(b"PK") || bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        if bytes.starts_with(b"PK") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).map_err(|_| ApiError::invalid("Invalid Excel workbook."))?;
            let mut size = 0u64;
            for i in 0..archive.len() {
                size = size.saturating_add(archive.by_index_raw(i).map_err(|_| ApiError::invalid("Invalid Excel workbook."))?.size());
                if size > 32 * 1024 * 1024 {
                    return Err(ApiError::invalid("Save the transaction sheet in a smaller workbook."));
                }
            }
        }
        let mut book = calamine::open_workbook_auto_from_rs(std::io::Cursor::new(&bytes[..])).map_err(|_| ApiError::invalid("Unable to read this workbook. Save an unencrypted Excel or CSV copy."))?;
        let sheets = book.sheet_names();
        if sheets.len() > 1 && q.sheet.is_none() {
            return Ok(Json(json!({"sheets": sheets})));
        }
        let sheet = q.sheet.as_ref().or(sheets.first()).ok_or(ApiError::invalid("The workbook is empty."))?;
        let range = book.worksheet_range(sheet).map_err(|_| ApiError::invalid("Unable to read the selected worksheet."))?;
        if range.height() > 20_015 || range.width() > 256 {
            return Err(ApiError::invalid("Select a transaction worksheet with at most 20,000 rows and 256 columns."));
        }
        let offset = range.start().map(|p| p.0).unwrap_or(0);
        let rows: Vec<_> = range
            .rows()
            .map(|r| {
                r.iter()
                    .map(|c| match c {
                        Data::DateTime(_) | Data::DateTimeIso(_) => c.as_datetime().map(|d| d.date().to_string()).unwrap_or_else(|| c.to_string()),
                        c => c.to_string().trim().to_owned(),
                    })
                    .collect()
            })
            .collect();
        parse_bank_rows_detailed(&rows, offset, kind_override).map_err(|e| ApiError::invalid(format!("{sheet}: {e}")))?
    } else {
        parse_bank_csv_with_kind(
            std::str::from_utf8(&bytes).map_err(|_| ApiError::invalid("Choose an Excel workbook or UTF-8 CSV."))?,
            kind_override,
        )
        .map_err(ApiError::invalid)?
    };
    save_import(&st, user.id, parsed, q.account.as_deref()).await
}

async fn save_import(st: &AppState, user_id: i64, parsed: DetailedParsed, account: Option<&str>) -> Api<Json<Value>> {
    if parsed.rows.len() > 20_000 {
        return Err(ApiError::invalid("Split files larger than 20,000 transactions."));
    }
    let alias = account.unwrap_or("").trim().to_lowercase();
    if alias.chars().count() > 60 {
        return Err(ApiError::invalid("Use an account nickname of 60 characters or fewer."));
    }
    if alias.is_empty() && parsed.accounts.iter().any(String::is_empty) {
        return Err(ApiError::invalid("This statement has no account number. Enter a nickname for this card or account and upload again."));
    }
    let mut group_rows = groups(&st.db, user_id).await?;
    let mut cats = categories(&st.db, user_id).await?;
    let rules = rules(&st.db, user_id).await?;
    let redirs = redirects(&st.db, user_id).await?;
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE").bind(user_id).fetch_one(&mut *tx).await?;
    let counts: Vec<(String, String, i64)> = sqlx::query_as("SELECT import_account,fingerprint,count(*) FROM spend_txns WHERE user_id=$1 AND import_account IS NOT NULL GROUP BY import_account,fingerprint")
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
    let mut existing: HashMap<_, _> = counts.into_iter().map(|(a, f, n)| ((a, f), n)).collect();
    let old: Vec<(i64, String)> = sqlx::query_as("SELECT id,fingerprint FROM spend_txns WHERE user_id=$1 AND source=$2 AND import_account IS NULL ORDER BY id DESC")
        .bind(user_id)
        .bind(parsed.bank)
        .fetch_all(&mut *tx)
        .await?;
    let mut legacy = HashMap::<String, Vec<i64>>::new();
    for (id, f) in old {
        legacy.entry(f).or_default().push(id);
    }
    let palette = ["#2563eb", "#6a3fd0", "#0d9488", "#ea580c", "#db2777"];
    let (mut dates, mut desc, mut details, mut types, mut amounts, mut labels, mut prints, mut scopes) =
        (vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut claimed, mut claim_scopes) = (vec![], vec![]);
    let total = parsed.rows.len();
    let latest = parsed.rows.iter().map(|r| r.row.date).max();
    for (dr, number) in parsed.rows.into_iter().zip(parsed.accounts) {
        let r = dr.row;
        let scope = crate::auth::hash(&if number.is_empty() { format!("nickname:{alias}") } else { format!("{}:{number}", parsed.bank) });
        let print = fingerprint(r.date, r.amount, &r.description);
        let n = existing.entry((scope.clone(), print.clone())).or_default();
        if *n > 0 {
            *n -= 1;
            continue;
        }
        if let Some(id) = legacy.get_mut(&print).and_then(Vec::pop) {
            claimed.push(id);
            claim_scopes.push(scope);
            continue;
        }
        let cat_id = match dr.category.as_deref() {
            Some(raw) if raw.eq_ignore_ascii_case("unlabelled") || raw.eq_ignore_ascii_case("no label") => None,
            Some(raw) => {
                if let Some(c) = cats.iter().find(|c| c.name.eq_ignore_ascii_case(raw)) {
                    Some(c.id)
                } else if let Some((_, cid)) = redirs.iter().find(|(from, _)| from.eq_ignore_ascii_case(raw)) {
                    Some(*cid)
                } else {
                    let target_grp = if let Some(gname) = dr.group.as_deref() {
                        if let Some(g) = group_rows.iter().find(|g| g.name.eq_ignore_ascii_case(gname)) {
                            (g.id, g.kind.clone())
                        } else {
                            let color = palette[group_rows.len() % palette.len()];
                            let (gid,): (i64,) = sqlx::query_as(
                                "INSERT INTO category_groups (user_id, name, kind, color, sort_order) VALUES ($1,$2,'EXPENSE',$3,10) ON CONFLICT (user_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
                            )
                            .bind(user_id)
                            .bind(gname)
                            .bind(color)
                            .fetch_one(&mut *tx)
                            .await?;
                            let g = CategoryGroup { id: gid, name: gname.to_owned(), kind: "EXPENSE".into(), color: color.into(), sort_order: 10 };
                            group_rows.push(g);
                            (gid, "EXPENSE".into())
                        }
                    } else if let Some(g) = group_rows.iter().find(|g| g.name == "Lifestyle").or_else(|| group_rows.iter().find(|g| g.kind == "EXPENSE")) {
                        (g.id, g.kind.clone())
                    } else {
                        (0, "EXPENSE".into())
                    };
                    let gid = (target_grp.0 > 0).then_some(target_grp.0);
                    let (cid,): (i64,) = sqlx::query_as(
                        "INSERT INTO categories (user_id, name, kind, group_id, basis) VALUES ($1,$2,$3,$4,'MONTHLY') ON CONFLICT (user_id, name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
                    )
                    .bind(user_id)
                    .bind(raw)
                    .bind(&target_grp.1)
                    .bind(gid)
                    .fetch_one(&mut *tx)
                    .await?;
                    cats.push(Category { id: cid, name: raw.to_owned(), kind: target_grp.1, budget_cents: None, group_id: gid, basis: "MONTHLY".into(), sort_order: 10 });
                    Some(cid)
                }
            }
            None => categorize(&r.description, &dr.detail, r.amount, &rules, &cats, &redirs),
        };
        labels.push(cat_id);
        dates.push(r.date);
        desc.push(r.description);
        details.push(dr.detail);
        types.push(dr.txn_type);
        amounts.push(r.amount.cents());
        prints.push(print);
        scopes.push(scope);
    }
    sqlx::query("UPDATE spend_txns s SET import_account=t.scope FROM UNNEST($2::bigint[], $3::text[]) t(id,scope) WHERE s.user_id=$1 AND s.id=t.id")
        .bind(user_id)
        .bind(claimed)
        .bind(claim_scopes)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO spend_txns (user_id,date,description,detail,txn_type,amount_cents,category_id,source,fingerprint,import_account) SELECT $1,d,s,dt,tp,a,c,$2,f,k FROM UNNEST($3::date[],$4::text[],$5::text[],$6::text[],$7::bigint[],$8::bigint[],$9::text[],$10::text[]) t(d,s,dt,tp,a,c,f,k)")
        .bind(user_id)
        .bind(parsed.bank)
        .bind(&dates)
        .bind(desc)
        .bind(details)
        .bind(types)
        .bind(amounts)
        .bind(&labels)
        .bind(prints)
        .bind(scopes)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({
        "bank": parsed.bank,
        "detected": parsed.detected,
        "read": total,
        "rejected": 0,
        "imported": dates.len(),
        "skipped": total - dates.len(),
        "unlabelled": labels.iter().filter(|c| c.is_none()).count(),
        "latest_month": latest.map(|d| d.format("%Y-%m").to_string()),
    })))
}

#[derive(Deserialize)]
pub struct NewTxn {
    date: NaiveDate,
    description: String,
    /// Dollars, entered as a positive number.
    amount: Decimal,
    #[serde(default)]
    income: bool,
    category_id: Option<i64>,
}

async fn own_category(st: &AppState, user_id: i64, id: Option<i64>) -> Api<()> {
    let Some(id) = id else { return Ok(()) };
    let found: Option<(i64,)> = sqlx::query_as("SELECT id FROM categories WHERE id = $1 AND user_id = $2").bind(id).bind(user_id).fetch_optional(&st.db).await?;
    found.map(|_| ()).ok_or(ApiError::not_found())
}

pub async fn create_txn(State(st): State<AppState>, user: AuthUser, Json(b): Json<NewTxn>) -> Api<StatusCode> {
    let description = b.description.trim();
    if description.is_empty() || description.chars().count() > 200 || b.amount.is_zero() {
        return Err(ApiError::invalid("Enter a description and an amount."));
    }
    own_category(&st, user.id, b.category_id).await?;
    let amount = Money::from_dollars(b.amount).abs();
    let amount = if b.income { amount } else { -amount };
    let category = match b.category_id {
        Some(id) => Some(id),
        None => {
            let cats = categories(&st.db, user.id).await?;
            let redirs = redirects(&st.db, user.id).await?;
            categorize(description, "", amount, &rules(&st.db, user.id).await?, &cats, &redirs)
                .or_else(|| cats.iter().find(|c| b.income && c.name == "Income").map(|c| c.id))
        }
    };
    sqlx::query("INSERT INTO spend_txns (user_id, date, description, amount_cents, category_id, fingerprint) VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(user.id)
        .bind(b.date)
        .bind(description)
        .bind(amount.cents())
        .bind(category)
        .bind(fingerprint(b.date, amount, description))
        .execute(&st.db)
        .await?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub struct Relabel {
    category_id: Option<i64>,
    #[serde(default)]
    apply_similar: Option<bool>,
}

/// Re-labels one transaction, and optionally learns the merchant rule + updates matching rows.
pub async fn relabel(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<Relabel>) -> Api<Json<Value>> {
    own_category(&st, user.id, b.category_id).await?;
    let (description, detail, old): (String, String, Option<i64>) = sqlx::query_as("SELECT description, detail, category_id FROM spend_txns WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError::not_found())?;

    let combined = if detail.is_empty() { description.clone() } else { format!("{description} {detail}") };
    if b.apply_similar == Some(true) && is_generic_transfer(&combined) {
        return Err(ApiError::invalid("Generic Interac e-Transfers and ATM withdrawals cannot share a blanket rule. Label each entry individually."));
    }

    sqlx::query("UPDATE spend_txns SET category_id = $1 WHERE id = $2 AND user_id = $3")
        .bind(b.category_id)
        .bind(id)
        .bind(user.id)
        .execute(&st.db)
        .await?;

    let should_learn = match b.apply_similar {
        Some(flag) => flag,
        None => !is_generic_transfer(&combined),
    };
    let keyword = rule_keyword(&description, &detail);
    let Some(category) = b.category_id.filter(|_| should_learn && !keyword.is_empty()) else {
        return Ok(Json(json!({ "keyword": null, "also_updated": 0 })));
    };
    sqlx::query("INSERT INTO category_rules (user_id, keyword, category_id) VALUES ($1, $2, $3) ON CONFLICT (user_id, keyword) DO UPDATE SET category_id = $3")
        .bind(user.id)
        .bind(&keyword)
        .bind(category)
        .execute(&st.db)
        .await?;
    let others: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, description, detail FROM spend_txns WHERE user_id = $1 AND id <> $2 AND category_id IS NOT DISTINCT FROM $3")
        .bind(user.id)
        .bind(id)
        .bind(old)
        .fetch_all(&st.db)
        .await?;
    let same: Vec<i64> = others
        .into_iter()
        .filter(|(_, d, dt)| format!(" {} {}", normalize(d), normalize(dt)).contains(&format!(" {keyword}")))
        .map(|(id, _, _)| id)
        .collect();
    sqlx::query("UPDATE spend_txns SET category_id = $1 WHERE user_id = $2 AND id = ANY($3)")
        .bind(category)
        .bind(user.id)
        .bind(&same)
        .execute(&st.db)
        .await?;
    Ok(Json(json!({ "keyword": keyword, "also_updated": same.len() })))
}

#[derive(Deserialize)]
pub struct NewRule {
    keyword: String,
    category_id: i64,
    #[serde(default)]
    apply_existing: bool,
}

/// Saves a custom merchant keyword rule and applies it to unlabelled (or all) matching transactions.
pub async fn create_rule(State(st): State<AppState>, user: AuthUser, Json(b): Json<NewRule>) -> Api<Json<Value>> {
    own_category(&st, user.id, Some(b.category_id)).await?;
    let keyword = normalize(&b.keyword);
    if keyword.len() < 2 || keyword.chars().count() > 60 {
        return Err(ApiError::invalid("Enter a merchant keyword of 2 to 60 characters."));
    }
    sqlx::query("INSERT INTO category_rules (user_id, keyword, category_id) VALUES ($1, $2, $3) ON CONFLICT (user_id, keyword) DO UPDATE SET category_id = $3")
        .bind(user.id)
        .bind(&keyword)
        .bind(b.category_id)
        .execute(&st.db)
        .await?;
    let rows: Vec<(i64, String, String)> = if b.apply_existing {
        sqlx::query_as("SELECT id, description, detail FROM spend_txns WHERE user_id = $1 AND category_id IS DISTINCT FROM $2")
            .bind(user.id)
            .bind(b.category_id)
            .fetch_all(&st.db)
            .await?
    } else {
        sqlx::query_as("SELECT id, description, detail FROM spend_txns WHERE user_id = $1 AND category_id IS NULL")
            .bind(user.id)
            .fetch_all(&st.db)
            .await?
    };
    let matching: Vec<i64> = rows
        .into_iter()
        .filter(|(_, d, dt)| format!(" {} {}", normalize(d), normalize(dt)).contains(&format!(" {keyword}")))
        .map(|(id, _, _)| id)
        .collect();
    if !matching.is_empty() {
        sqlx::query("UPDATE spend_txns SET category_id = $1 WHERE user_id = $2 AND id = ANY($3)")
            .bind(b.category_id)
            .bind(user.id)
            .bind(&matching)
            .execute(&st.db)
            .await?;
    }
    Ok(Json(json!({ "keyword": keyword, "also_updated": matching.len() })))
}

/// Applies all saved merchant rules and built-in patterns to any currently unlabelled transactions.
pub async fn reclassify(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let cats = categories(&st.db, user.id).await?;
    let rule_rows = rules(&st.db, user.id).await?;
    let redirs = redirects(&st.db, user.id).await?;
    let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT id, description, detail, amount_cents FROM spend_txns WHERE user_id = $1 AND category_id IS NULL",
    )
    .bind(user.id)
    .fetch_all(&st.db)
    .await?;
    let mut ids = Vec::new();
    let mut new_cats = Vec::new();
    for (id, desc, detail, cents) in rows {
        if let Some(cid) = categorize(&desc, &detail, Money::from_cents(cents), &rule_rows, &cats, &redirs) {
            ids.push(id);
            new_cats.push(cid);
        }
    }
    let updated = ids.len();
    if updated > 0 {
        sqlx::query("UPDATE spend_txns s SET category_id = u.cid FROM UNNEST($2::bigint[], $3::bigint[]) u(id, cid) WHERE s.user_id = $1 AND s.id = u.id")
            .bind(user.id)
            .bind(&ids)
            .bind(&new_cats)
            .execute(&st.db)
            .await?;
    }
    Ok(Json(json!({ "updated": updated })))
}

async fn delete_owned(st: &AppState, table: &str, id: i64, user_id: i64) -> Api<StatusCode> {
    let n = sqlx::query(&format!("DELETE FROM {table} WHERE id = $1 AND user_id = $2")).bind(id).bind(user_id).execute(&st.db).await?.rows_affected();
    if n == 0 { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}

pub async fn delete_txn(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    delete_owned(&st, "spend_txns", id, user.id).await
}

pub async fn delete_rule(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    delete_owned(&st, "category_rules", id, user.id).await
}

#[derive(Deserialize)]
pub struct DeleteCategoryQuery {
    reassign_to: Option<String>,
}

pub async fn delete_category(
    State(st): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Query(q): Query<DeleteCategoryQuery>,
) -> Api<StatusCode> {
    let mut tx = st.db.begin().await?;
    let found: Option<(String,)> = sqlx::query_as("SELECT name FROM categories WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((old_name,)) = found else { return Err(ApiError::not_found()) };

    let (txn_count, rule_count): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM spend_txns WHERE user_id = $1 AND category_id = $2), (SELECT count(*) FROM category_rules WHERE user_id = $1 AND category_id = $2)",
    )
    .bind(user.id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    if (txn_count > 0 || rule_count > 0) && q.reassign_to.is_none() {
        return Err(ApiError::invalid(format!(
            "Choose where to move {txn_count} transactions and {rule_count} rules before removing \"{old_name}\"."
        )));
    }

    if let Some(dest) = q.reassign_to.as_deref() {
        if dest == "none" {
            sqlx::query("UPDATE spend_txns SET category_id = NULL WHERE user_id = $1 AND category_id = $2").bind(user.id).bind(id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM category_rules WHERE user_id = $1 AND category_id = $2").bind(user.id).bind(id).execute(&mut *tx).await?;
        } else {
            let dest_id: i64 = dest.parse().map_err(|_| ApiError::invalid("Invalid destination category."))?;
            if dest_id == id {
                return Err(ApiError::invalid("Choose a different destination category."));
            }
            let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM categories WHERE id = $1 AND user_id = $2")
                .bind(dest_id)
                .bind(user.id)
                .fetch_optional(&mut *tx)
                .await?;
            if exists.is_none() {
                return Err(ApiError::not_found());
            }
            sqlx::query("UPDATE spend_txns SET category_id = $1 WHERE user_id = $2 AND category_id = $3")
                .bind(dest_id)
                .bind(user.id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE category_rules SET category_id = $1 WHERE user_id = $2 AND category_id = $3")
                .bind(dest_id)
                .bind(user.id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE category_redirects SET category_id = $1 WHERE user_id = $2 AND category_id = $3")
                .bind(dest_id)
                .bind(user.id)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO category_redirects (user_id, from_name, category_id) VALUES ($1, $2, $3) ON CONFLICT (user_id, from_name) DO UPDATE SET category_id = $3")
                .bind(user.id)
                .bind(&old_name)
                .bind(dest_id)
                .execute(&mut *tx)
                .await?;
        }
    }

    sqlx::query("DELETE FROM categories WHERE id = $1 AND user_id = $2").bind(id).bind(user.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct NewCategory {
    month: Option<String>,
    name: String,
    kind: Option<String>,
    group_id: Option<i64>,
    basis: Option<String>,
    budget: Option<Decimal>,
}

pub async fn create_category(State(st): State<AppState>, user: AuthUser, Json(b): Json<NewCategory>) -> Api<StatusCode> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(ApiError::invalid("Give the category a name of up to 40 characters."));
    }
    if b.budget.is_some_and(|v| v.is_sign_negative() || v > Decimal::from(10_000_000)) {
        return Err(ApiError::invalid("A budget must be zero or more."));
    }
    let group_rows = groups(&st.db, user.id).await?;
    let (group_id, kind) = if let Some(gid) = b.group_id {
        let g = group_rows.iter().find(|g| g.id == gid).ok_or_else(ApiError::not_found)?;
        (Some(g.id), g.kind.as_str())
    } else {
        let k = b.kind.as_deref().unwrap_or("EXPENSE");
        if !matches!(k, "EXPENSE" | "ALLOCATION" | "INCOME" | "TRANSFER") {
            return Err(ApiError::invalid("Choose a valid category type."));
        }
        let gid = group_rows.iter().find(|g| g.kind == k).map(|g| g.id);
        (gid, k)
    };
    let basis = b.basis.as_deref().unwrap_or("MONTHLY");
    if !matches!(basis, "MONTHLY" | "PAYCHEQUE") {
        return Err(ApiError::invalid("Choose monthly or per-paycheque basis."));
    }
    categories(&st.db, user.id).await?;
    let budget_cents = b.budget.map(|v| Money::from_dollars(v).cents());
    let mut tx = st.db.begin().await?;
    let id: Option<i64> = sqlx::query_scalar("INSERT INTO categories (user_id, name, kind, group_id, basis, budget_cents) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING RETURNING id")
        .bind(user.id).bind(name).bind(kind).bind(group_id).bind(basis)
        .bind(if b.month.is_some() { None } else { budget_cents })
        .fetch_optional(&mut *tx).await?;
    let id = id.ok_or_else(|| ApiError(StatusCode::CONFLICT, "You already have a category with that name.".into()))?;
    if let Some(month) = b.month {
        save_month(&mut tx, user.id, id, budget_month(&month)?, budget_cents, basis).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::CREATED)
}

fn budget_month(month: &str) -> Api<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()
        .filter(|d| (1900..=2199).contains(&d.year())).ok_or_else(|| ApiError::invalid("Choose a valid budget month."))
}

async fn save_month(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, user: i64, id: i64, date: NaiveDate, cents: Option<i64>, basis: &str) -> Api<()> {
    sqlx::query("INSERT INTO budget_months(user_id,category_id,effective,budget_cents,basis) VALUES ($1,$2,$3,$4,$5)
        ON CONFLICT(user_id,category_id,effective) DO UPDATE SET budget_cents=EXCLUDED.budget_cents,basis=EXCLUDED.basis")
        .bind(user).bind(id).bind(date).bind(cents).bind(basis).execute(&mut **tx).await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct Budget {
    month: Option<String>,
    basis: Option<String>,
    offset: Option<i64>,
    /// Dollars a month (or per paycheque); null removes the budget.
    budget: Option<Decimal>,
}

pub async fn set_budget(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<Budget>) -> Api<StatusCode> {
    if b.budget.is_some_and(|v| v.is_sign_negative() || v > Decimal::from(10_000_000)) {
        return Err(ApiError::invalid("A budget must be zero or more."));
    }
    if let Some(month) = b.month {
        let date = budget_month(&month)?;
        let mut tx = st.db.begin().await?;
        // Lock both categories in ID order before reading their effective amounts.
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM categories WHERE user_id=$1 AND (id=$2 OR id=$3) ORDER BY id FOR UPDATE")
            .bind(user.id).bind(id).bind(b.offset).fetch_all(&mut *tx).await?;
        if !ids.contains(&id) || b.offset.is_some_and(|other| other == id || !ids.contains(&other)) { return Err(ApiError::not_found()); }
        let rows: Vec<(i64,Option<i64>,String)> = sqlx::query_as(
            "SELECT c.id, CASE WHEN m.effective IS NULL THEN c.budget_cents ELSE m.budget_cents END, COALESCE(m.basis,c.basis)
             FROM categories c LEFT JOIN LATERAL (SELECT * FROM budget_months WHERE user_id=$1 AND category_id=c.id AND effective <= $3 ORDER BY effective DESC LIMIT 1) m ON true
             WHERE c.user_id=$1 AND c.id=ANY($2)")
            .bind(user.id).bind(&ids).bind(date).fetch_all(&mut *tx).await?;
        let find = |key: i64| rows.iter().find(|r| r.0 == key).ok_or_else(ApiError::not_found);
        let (_,old,previous) = find(id)?;
        let basis = b.basis.as_deref().unwrap_or(previous);
        if !matches!(basis, "MONTHLY" | "PAYCHEQUE") { return Err(ApiError::invalid("Invalid budget basis.")); }
        let amount = b.budget.map(|v| Money::from_dollars(v).cents());
        if let Some(other) = b.offset {
            let (_,available,cadence) = find(other)?;
            if cadence != basis || previous != basis { return Err(ApiError::invalid("Choose two lines with the same frequency.")); }
            let balance = available.unwrap_or(0) + old.unwrap_or(0) - amount.unwrap_or(0);
            if !(0..=1_000_000_000).contains(&balance) { return Err(ApiError::invalid("Insufficient room on the selected line. Choose another line or allow an overrun.")); }
            save_month(&mut tx, user.id, other, date, Some(balance), basis).await?;
        }
        save_month(&mut tx, user.id, id, date, amount, basis).await?;
        tx.commit().await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    // Legacy clients edit the baseline.
    let n = sqlx::query("UPDATE categories SET budget_cents = $1 WHERE id = $2 AND user_id = $3")
        .bind(b.budget.map(|v| Money::from_dollars(v).cents()))
        .bind(id)
        .bind(user.id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if n == 0 { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
}

#[derive(Deserialize)]
pub struct CategoryMeta {
    name: String,
    group_id: i64,
    basis: String,
}

pub async fn update_category_meta(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<CategoryMeta>) -> Api<StatusCode> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 40 || !matches!(b.basis.as_str(), "MONTHLY" | "PAYCHEQUE") {
        return Err(ApiError::invalid("Check the category name and allocation basis."));
    }
    let mut tx = st.db.begin().await?;
    let existing: Option<(String,)> = sqlx::query_as("SELECT name FROM categories WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((old_name,)) = existing else { return Err(ApiError::not_found()) };

    let group: Option<(String,)> = sqlx::query_as("SELECT kind FROM category_groups WHERE id = $1 AND user_id = $2")
        .bind(b.group_id)
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((kind,)) = group else { return Err(ApiError::not_found()) };
    if !matches!(kind.as_str(), "EXPENSE" | "ALLOCATION") {
        return Err(ApiError::invalid("Choose an Expense or Allocation group."));
    }

    let res = sqlx::query("UPDATE categories SET name = $1, group_id = $2, kind = $3, basis = $4 WHERE id = $5 AND user_id = $6")
        .bind(name)
        .bind(b.group_id)
        .bind(&kind)
        .bind(&b.basis)
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => return Err(ApiError::not_found()),
        Ok(_) => {}
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Err(ApiError(StatusCode::CONFLICT, "You already have a category with that name.".into())),
        Err(e) => return Err(e.into()),
    }
    if old_name != name {
        sqlx::query("DELETE FROM category_redirects WHERE user_id = $1 AND from_name = $2")
            .bind(user.id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO category_redirects (user_id, from_name, category_id) VALUES ($1, $2, $3) ON CONFLICT (user_id, from_name) DO UPDATE SET category_id = $3")
            .bind(user.id)
            .bind(&old_name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct GroupInput {
    name: String,
    kind: String,
    color: String,
}

fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

pub async fn create_group(State(st): State<AppState>, user: AuthUser, Json(b): Json<GroupInput>) -> Api<StatusCode> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 40 || !matches!(b.kind.as_str(), "EXPENSE" | "ALLOCATION") || !valid_color(&b.color) {
        return Err(ApiError::invalid("Enter a group name (up to 40 chars), type (Expense or Allocation), and hex color."));
    }
    groups(&st.db, user.id).await?;
    let n = sqlx::query("INSERT INTO category_groups (user_id, name, kind, color, sort_order) VALUES ($1, $2, $3, $4, 10) ON CONFLICT DO NOTHING")
        .bind(user.id)
        .bind(name)
        .bind(&b.kind)
        .bind(&b.color)
        .execute(&st.db)
        .await?
        .rows_affected();
    if n == 0 { Err(ApiError(StatusCode::CONFLICT, "A group with that name already exists.".into())) } else { Ok(StatusCode::CREATED) }
}

pub async fn update_group(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(b): Json<GroupInput>) -> Api<StatusCode> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 40 || !matches!(b.kind.as_str(), "EXPENSE" | "ALLOCATION") || !valid_color(&b.color) {
        return Err(ApiError::invalid("Enter a valid group name (up to 40 chars), type (Expense or Allocation), and hex color."));
    }
    let mut tx = st.db.begin().await?;
    let res = sqlx::query("UPDATE category_groups SET name = $1, kind = $2, color = $3 WHERE id = $4 AND user_id = $5")
        .bind(name)
        .bind(&b.kind)
        .bind(&b.color)
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await;
    match res {
        Ok(r) if r.rows_affected() == 0 => return Err(ApiError::not_found()),
        Ok(_) => {}
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Err(ApiError(StatusCode::CONFLICT, "A group with that name already exists.".into())),
        Err(e) => return Err(e.into()),
    }
    // Retyping a group updates the accounting type of its items.
    sqlx::query("UPDATE categories SET kind = $1 WHERE user_id = $2 AND group_id = $3")
        .bind(&b.kind)
        .bind(user.id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DeleteGroup {
    reassign_to: Option<i64>,
}

pub async fn delete_group(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Query(q): Query<DeleteGroup>) -> Api<StatusCode> {
    let mut tx = st.db.begin().await?;
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM categories WHERE user_id = $1 AND group_id = $2")
        .bind(user.id)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 {
        let Some(dest_id) = q.reassign_to else {
            return Err(ApiError::invalid("Move or reassign the categories inside this group before deleting it."));
        };
        if dest_id == id {
            return Err(ApiError::invalid("Choose a different destination group."));
        }
        let dest: Option<(String,)> = sqlx::query_as("SELECT kind FROM category_groups WHERE id = $1 AND user_id = $2")
            .bind(dest_id)
            .bind(user.id)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((dest_kind,)) = dest else { return Err(ApiError::not_found()) };
        if !matches!(dest_kind.as_str(), "EXPENSE" | "ALLOCATION") {
            return Err(ApiError::invalid("Choose an Expense or Allocation destination group."));
        }
        sqlx::query("UPDATE categories SET group_id = $1, kind = $2 WHERE user_id = $3 AND group_id = $4")
            .bind(dest_id)
            .bind(&dest_kind)
            .bind(user.id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let n = sqlx::query("DELETE FROM category_groups WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 { return Err(ApiError::not_found()); }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct PayrollInput {
    frequency: String,
    amount: Decimal,
    anchor_date: NaiveDate,
    first_day: Option<i32>,
    second_day: Option<i32>,
}

pub async fn put_payroll(State(st): State<AppState>, user: AuthUser, Json(b): Json<PayrollInput>) -> Api<StatusCode> {
    let first_day = b.first_day.unwrap_or(15);
    let second_day = b.second_day.unwrap_or(31);
    if !matches!(b.frequency.as_str(), "weekly" | "biweekly" | "semimonthly" | "monthly")
        || b.amount.is_sign_negative()
        || b.amount > Decimal::from(10_000_000)
        || !(1..=27).contains(&first_day)
        || !(2..=31).contains(&second_day)
        || second_day <= first_day
    {
        return Err(ApiError::invalid("Check the pay frequency, net amount, and payday dates."));
    }
    sqlx::query(
        "INSERT INTO spend_payroll (user_id, frequency, amount_cents, anchor_date, first_day, second_day) VALUES ($1,$2,$3,$4,$5,$6) \
         ON CONFLICT (user_id) DO UPDATE SET frequency = $2, amount_cents = $3, anchor_date = $4, first_day = $5, second_day = $6",
    )
    .bind(user.id)
    .bind(&b.frequency)
    .bind(Money::from_dollars(b.amount).cents())
    .bind(b.anchor_date)
    .bind(first_day)
    .bind(second_day)
    .execute(&st.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ExtraIncomeInput {
    date: NaiveDate,
    label: String,
    amount: Decimal,
}

pub async fn create_extra_income(State(st): State<AppState>, user: AuthUser, Json(b): Json<ExtraIncomeInput>) -> Api<StatusCode> {
    let label = b.label.trim();
    if label.is_empty() || label.chars().count() > 80 || b.amount <= Decimal::ZERO || b.amount > Decimal::from(10_000_000) {
        return Err(ApiError::invalid("Enter a description and positive CAD amount."));
    }
    sqlx::query("INSERT INTO spend_extra_income (user_id, date, label, amount_cents) VALUES ($1,$2,$3,$4)")
        .bind(user.id)
        .bind(b.date)
        .bind(label)
        .bind(Money::from_dollars(b.amount).cents())
        .execute(&st.db)
        .await?;
    Ok(StatusCode::CREATED)
}

pub async fn delete_extra_income(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    delete_owned(&st, "spend_extra_income", id, user.id).await
}
