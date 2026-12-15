//! Performance, benchmark comparison and dividend income, all derived from the ledger and stored prices.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Query, State};
use rust_decimal::prelude::ToPrimitive;
use axum::Json;
use chrono::{Datelike, Duration, Months, NaiveDate};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use stash_core::ledger::{Kind, Txn};
use stash_core::returns::{daily_values, Day, forward_dividend_months, max_drawdown, money_weighted, twr_index, what_if};
use stash_core::Money;

use crate::auth::AuthUser;
use crate::ledger::{load_txns_cad, Fx};
use crate::market::BENCHMARKS;
use crate::{Api, AppState};

type Closes = HashMap<String, BTreeMap<NaiveDate, Decimal>>;

fn by_symbol(rows: Vec<(String, NaiveDate, Decimal)>) -> Closes {
    let mut map = Closes::new();
    for (symbol, date, close) in rows {
        map.entry(symbol).or_default().insert(date, close);
    }
    map
}

fn on_or_before(closes: &Closes, symbol: &str, date: NaiveDate) -> Option<Decimal> {
    closes.get(symbol)?.range(..=date).next_back().map(|(_, c)| *c)
}

/// What everything held was worth at the close of each day, from the first transaction to `today`.
pub async fn value_days(db: &sqlx::PgPool, txns: &[(NaiveDate, Txn)], fx: &Fx, today: NaiveDate) -> sqlx::Result<Vec<Day>> {
    let symbols: Vec<String> = txns.iter().filter_map(|(_, t)| t.symbol.clone()).collect::<HashSet<_>>().into_iter().collect();
    let closes = by_symbol(sqlx::query_as("SELECT symbol, date, close FROM prices WHERE symbol = ANY($1)").bind(&symbols).fetch_all(db).await?);
    let usd: HashSet<String> = sqlx::query_as("SELECT symbol FROM securities WHERE currency = 'USD' AND symbol = ANY($1)").bind(&symbols).fetch_all(db).await?.into_iter().map(|(s,): (String,)| s).collect();
    let price = |s: &str, date: NaiveDate| Some(on_or_before(&closes, s, date)? * if usd.contains(s) { fx.on(date) } else { Decimal::ONE });
    Ok(daily_values(txns, today, &price, &|d| fx.on(d)))
}

#[derive(serde::Deserialize)]
pub struct Scope {
    account: Option<i64>,
    period: Option<String>,
    start: Option<NaiveDate>,
    end: Option<NaiveDate>,
}

