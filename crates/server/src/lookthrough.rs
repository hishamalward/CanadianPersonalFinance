//! What is inside the funds people hold. Fetched by the daily job and kept in the database;
//! a page load only reads what is stored.
//! Sources: Yahoo's fund summary (top holdings and sector split) and, for US-listed Vanguard funds, Vanguard's full list.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use axum::extract::State;
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::Json;
use chrono::{Duration, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use stash_core::lookthrough::{Fund, Lookup};
use stash_core::Money;

use crate::auth::AuthUser;
use crate::{Api, AppState};

/// Canadian funds that simply hold one US fund. Yahoo does not always say so.
const WRAPPERS: [(&str, &str); 2] = [("VFV.TO", "VOO"), ("QQC.TO", "QQQM")];
/// Yahoo and the fund companies' own pages show only a fund's ten largest holdings. Funds on the same index hold the
/// same companies, so one openly published full list stands in for every fund on that index.
pub fn index_files() -> Vec<(&'static [&'static str], String, &'static str)> {
    let ishares_ca = |id: &str, slug: &str, ticker: &str| format!("https://www.blackrock.com/ca/investors/en/products/{id}/{slug}/1464253357814.ajax?fileType=csv&fileName={ticker}_holdings&dataType=fund");
    vec![
        (&["VOO", "VFV.TO", "SPY", "IVV", "ZSP.TO", "XUS.TO"], "https://www.ssga.com/us/en/intermediary/library-content/products/fund-data/etfs/us/holdings-daily-us-en-spy.xlsx".into(), ""),
        (&["VCN.TO", "XIC.TO", "ZCN.TO"], ishares_ca("239837", "ishares-sptsx-capped-composite-index-etf", "XIC"), ".TO"),
        (&["QQC.TO", "QQQ", "QQQM", "XQQ.TO", "ZNQ.TO"], ishares_ca("239698", "ishares-nasdaq-100-index-etf-cadhedged-fund", "XQQ"), ""),
    ]
}

/// Reads a published holdings file (State Street's workbook or iShares' CSV): (symbol, name, weight 0..1).
/// Columns are found by name. Rows that are not shares (cash, currency forwards) are left out.
pub fn parse_index_file(rows: &[Vec<String>], suffix: &str) -> Vec<(String, String, Decimal)> {
    let lower = |r: &Vec<String>| r.iter().map(|c| c.trim().to_lowercase()).collect::<Vec<_>>();
    let Some((at, header)) = rows.iter().map(lower).enumerate().find(|(_, h)| h.iter().any(|c| c == "ticker") && h.iter().any(|c| c.starts_with("weight"))) else { return vec![] };
    let col = |f: &dyn Fn(&str) -> bool| header.iter().position(|h| f(h));
    let (Some(ticker), Some(weight)) = (col(&|h| h == "ticker"), col(&|h| h.starts_with("weight"))) else { return vec![] };
    let (name, class) = (col(&|h| h == "name"), col(&|h| h == "asset class"));
    rows[at + 1..]
        .iter()
        .filter(|r| class.is_none_or(|c| r.get(c).is_some_and(|v| v.trim().eq_ignore_ascii_case("equity"))))
        .filter_map(|r| {
            // Share classes are written "BBD.B" in these files and "BBD-B" by Yahoo.
            let symbol = format!("{}{suffix}", r.get(ticker)?.trim().to_uppercase().replace('.', "-"));
            let w: Decimal = r.get(weight)?.trim().replace(',', "").parse().ok()?;
            (valid(&symbol) && symbol.chars().any(|c| c.is_ascii_alphabetic()) && w > Decimal::ZERO).then(|| (symbol.clone(), name.and_then(|n| r.get(n)).map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).unwrap_or(symbol), w / Decimal::ONE_HUNDRED))
        })
        .collect()
}

async fn index_file(st: &AppState, url: &str, suffix: &str) -> Vec<(String, String, Decimal)> {
    let Ok(res) = st.http.get(url).send().await else { return vec![] };
    let Ok(bytes) = res.bytes().await else { return vec![] };
    crate::questrade::file_rows(&bytes).map(|rows| parse_index_file(&rows, suffix)).unwrap_or_default()
}

/// Outside requests per daily run. Whatever is left over is picked up the next day.
const BUDGET: u32 = 60;
/// Only a fund's largest holdings get their own lookup (sector, country, or a fund inside a fund).
const FOLLOW: i64 = 15;

