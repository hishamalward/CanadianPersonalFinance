//! Capital gains and taxable investment income for non-registered accounts.

use std::collections::{BTreeMap, HashSet};

use axum::extract::{Query, State};
use serde::Deserialize;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::IntoResponse;
use axum::Json;
use chrono::Datelike;
use serde_json::{json, Value};
use stash_core::acb::{realized, Sale};
use stash_core::ledger::Kind;
use stash_core::Money;

use crate::auth::AuthUser;
use crate::ledger::{load_txns_cad, Fx};
use crate::{Api, AppState};

/// (sales, dividends by year) from the user's taxable accounts.
async fn taxable(st: &AppState, user_id: i64) -> sqlx::Result<(Vec<Sale>, BTreeMap<i32, Money>)> {
    let ids: HashSet<i64> = sqlx::query_as("SELECT id FROM accounts WHERE user_id = $1 AND kind = 'NON_REG'").bind(user_id).fetch_all(&st.db).await?.into_iter().map(|(id,): (i64,)| id).collect();
    let fx = Fx::load(&st.db).await?;
    let txns: Vec<_> = load_txns_cad(&st.db, user_id, &fx).await?.into_iter().filter(|(_, t)| ids.contains(&t.account)).collect();
    let mut dividends = BTreeMap::new();
    for (date, t) in txns.iter().filter(|(_, t)| t.kind == Kind::Dividend) {
        *dividends.entry(date.year()).or_default() += t.amount.abs();
    }
    Ok((realized(&txns), dividends))
}

pub async fn gains(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let (sales, dividends) = taxable(&st, user.id).await?;
    // year -> (proceeds, cost, gains, losses)
    let mut years = BTreeMap::<i32, [Money; 4]>::new();
    let mut incomplete = HashSet::new();
    for s in &sales {
        let y = years.entry(s.date.year()).or_default();
        y[0] += s.proceeds;
        if let (Some(cost),Some(gain)) = (s.cost,s.gain) {
            y[1] += cost;
            y[if gain >= Money::ZERO { 2 } else { 3 }] += gain;
        } else { incomplete.insert(s.date.year()); }
    }
    for year in dividends.keys() {
        years.entry(*year).or_default();
    }
    let years: Vec<Value> = years
        .into_iter()
        .rev()
        .map(|(year, [proceeds, cost, gains, losses])| {
            let net = gains + losses;
            // Half of a net gain is taxable. A net loss is not deducted from other income; it carries to other years.
            let known = !incomplete.contains(&year);
            json!({ "year": year, "proceeds_cents": proceeds, "cost_cents": known.then_some(cost), "gains_cents": known.then_some(gains), "losses_cents": known.then_some(losses), "net_cents": known.then_some(net),
                    "taxable_cents": known.then(|| Money::from_cents((net.cents().max(0) + 1) / 2)), "dividends_cents": dividends.get(&year).copied().unwrap_or_default() })
        })
        .collect();
    let review: i64 = sqlx::query_scalar("SELECT count(*) FROM accounts WHERE user_id=$1 AND kind='REVIEW'").bind(user.id).fetch_one(&st.db).await?;
    Ok(Json(json!({ "review_accounts": review, "years": years, "sales": sales.iter().rev().collect::<Vec<_>>() })))
}

/// The same sales as a spreadsheet, in the columns Schedule 3 asks for.
#[derive(Deserialize)]
pub struct TaxYear { year: Option<i32> }

pub async fn gains_csv(State(st): State<AppState>, user: AuthUser, Query(q): Query<TaxYear>) -> Api<impl IntoResponse> {
    let (sales, _) = taxable(&st, user.id).await?;
    let mut csv = String::from("Date,Symbol,Units,Proceeds,Adjusted cost base,Gain or loss\n");
    for s in sales.into_iter().filter(|s| q.year.is_none_or(|y| y == s.date.year())) {
        let (Some(cost),Some(gain)) = (s.cost,s.gain) else { return Err(crate::ApiError::invalid("Import missing acquisition history before exporting this year.")); };
        let symbol = if s.symbol.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) && s.symbol.starts_with(|c: char| c.is_ascii_alphanumeric()) { s.symbol } else { format!("\"'{}\"",s.symbol.replace('"',"\"\"")) };
        csv.push_str(&format!("{},{},{},{},{},{}\n", s.date, symbol, s.units.normalize(), s.proceeds, cost, gain));
    }
    Ok(([(CONTENT_TYPE, "text/csv; charset=utf-8"), (CONTENT_DISPOSITION, "attachment; filename=\"capital-gains.csv\"")], csv))
}