pub async fn insights(State(st): State<AppState>, user: AuthUser, Query(scope): Query<Scope>) -> Api<Json<Value>> {
    let fx = Fx::load(&st.db).await?;
    let mut txns = load_txns_cad(&st.db, user.id, &fx).await?;
    if let Some(id) = scope.account { txns.retain(|(_, t)| t.account == id); }
    let mut today = crate::today(&st.db).await?;
    if scope.period.as_deref()==Some("Custom") {
        match (scope.start,scope.end) {
            (Some(from),Some(to)) if from.year()>=1900 && from<=to && to<=today => today=to,
            _ => return Err(crate::ApiError::invalid("Choose an ordered date range ending no later than today.")),
        }
        txns.retain(|(date,_)| *date<=today);
    }

    let symbols: Vec<String> = txns.iter().filter_map(|(_, t)| t.symbol.clone()).collect::<HashSet<_>>().into_iter().collect();
    let closes = by_symbol(sqlx::query_as("SELECT symbol, date, close FROM prices WHERE symbol = ANY($1)").bind(&symbols).fetch_all(&st.db).await?);
    let usd: HashSet<String> = sqlx::query_as("SELECT symbol FROM securities WHERE currency = 'USD' AND symbol = ANY($1)").bind(&symbols).fetch_all(&st.db).await?.into_iter().map(|(s,): (String,)| s).collect();
    let price = |s: &str, date: NaiveDate| Some(on_or_before(&closes, s, date)? * if usd.contains(s) { fx.on(date) } else { Decimal::ONE });

    let mut days = daily_values(&txns, today, &price, &|d| fx.on(d));
    let start = match scope.period.as_deref() {
        Some("Custom") => scope.start.and_then(|date| date.pred_opt()),
        Some("1D") => Some(today - Duration::days(1)),
        Some("1W") => Some(today - Duration::days(7)),
        Some("1M") => Some(today - Months::new(1)),
        Some("6M") => Some(today - Months::new(6)),
        Some("3M") => Some(today - Months::new(3)),
        Some("YTD") => NaiveDate::from_ymd_opt(today.year()-1, 12, 31),
        Some("1Y") => Some(today - Duration::days(365)),
        _ => None,
    };
    // Seed a shorter replay with the actual closing value, then apply only subsequent flows.
    let window = |days: &mut Vec<Day>| {
        if let Some(date) = start {
            let n = days.partition_point(|d| d.date < date);
            if n > 0 && n < days.len() {
                days.drain(..n);
                days[0].flow = days[0].value;
            }
        }
    };
    let carried = start.is_some_and(|date| days.first().is_some_and(|d| d.date < date));
    window(&mut days);
    let opening = if carried { days.first().map(|d| d.flow).unwrap_or_default() } else { Money::ZERO };
    let accounts: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, name, kind FROM visible_accounts WHERE user_id = $1 ORDER BY id")
        .bind(user.id).fetch_all(&st.db).await?;
    let index = twr_index(&days);
    let last = index.last().copied().unwrap_or(1.0);
    // Growth since the close of `date`; None when the portfolio is younger than that.
    let since = |date: NaiveDate| days.iter().position(|d| d.date == date).map(|i| last / index[i] - 1.0);
    let span = days.len() as f64 / 365.0;

    let bench_closes = by_symbol(sqlx::query_as("SELECT symbol, date, close FROM benchmark_prices").fetch_all(&st.db).await?);
    let benchmarks: Vec<_> = BENCHMARKS.iter().filter(|(s, _)| bench_closes.contains_key(*s)).map(|(symbol, label)| {
        let quote = |date| on_or_before(&bench_closes, symbol, date);
        let base = days.first().and_then(|d| quote(d.date)).filter(|v| *v > Decimal::ZERO);
        (*label, what_if(&days, &quote), *symbol, base)
    }).collect();

    // Hand-entered balances (assets less debts) as they stood on a day. A balance counts from its first observation.
    let (now_other,): (i64,) = sqlx::query_as("SELECT COALESCE(sum(CASE kind WHEN 'ASSET' THEN amount_cents ELSE -amount_cents END), 0)::bigint FROM balances WHERE user_id = $1").bind(user.id).fetch_one(&st.db).await?;
    let history: BTreeMap<NaiveDate, i64> = sqlx::query_as("SELECT date, net_cents FROM balance_history WHERE user_id = $1").bind(user.id).fetch_all(&st.db).await?.into_iter().collect();
    let other = |date: NaiveDate| Money::from_cents(history.range(..=date).next_back().map(|(_, v)| *v).unwrap_or(0));
    // Net worth at the close of a day; None before the first transaction.
    let first = days.first().map(|d| d.date).into_iter().chain(history.keys().next().copied()).min();
    let net_on = |date: NaiveDate| first.filter(|start| date >= *start).map(|_| {
        let invested = days.first().filter(|f| f.date <= date).map(|f| days[((date - f.date).num_days() as usize).min(days.len()-1)].value).unwrap_or_default();
        invested + other(date)
    });

    let mut deposited = Money::ZERO;
    let points: Vec<Value> = days
        .iter()
        .enumerate()
        .filter_map(|(i, d)| {
            deposited += d.flow;
            // Keep daily detail on short ranges and both endpoints for scoped charts.
            (days.len()<=94 || (days.len() - 1 - i) % 7 == 0 || (i == 0 && start.is_some())).then(|| json!({
                "date": d.date, "value": d.value, "deposited": deposited, "net_worth": d.value + other(d.date),
                "return": index[i] - 1.0,
                "benchmarks": benchmarks.iter().map(|(_,v,_,_)| v[i]).collect::<Vec<_>>(),
                "fund_returns": benchmarks.iter().map(|(_,_,symbol,base)| {
                    let close = on_or_before(&bench_closes, symbol, d.date)?;
                    (close / (*base)? - Decimal::ONE).to_f64()
                }).collect::<Vec<_>>()
            }))
        })
        .collect();

    let worth_points: Vec<_> = first.into_iter().flat_map(|start| {
        let mut dates = vec![start];
        dates.extend((0..=(today-start).num_days()).rev().filter(|n| n % 7 == 0).map(|n| today - Duration::days(n)));
        dates.sort(); dates.dedup(); dates
    }).map(|date| json!({"date": date,"net_worth":net_on(date)})).collect();

    // Dividends.
    let year_ago = today - Duration::days(365);
    let (mut by_year, mut by_month, mut by_holding, mut ttm) = (BTreeMap::<i32, Money>::new(), BTreeMap::<String, Money>::new(), BTreeMap::<String, Money>::new(), Money::ZERO);
    let mut month = today.with_day(1).unwrap_or(today);
    for _ in 0..24 {
        by_month.insert(month.format("%Y-%m").to_string(), Money::ZERO);
        month = (month - Duration::days(1)).with_day(1).unwrap_or(month);
    }
    for (date, t) in txns.iter().filter(|(_, t)| t.kind == Kind::Dividend) {
        *by_year.entry(date.year()).or_default() += t.amount.abs();
        if let Some(m) = by_month.get_mut(&date.format("%Y-%m").to_string()) {
            *m += t.amount.abs();
        }
        if *date > year_ago {
            ttm += t.amount.abs();
            *by_holding.entry(t.symbol.clone().unwrap_or_else(|| "Other".into())).or_default() += t.amount.abs();
        }
    }
    let value = days.last().map(|d| d.value).unwrap_or_default();
    let this_month = today.with_day(1).unwrap_or(today);
    let expected = forward_dividend_months(&txns, today);
    let forecast: Vec<Value> = (1..=12).map(|i| (this_month + Months::new(i)).format("%Y-%m").to_string()).map(|m| json!({ "cents": expected.get(&m).copied().unwrap_or_default(), "month": m })).collect();

    // The last complete calendar month, for the review card on Home.
    let (month_end, month_start) = (this_month - Duration::days(1), this_month - Months::new(1));
    let in_month = |d: NaiveDate| d >= month_start && d <= month_end;
    let review = json!({
        "month": month_start.format("%Y-%m").to_string(),
        "net_worth_change_cents": net_on(month_end).map(|end| end - net_on(month_start - Duration::days(1)).unwrap_or_else(|| other(month_start))),
        "deposited_cents": days.iter().filter(|d| in_month(d.date)).map(|d| d.flow).sum::<Money>(),
        "dividends_cents": txns.iter().filter(|(d, t)| t.kind == Kind::Dividend && in_month(*d)).map(|(_, t)| t.amount.abs()).sum::<Money>(),
    });
    let pairs = |m: BTreeMap<String, Money>, key: &str| m.into_iter().map(|(k, v)| json!({ key: k, "cents": v })).collect::<Vec<_>>();

    Ok(Json(json!({
        "value_cents": value,
        "opening_cents": opening,
        "deposited_cents": deposited,
        "gain_cents": value - deposited,
        "net_worth_cents": value + Money::from_cents(now_other),
        "net_worth_year_change_cents": net_on(year_ago).map(|then| value + Money::from_cents(now_other) - then),
        "review": review,
        "returns": {
            "all": (!days.is_empty()).then_some(last - 1.0),
            "yearly": (span > 1.0).then(|| last.powf(1.0 / span) - 1.0),
            "ytd": NaiveDate::from_ymd_opt(today.year() - 1, 12, 31).and_then(since),
            "one_year": since(year_ago),
            "money_weighted": money_weighted(&days),
            "max_drawdown": max_drawdown(&index),
        },
        "benchmarks": benchmarks.iter().map(|(label, v, _, _)| json!({ "label": label, "value_cents": v.last() })).collect::<Vec<_>>(),
        "points": points, "net_worth_points": worth_points,
        // Each account on its own over the last year, weekly: what it was worth and what had been put in.
        "accounts": accounts.into_iter().filter_map(|(id, name, kind)| {
            let own: Vec<_> = txns.iter().filter(|(_, t)| t.account == id).cloned().collect();
            let mut days = daily_values(&own, today, &price, &|d| fx.on(d));
            window(&mut days);
            let value = days.last()?.value;
            let mut put_in = Money::ZERO;
            let points: Vec<Value> = days.iter().enumerate().filter_map(|(i, d)| {
                put_in += d.flow;
                let back = days.len() - 1 - i;
                (back % 7 == 0 && back <= 364).then(|| json!({ "date": d.date, "value": d.value, "deposited": put_in }))
            }).collect();
            Some(json!({ "id": id, "name": name, "kind": kind, "points": points,
                "value_cents": value, "deposited_cents": put_in, "gain_cents": value - put_in,
                "return": twr_index(&days).last().map(|v| *v - 1.0) }))
        }).collect::<Vec<_>>(),
        "dividends": {
            "last_12_months_cents": ttm,
            "next_12_months_cents": expected.values().copied().sum::<Money>(),
            "total_cents": by_year.values().copied().sum::<Money>(),
            "forecast": forecast,
            "yield": (value.cents() > 0).then(|| ttm.cents() as f64 / value.cents() as f64),
            "by_year": by_year.into_iter().map(|(y, v)| json!({ "year": y, "cents": v })).collect::<Vec<_>>(),
            "by_month": pairs(by_month, "month"),
            "by_holding": pairs(by_holding, "symbol"),
        },
    })))
}