#[derive(Debug, PartialEq, Default)]
pub struct Profile {
    pub fund: bool,
    pub name: Option<String>,
    pub sector: Option<String>,
    pub country: Option<String>,
    pub sectors: Vec<(String, Decimal)>,
    /// (symbol, name, weight 0..1)
    pub holdings: Vec<(String, String, Decimal)>,
}

fn num(v: &Value) -> Option<Decimal> {
    let f = v.as_f64().or_else(|| v.get("raw")?.as_f64()).or_else(|| v.as_str()?.parse().ok())?;
    Decimal::try_from(f).ok().map(|d| d.round_dp(8))
}

/// One spelling for sectors, whether they come from a fund ("financial_services") or a company ("Financial Services").
fn sector_name(raw: &str) -> String {
    match raw.to_lowercase().replace(['_', ' '], "").as_str() {
        "realestate" => "Real estate",
        "consumercyclical" => "Consumer cyclical",
        "consumerdefensive" => "Consumer defensive",
        "basicmaterials" => "Materials",
        "technology" => "Technology",
        "communicationservices" => "Communication",
        "financialservices" => "Financials",
        "utilities" => "Utilities",
        "industrials" => "Industrials",
        "energy" => "Energy",
        "healthcare" => "Healthcare",
        _ => return raw.to_owned(),
    }
    .to_owned()
}

/// Symbols arrive from outside services and go into URLs, so only plain ticker characters pass.
fn valid(symbol: &str) -> bool {
    !symbol.is_empty() && symbol.len() <= 20 && symbol.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '='))
}

pub fn parse_summary(v: &Value) -> Option<Profile> {
    let r = v.pointer("/quoteSummary/result/0")?;
    let text = |p: &str| r.pointer(p).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
    let list = |p: &str| r.pointer(p).and_then(Value::as_array).cloned().unwrap_or_default();
    Some(Profile {
        fund: matches!(r.pointer("/quoteType/quoteType").and_then(Value::as_str), Some("ETF" | "MUTUALFUND")),
        name: text("/quoteType/longName").or_else(|| text("/quoteType/shortName")),
        sector: text("/assetProfile/sector").map(|s| sector_name(&s)),
        country: text("/assetProfile/country"),
        sectors: list("/topHoldings/sectorWeightings")
            .iter()
            .filter_map(|o| o.as_object()?.iter().next().and_then(|(k, w)| Some((sector_name(k), num(w)?))))
            .filter(|(_, w)| !w.is_zero())
            .collect(),
        holdings: list("/topHoldings/holdings")
            .iter()
            .filter_map(|h| {
                let symbol = h.get("symbol")?.as_str()?.to_uppercase();
                valid(&symbol).then(|| Some((symbol.clone(), h.get("holdingName").and_then(Value::as_str).unwrap_or(&symbol).to_owned(), num(h.get("holdingPercent")?)?)))?
            })
            .collect(),
    })
}

/// Vanguard's holdings page: (holdings, link to the next page).
pub fn parse_vanguard(v: &Value) -> (Vec<(String, String, Decimal)>, Option<String>) {
    let holdings = v
        .pointer("/fund/entity")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let symbol = e.get("ticker")?.as_str()?.to_uppercase();
                    let name = e.get("longName").or(e.get("shortName")).and_then(Value::as_str).unwrap_or(&symbol).to_owned();
                    valid(&symbol).then(|| Some((symbol.clone(), name, num(e.get("percentWeight")?)? / Decimal::ONE_HUNDRED)))?
                })
                .collect()
        })
        .unwrap_or_default();
    (holdings, v.pointer("/next/href").and_then(Value::as_str).map(str::to_owned))
}

struct Yahoo {
    cookie: String,
    crumb: String,
}

/// Yahoo's summary endpoint wants a cookie and a matching "crumb" first.
async fn yahoo_session(st: &AppState) -> Option<Yahoo> {
    let res = st.http.get(&st.cfg.yahoo_cookie_url).send().await.ok()?;
    let cookie = res.headers().get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned)).collect::<Vec<_>>().join("; ");
    let crumb = st.http.get(format!("{}/v1/test/getcrumb", st.cfg.yahoo_url)).header(COOKIE, &cookie).send().await.ok()?.text().await.ok()?;
    (!cookie.is_empty() && !crumb.is_empty() && crumb.len() < 64 && !crumb.contains(['<', '{'])).then_some(Yahoo { cookie, crumb })
}

