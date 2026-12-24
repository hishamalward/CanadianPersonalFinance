//! Market data, fetched by the daily job and after a sync. Never during a page load.
//! Prices come from Yahoo's chart endpoint (unofficial); exchange rates from the Bank of Canada (official).

use chrono::{DateTime, Duration, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{json, Value};

use crate::AppState;

/// Funds the portfolio is compared against: (symbol, label). Broad, cheap and in Canadian dollars.
pub const BENCHMARKS: [(&str, &str); 4] = [
    ("VFV.TO", "S&P 500 (VFV)"),
    ("QQC.TO", "Nasdaq-100 (QQC)"),
    ("ZEQT.TO", "All-equity fund (ZEQT)"),
    ("XIC.TO", "Canadian stocks (XIC)"),
];

pub struct Chart {
    pub closes: Vec<(NaiveDate, Decimal)>,
    /// Closes adjusted for dividends and splits.
    pub adjusted: Vec<(NaiveDate, Decimal)>,
    pub name: Option<String>,
    pub currency: Option<String>,
}

/// Reads Yahoo's chart response. Days with no close (holidays, halts) are skipped.
pub fn parse_yahoo(v: &Value) -> Option<Chart> {
    let r = v.pointer("/chart/result/0")?;
    let offset = r.pointer("/meta/gmtoffset").and_then(Value::as_i64).unwrap_or(0);
    let stamps = r.get("timestamp").and_then(Value::as_array).cloned().unwrap_or_default();
    let series = |path: &str| -> Vec<(NaiveDate, Decimal)> {
        let values = r.pointer(path).and_then(Value::as_array).cloned().unwrap_or_default();
        stamps
            .iter()
            .zip(values.iter())
            .filter_map(|(t, c)| {
                // The exchange's local date, not UTC's.
                let date = DateTime::from_timestamp(t.as_i64()? + offset, 0)?.date_naive();
                let close: Decimal = format!("{}", c.as_f64()?).parse().ok()?;
                Some((date, close.round_dp(6)))
            })
            .collect()
    };
    let (closes, adjusted) = (series("/indicators/quote/0/close"), series("/indicators/adjclose/0/adjclose"));
    let text = |p: &str| r.pointer(p).and_then(Value::as_str).map(str::to_owned);
    Some(Chart { closes, adjusted, name: text("/meta/longName").or_else(|| text("/meta/shortName")), currency: text("/meta/currency") })
}

/// Reads the Bank of Canada Valet response for the FXUSDCAD series.
pub fn parse_valet(v: &Value) -> Vec<(NaiveDate, Decimal)> {
    v.get("observations")
        .and_then(Value::as_array)
        .map(|obs| obs.iter().filter_map(|o| Some((o.get("d")?.as_str()?.parse().ok()?, o.pointer("/FXUSDCAD/v")?.as_str()?.parse().ok()?))).collect())
        .unwrap_or_default()
}

async fn get_json(st: &AppState, url: &str, query: &[(&str, String)]) -> Result<Value, Option<u16>> {
    let res = st.http.get(url).query(query).send().await.map_err(|_| None)?;
    if !res.status().is_success() {
        return Err(Some(res.status().as_u16()));
    }
    res.json().await.map_err(|_| None)
}

pub async fn debt_rate(
    axum::extract::State(st): axum::extract::State<AppState>,
    _user: crate::auth::AuthUser,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> crate::Api<axum::Json<Value>> {
    if !matches!(code.as_str(), "MYR" | "CNY" | "EUR" | "AUD") {
        return Err(crate::ApiError::invalid("Unsupported debt currency."));
    }
    let series = format!("FX{code}CAD");
    let url = format!("{}/observations/{series}/json", st.cfg.valet_url);
    let unavailable = || crate::ApiError::invalid("Bank of Canada rate unavailable. Enter a rate or retry.");
    let v = get_json(&st, &url, &[("recent", "1".into())]).await.map_err(|_| unavailable())?;
    let row = &v["observations"][0];
    let quoted: NaiveDate = row["d"].as_str().and_then(|s| s.parse().ok()).ok_or_else(unavailable)?;
    let rate: Decimal = row[series.as_str()]["v"].as_str().and_then(|s| s.parse().ok())
        .filter(|r| *r > Decimal::ZERO && *r <= Decimal::from(10)).ok_or_else(unavailable)?;
    Ok(axum::Json(json!({"rate":rate.to_string(),"quoted":quoted})))
}

async fn record_coverage(st: &AppState, feed: &str, since: NaiveDate) {
    let _ = sqlx::query("INSERT INTO market_history(feed,since) VALUES ($1,$2) ON CONFLICT(feed) DO UPDATE SET since=LEAST(market_history.since,EXCLUDED.since)")
        .bind(feed).bind(since).execute(&st.db).await;
}

/// Brings exchange rates and prices up to date for every security anyone holds.
/// Failures are counted, not fatal: one bad symbol must not block the rest.
pub async fn refresh(st: &AppState) -> Value {
    let today = Utc::now().date_naive();
    let (mut fx_added, mut prices_added, mut ok, mut failed) = (0u64, 0u64, 0u32, Vec::<String>::new());

    let fx_start: Option<(Option<NaiveDate>,)> =
        sqlx::query_as("SELECT CASE WHEN desired < COALESCE((SELECT since FROM market_history WHERE feed='fx'), (SELECT min(date) FROM fx_rates)) THEN desired ELSE COALESCE((SELECT max(date)+1 FROM fx_rates), desired) END FROM (SELECT min(date)-7 AS desired FROM transactions) t").fetch_optional(&st.db).await.unwrap_or(None);
    if let Some(start) = fx_start.and_then(|r| r.0).filter(|d| *d <= today) {
        match get_json(st, &format!("{}/observations/FXUSDCAD/json", st.cfg.valet_url), &[("start_date", start.to_string())]).await {
            Ok(v) => {
                let (dates, rates): (Vec<NaiveDate>, Vec<Decimal>) = parse_valet(&v).into_iter().unzip();
                let r = sqlx::query("INSERT INTO fx_rates (date, usd_cad) SELECT * FROM UNNEST($1::date[], $2::numeric[]) ON CONFLICT (date) DO UPDATE SET usd_cad = EXCLUDED.usd_cad").bind(&dates).bind(&rates).execute(&st.db).await;
                if let Ok(result) = r {
                    fx_added = result.rows_affected();
                    if !dates.is_empty() { record_coverage(st, "fx", start).await; }
                } else { failed.push("USD/CAD".into()); }
            }
            Err(_) => failed.push("USD/CAD".into()),
        }
    }

    let symbols: Vec<(String, NaiveDate)> = sqlx::query_as(
        // The newest stored day is fetched again: a refresh during market hours stores a part-day price, and this replaces it with the close.
        "SELECT s.symbol, CASE WHEN t.desired < COALESCE(h.since,p.first) THEN t.desired ELSE COALESCE(p.last,t.desired) END
         FROM securities s JOIN (SELECT symbol,min(date)-7 AS desired FROM transactions GROUP BY symbol) t ON t.symbol=s.symbol
         LEFT JOIN (SELECT symbol,min(date) AS first,max(date) AS last FROM prices GROUP BY symbol) p ON p.symbol=s.symbol
         LEFT JOIN market_history h ON h.feed='security:' || s.symbol WHERE s.priced",
    )
    .fetch_all(&st.db)
    .await
    .unwrap_or_default();

    for (symbol, start) in symbols {
        if start > today {
            continue;
        }
        let epoch = |d: NaiveDate| d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp()).unwrap_or(0).to_string();
        let url = format!("{}/v8/finance/chart/{}", st.cfg.yahoo_url, symbol);
        match get_json(st, &url, &[("period1", epoch(start)), ("period2", epoch(today + Duration::days(1))), ("interval", "1d".into())]).await {
            Ok(v) => {
                let Some(chart) = parse_yahoo(&v) else {
                    failed.push(symbol);
                    continue;
                };
                let (dates, closes): (Vec<NaiveDate>, Vec<Decimal>) = chart.closes.into_iter().unzip();
                let r = sqlx::query("INSERT INTO prices (symbol, date, close) SELECT $1, * FROM UNNEST($2::date[], $3::numeric[]) ON CONFLICT (symbol, date) DO UPDATE SET close = EXCLUDED.close")
                    .bind(&symbol)
                    .bind(&dates)
                    .bind(&closes)
                    .execute(&st.db)
                    .await;
                if let Ok(result) = r {
                    prices_added += result.rows_affected();
                    if !dates.is_empty() { record_coverage(st, &format!("security:{symbol}"), start).await; }
                } else { failed.push(symbol); continue; }
                // Fill in the real name and currency the first time we see the security.
                let currency = chart.currency.filter(|c| c == "CAD" || c == "USD");
                let _ = sqlx::query("UPDATE securities SET name = COALESCE($2, name), currency = COALESCE($3, currency) WHERE symbol = $1 AND name = symbol")
                    .bind(&symbol)
                    .bind(chart.name)
                    .bind(currency)
                    .execute(&st.db)
                    .await;
                ok += 1;
            }
            // Yahoo does not know this symbol (pension funds): stop asking, value it at the last buy price.
            Err(Some(404)) => {
                let _ = sqlx::query("UPDATE securities SET priced = FALSE WHERE symbol = $1").bind(&symbol).execute(&st.db).await;
            }
            Err(_) => failed.push(symbol),
        }
    }
    let mut benchmarks_ok = 0;
    let first: Option<(Option<NaiveDate>,)> = sqlx::query_as("SELECT min(date) - 7 FROM transactions").fetch_optional(&st.db).await.unwrap_or(None);
    if let Some(start) = first.and_then(|r| r.0) {
        for (symbol, _) in BENCHMARKS {
            let epoch = |d: NaiveDate| d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp()).unwrap_or(0).to_string();
            let url = format!("{}/v8/finance/chart/{}", st.cfg.yahoo_url, symbol);
            let Some(chart) = get_json(st, &url, &[("period1", epoch(start)), ("period2", epoch(today + Duration::days(1))), ("interval", "1d".into())]).await.ok().and_then(|v| parse_yahoo(&v)) else {
                failed.push(format!("benchmark {symbol}"));
                continue;
            };
            let (dates, closes): (Vec<NaiveDate>, Vec<Decimal>) = chart.adjusted.into_iter().unzip();
            let r = sqlx::query("INSERT INTO benchmark_prices (symbol, date, close) SELECT $1, * FROM UNNEST($2::date[], $3::numeric[]) ON CONFLICT (symbol, date) DO UPDATE SET close = EXCLUDED.close")
                .bind(symbol)
                .bind(&dates)
                .bind(&closes)
                .execute(&st.db)
                .await;
            benchmarks_ok += r.is_ok() as u32;
        }
    }
    if !failed.is_empty() {
        eprintln!("market refresh failed for: {}", failed.join(", "));
    }
    json!({ "fx_added": fx_added, "prices_added": prices_added, "symbols_ok": ok, "benchmarks_ok": benchmarks_ok, "failed": failed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_yahoo_closes_on_the_exchange_local_date_and_skips_gaps() {
        // 2024-01-02 14:30 UTC is 09:30 in Toronto; the null close is a halted day.
        let v = json!({"chart":{"result":[{"meta":{"currency":"CAD","longName":"Vanguard S&P 500 Index ETF","gmtoffset":-18000},
            "timestamp":[1704205800, 1704292200, 1704378600],
            "indicators":{"quote":[{"close":[112.34, null, 113.5]}]}}]}});
        let c = parse_yahoo(&v).unwrap();
        assert_eq!(c.closes, vec![("2024-01-02".parse().unwrap(), "112.34".parse().unwrap()), ("2024-01-04".parse().unwrap(), "113.5".parse().unwrap())]);
        assert_eq!(c.name.as_deref(), Some("Vanguard S&P 500 Index ETF"));
        assert_eq!(c.currency.as_deref(), Some("CAD"));
    }

    #[test]
    fn reads_bank_of_canada_rates() {
        let v = json!({"observations":[{"d":"2024-01-02","FXUSDCAD":{"v":"1.3316"}},{"d":"2024-01-03","FXUSDCAD":{"v":"1.3352"}}]});
        assert_eq!(parse_valet(&v), vec![("2024-01-02".parse().unwrap(), "1.3316".parse().unwrap()), ("2024-01-03".parse().unwrap(), "1.3352".parse().unwrap())]);
        assert!(parse_valet(&json!({"message":"Series not found"})).is_empty());
    }
}