/// Ok(None) means Yahoo does not know the symbol; Err means the request itself failed.
async fn summary(st: &AppState, y: &Yahoo, symbol: &str) -> Result<Option<Profile>, ()> {
    let url = format!("{}/v10/finance/quoteSummary/{symbol}", st.cfg.yahoo_url);
    let res = st.http.get(url).query(&[("modules", "topHoldings,assetProfile,quoteType"), ("crumb", &y.crumb)]).header(COOKIE, &y.cookie).send().await.map_err(|_| ())?;
    match res.status().as_u16() {
        404 => Ok(None),
        200 => Ok(parse_summary(&res.json().await.map_err(|_| ())?)),
        _ => Err(()),
    }
}

async fn vanguard(st: &AppState, ticker: &str) -> Vec<(String, String, Decimal)> {
    let mut url = format!("{}/investment-products/etfs/profile/api/{}/portfolio-holding/stock", st.cfg.vanguard_url, ticker.to_lowercase());
    let mut all = vec![];
    for _ in 0..10 {
        let Ok(res) = st.http.get(&url).header("accept", "application/json").send().await else { break };
        let Ok(v) = res.json::<Value>().await else { break };
        let (mut page, next) = parse_vanguard(&v);
        all.append(&mut page);
        // Follow "next" only while it stays on Vanguard's own site.
        match next.filter(|n| n.starts_with(&st.cfg.vanguard_url)) {
            Some(n) => url = n,
            None => break,
        }
    }
    all
}

async fn load(st: &AppState, y: &Yahoo, symbol: &str) -> Result<Option<Profile>, ()> {
    let mut found = summary(st, y, symbol).await?;
    if found.is_none() && !symbol.contains('.') {
        // Funds list Canadian holdings without their exchange suffix.
        found = summary(st, y, &format!("{symbol}.TO")).await?;
    }
    let Some(mut p) = found else { return Ok(None) };
    if let Some((_, url, suffix)) = st.cfg.index_files.iter().find(|(funds, _, _)| funds.contains(&symbol)) {
        let full = index_file(st, url, suffix).await;
        if full.len() > p.holdings.len() {
            p.fund = true;
            p.holdings = full;
            return Ok(Some(p));
        }
    }
    if let Some((_, inner)) = WRAPPERS.iter().find(|(w, _)| *w == symbol) {
        p.fund = true;
        p.holdings = vec![(inner.to_string(), inner.to_string(), Decimal::ONE)];
    } else if p.fund && !symbol.contains('.') && p.name.as_deref().is_some_and(|n| n.to_lowercase().contains("vanguard")) {
        let full = vanguard(st, symbol).await;
        if full.len() > p.holdings.len() {
            p.holdings = full;
        }
    }
    Ok(Some(p))
}

async fn save(st: &AppState, symbol: &str, p: Option<Profile>, today: NaiveDate) -> sqlx::Result<()> {
    let p = p.unwrap_or_default();
    let kind = if p.fund { "FUND" } else if p.name.is_some() { "STOCK" } else { "UNKNOWN" };
    let mut tx = st.db.begin().await?;
    sqlx::query("INSERT INTO profiles (symbol, kind, name, sector, country, fetched_on) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (symbol) DO UPDATE SET kind = $2, name = $3, sector = $4, country = $5, fetched_on = $6")
        .bind(symbol)
        .bind(kind)
        .bind(p.name.as_deref().unwrap_or(symbol))
        .bind(&p.sector)
        .bind(&p.country)
        .bind(today)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM fund_holdings WHERE fund = $1").bind(symbol).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM fund_sectors WHERE fund = $1").bind(symbol).execute(&mut *tx).await?;
    // A list can name the same symbol twice; the table holds one row each.
    let mut holdings = BTreeMap::<String, (String, Decimal)>::new();
    for (s, name, w) in p.holdings {
        holdings.entry(s).or_insert((name, Decimal::ZERO)).1 += w;
    }
    let (symbols, rest): (Vec<String>, Vec<(String, Decimal)>) = holdings.into_iter().unzip();
    let (names, weights): (Vec<String>, Vec<Decimal>) = rest.into_iter().unzip();
    sqlx::query("INSERT INTO fund_holdings (fund, symbol, name, weight) SELECT $1, * FROM UNNEST($2::text[], $3::text[], $4::numeric[])").bind(symbol).bind(&symbols).bind(&names).bind(&weights).execute(&mut *tx).await?;
    let (sectors, weights): (Vec<String>, Vec<Decimal>) = p.sectors.into_iter().collect::<BTreeMap<_, _>>().into_iter().unzip();
    sqlx::query("INSERT INTO fund_sectors (fund, sector, weight) SELECT $1, * FROM UNNEST($2::text[], $3::numeric[])").bind(symbol).bind(&sectors).bind(&weights).execute(&mut *tx).await?;
    tx.commit().await
}

/// Walks from every held security down into the funds it contains, fetching whatever is missing or stale.
pub async fn refresh(st: &AppState) -> Value {
    let today = Utc::now().date_naive();
    let held: Vec<(String,)> = sqlx::query_as("SELECT DISTINCT t.symbol FROM transactions t JOIN securities s ON s.symbol = t.symbol WHERE s.priced AND NOT s.is_cash_equiv").fetch_all(&st.db).await.unwrap_or_default();
    let mut queue: VecDeque<(String, u8)> = held.into_iter().map(|(s,)| (s, 0)).collect();
    let (mut seen, mut session, mut budget, mut fetched, mut failed, mut waiting) = (HashSet::new(), None, BUDGET, 0u32, Vec::<String>::new(), 0u32);

    while let Some((symbol, depth)) = queue.pop_front() {
        if !valid(&symbol) || !seen.insert(symbol.clone()) {
            continue;
        }
        let known: Option<(String, NaiveDate)> = sqlx::query_as("SELECT kind, fetched_on FROM profiles WHERE symbol = $1").bind(&symbol).fetch_optional(&st.db).await.unwrap_or(None);
        // Companies rarely change sector or country; fund contents drift every month.
        let fresh = known.is_some_and(|(kind, on)| today - on < Duration::days(if kind == "STOCK" { 180 } else { 30 }));
        if !fresh && budget == 0 {
            waiting += 1;
        } else if !fresh {
            if session.is_none() {
                session = yahoo_session(st).await;
            }
            let Some(y) = &session else {
                eprintln!("look-through: Yahoo gave no session");
                return json!({ "error": "no session" });
            };
            budget -= 1;
            let saved = match load(st, y, &symbol).await {
                Ok(p) => save(st, &symbol, p, today).await.is_ok(),
                Err(()) => false,
            };
            if saved { fetched += 1 } else { failed.push(symbol.clone()) }
        }
        if depth < 3 {
            let inside: Vec<(String,)> = sqlx::query_as("SELECT symbol FROM fund_holdings WHERE fund = $1 ORDER BY weight DESC LIMIT $2").bind(&symbol).bind(FOLLOW).fetch_all(&st.db).await.unwrap_or_default();
            queue.extend(inside.into_iter().map(|(s,)| (s, depth + 1)));
        }
    }
    if !failed.is_empty() {
        eprintln!("look-through failed for: {}", failed.join(", "));
    }
    // Totals in store, so the job log shows whether lookups are returning real contents.
    let known: Vec<(String, i64)> = sqlx::query_as("SELECT kind, count(*) FROM profiles GROUP BY kind UNION ALL SELECT 'HOLDINGS', count(*) FROM fund_holdings UNION ALL SELECT 'FUNDS_WITH_HOLDINGS', count(DISTINCT fund) FROM fund_holdings").fetch_all(&st.db).await.unwrap_or_default();
    json!({ "fetched": fetched, "failed": failed.len(), "waiting": waiting, "known": known.into_iter().collect::<BTreeMap<_, _>>() })
}

pub async fn exposure(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let valued = crate::ledger::valued(&st.db, user.id).await?;
    let mut held = BTreeMap::<String, Money>::new();
    for p in valued.values.iter().flat_map(|v| &v.positions).filter(|p| !p.is_cash_equiv) {
        *held.entry(p.symbol.clone()).or_default() += p.market;
    }
    let positions: Vec<(String, Money)> = held.into_iter().collect();

    let profiles: Vec<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as("SELECT symbol, kind, name, sector, country FROM profiles").fetch_all(&st.db).await?;
    let holdings: Vec<(String, String, String, Decimal)> = sqlx::query_as("SELECT fund, symbol, name, weight FROM fund_holdings ORDER BY fund, weight DESC").fetch_all(&st.db).await?;
    let sectors: Vec<(String, String, Decimal)> = sqlx::query_as("SELECT fund, sector, weight FROM fund_sectors").fetch_all(&st.db).await?;

    let mut funds: HashMap<String, Fund> = profiles.iter().filter(|p| p.1 == "FUND").map(|p| (p.0.clone(), Fund::default())).collect();
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (fund, symbol, name, weight) in &holdings {
        names.insert(symbol, name);
        if let Some(f) = funds.get_mut(fund) {
            f.holdings.push((symbol.clone(), *weight));
        }
    }
    for (fund, sector, weight) in sectors {
        if let Some(f) = funds.get_mut(&fund) {
            f.sectors.push((sector, weight));
        }
    }
    let by_symbol: HashMap<&str, &(String, String, String, Option<String>, Option<String>)> = profiles.iter().map(|p| (p.0.as_str(), p)).collect();
    names.extend(profiles.iter().map(|p| (p.0.as_str(), p.2.as_str())));
    names.extend(valued.names.iter().map(|(k, v)| (k.as_str(), v.as_str())));

    let sector_of = |s: &str| by_symbol.get(s)?.3.clone();
    // No profile yet: a Toronto listing is at least known to be Canadian.
    let country_of = |s: &str| by_symbol.get(s).and_then(|p| p.4.clone()).or_else(|| s.ends_with(".TO").then(|| "Canada".to_owned()));
    let b = Lookup { funds: &funds, sector_of: &sector_of, country_of: &country_of }.breakdown(&positions);

    let share = |v: Money| if b.total.cents() > 0 { v.cents() as f64 / b.total.cents() as f64 } else { 0.0 };
    let companies: Vec<_> = b.stocks.iter().filter(|e| !e.rest).collect();
    let unseen: Money = b.stocks.iter().filter(|e| e.rest).map(|e| e.value).sum();
    let parts = |v: &[(String, Money)]| v.iter().map(|(name, cents)| json!({ "name": name, "cents": cents, "share": share(*cents) })).collect::<Vec<_>>();

    Ok(Json(json!({
        "total_cents": b.total,
        // Held securities the nightly job has not looked up yet.
        "pending": positions.iter().filter(|(s, _)| !by_symbol.contains_key(s.as_str())).count(),
        "companies": companies.len(),
        "seen_share": share(b.total - unseen),
        "top10_share": share(companies.iter().take(10).map(|e| e.value).sum()),
        "held": positions.iter().cloned().collect::<BTreeMap<_,_>>(),
        "sector_sources": b.sector_sources,
        "country_sources": b.country_sources,
        "stocks": b.stocks.iter().map(|e| json!({
            "symbol": e.symbol, "name": names.get(e.symbol.as_str()).unwrap_or(&e.symbol.as_str()), "cents": e.value, "share": share(e.value), "rest": e.rest,
            "via": e.via.iter().map(|(symbol, cents)| json!({ "symbol": symbol, "cents": cents })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "sectors": parts(&b.sectors),
        "countries": parts(&b.countries),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_fund_and_a_company_from_yahoo() {
        let fund = json!({"quoteSummary":{"result":[{
            "quoteType":{"quoteType":"ETF","longName":"iShares Core Equity ETF Portfolio"},
            "topHoldings":{"holdings":[{"symbol":"ITOT","holdingName":"iShares Core S&P Total US","holdingPercent":{"raw":0.4512,"fmt":"45.12%"}},{"symbol":"","holdingName":"cash","holdingPercent":0.01}],
                "sectorWeightings":[{"technology":{"raw":0.25}},{"financial_services":0.2},{"utilities":{"raw":0.0}}]}}]}});
        let p = parse_summary(&fund).unwrap();
        assert!(p.fund);
        assert_eq!(p.holdings, vec![("ITOT".to_string(), "iShares Core S&P Total US".to_string(), "0.4512".parse().unwrap())]);
        assert_eq!(p.sectors, vec![("Technology".to_string(), "0.25".parse().unwrap()), ("Financials".to_string(), "0.2".parse().unwrap())]);

        let company = json!({"quoteSummary":{"result":[{"quoteType":{"quoteType":"EQUITY","shortName":"Royal Bank"},"assetProfile":{"sector":"Financial Services","country":"Canada"}}]}});
        let p = parse_summary(&company).unwrap();
        assert_eq!((p.fund, p.sector.as_deref(), p.country.as_deref()), (false, Some("Financials"), Some("Canada")));
        assert!(parse_summary(&json!({"quoteSummary":{"result":null,"error":{"code":"Not Found"}}})).is_none());
    }

    #[test]
    fn reads_vanguard_pages_and_rejects_odd_symbols() {
        let v = json!({"fund":{"entity":[{"ticker":"AAPL","longName":"Apple Inc.","percentWeight":"7.05"},{"ticker":"../x","percentWeight":"1"},{"ticker":"","percentWeight":"1"}]},"next":{"href":"https://example.test/2"}});
        let (holdings, next) = parse_vanguard(&v);
        assert_eq!(holdings, vec![("AAPL".to_string(), "Apple Inc.".to_string(), "0.0705".parse().unwrap())]);
        assert_eq!(next.as_deref(), Some("https://example.test/2"));
        assert!(valid("BRK-B") && valid("RY.TO") && !valid("A/B") && !valid("A?b=1"));
    }
}
