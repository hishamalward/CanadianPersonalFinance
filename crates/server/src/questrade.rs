//! Questrade connection and sync.
//! The refresh token is the only credential the app stores. It is encrypted at rest,
//! single-use, and replaced on every sync, so each new one is saved before anything else can fail.

use std::collections::HashMap;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use calamine::{Data, DataType, Reader, Xlsx};
use chrono::{Duration, NaiveDate, Utc};
use rand::RngCore;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{json, Value};
use stash_core::dedup::new_only;
use stash_core::ledger::Kind;
use stash_core::Money;

use crate::auth::AuthUser;
use crate::{ledger, market, Api, ApiError, AppState};

const FULL_HISTORY_DAYS: i64 = 3650;
/// Each later sync re-reads the last week; duplicates are skipped by fingerprint.
const OVERLAP_DAYS: i64 = 7;

pub fn seal(key: &[u8; 32], plain: &str) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut out = nonce.to_vec();
    out.extend(Aes256Gcm::new(key.into()).encrypt(Nonce::from_slice(&nonce), plain.as_bytes()).expect("encryption cannot fail"));
    out
}

pub fn open(key: &[u8; 32], data: &[u8]) -> Option<String> {
    let (nonce, cipher) = data.split_at_checked(12)?;
    String::from_utf8(Aes256Gcm::new(key.into()).decrypt(Nonce::from_slice(nonce), cipher).ok()?).ok()
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    api_server: String,
}

#[derive(Deserialize)]
struct QtAccount {
    number: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub trade_date: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub symbol: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub quantity: f64,
    #[serde(default)]
    pub price: f64,
    #[serde(default)]
    pub net_amount: f64,
}

/// Questrade's activity types mapped to ours. Unknown types are ignored.
pub fn map_kind(kind: &str, action: &str) -> Option<Kind> {
    Some(match kind.trim() {
        "Deposits" | "Deposit" | "Electronic Funds Transfer" | "EFT" | "Transfers" | "Transfer" | "Transfer In" | "Journals" | "Journal" | "CON" => Kind::Deposit,
        "Withdrawals" | "Withdrawal" | "Transfer Out" => Kind::Withdrawal,
        "Trades" if action.to_lowercase().contains("sell") => Kind::Sell,
        "Trades" if action.eq_ignore_ascii_case("buy") || action.eq_ignore_ascii_case("bot") => Kind::Buy,
        "Trades" if action.eq_ignore_ascii_case("sld") => Kind::Sell,
        "Dividends" | "Interest" => Kind::Dividend,
        "Fees" | "Fees and rebates" | "Fee" => Kind::Fee,
        _ => return None,
    })
}

/// Only recognized taxable accounts enter the personal capital-gains pool.
pub fn map_account_kind(kind: &str) -> &'static str {
    let label = kind.trim().to_uppercase();
    for word in label.split(|c: char| !c.is_ascii_alphanumeric()) {
        match word {
            "TFSA" => return "TFSA", "FHSA" => return "FHSA",
            "RRSP" | "SRRSP" | "RSP" | "SPOUSALRSP" => return "RRSP",
            "DCPP" | "RPP" => return "DCPP",
            "RESP" | "FRESP" | "INDRESP" | "FAMRESP" => return "RESP",
            "LIRA" | "LRSP" | "LIF" | "LRIF" | "RRIF" | "RIF" | "RLIF" | "RLSP" | "RDSP" | "PRIF" => return "REGISTERED",
            _ => {}
        }
    }
    match label.as_str() {
        "MARGIN" | "CASH" | "INDIVIDUAL" | "JOINT" | "INDIVIDUAL CASH" | "INDIVIDUAL MARGIN" | "JOINT CASH" | "JOINT MARGIN" => "NON_REG",
        _ => "REVIEW",
    }
}

fn dec(f: f64) -> Decimal {
    // f64's shortest printed form is what the broker sent (33.45, not 33.4500000001).
    format!("{f}").parse().unwrap_or_default()
}

struct Row {
    date: NaiveDate,
    kind: Kind,
    symbol: Option<String>,
    units: Option<Decimal>,
    price: Option<Decimal>,
    amount: Money,
    currency: &'static str,
    notes: String,
    room_treatment: &'static str,
    legacy_print: Option<String>,
}

fn to_row(a: &Activity) -> Option<(String, Row)> {
    let kind = map_kind(&a.kind, &a.action)?;
    let date: NaiveDate = a.trade_date.get(..10)?.parse().ok()?;
    let symbol = Some(a.symbol.trim().to_uppercase()).filter(|s| !s.is_empty());
    let units = Some(dec(a.quantity).abs()).filter(|u| kind.is_trade() && !u.is_zero());
    if kind.is_trade() && (units.is_none() || symbol.is_none()) { return None; }
    let price = Some(dec(a.price)).filter(|p| !p.is_zero());
    let amount = kind.signed(Money::from_dollars(dec(a.net_amount)));
    let notes: String = a.description.trim().chars().take(200).collect();
    let currency = if a.currency == "USD" { "USD" } else { "CAD" };
    let fingerprint = format!(
        "{date}|{}|{}|{}|{}|{}|{notes}",
        kind.as_str(),
        amount.cents(),
        symbol.as_deref().unwrap_or(""),
        units.map(|u| u.normalize().to_string()).unwrap_or_default(),
        price.map(|p| p.normalize().to_string()).unwrap_or_default()
    );
    // Keep the original receipt identity so reimport can repair existing signs in place.
    let kind = if a.net_amount < 0.0 && matches!(a.kind.trim(), "Transfers" | "Transfer" | "Journals" | "Journal" | "Electronic Funds Transfer" | "EFT") { Kind::Withdrawal } else { kind };
    if (!kind.is_trade() && symbol.is_some() && a.quantity != 0.0 && matches!(kind, Kind::Deposit | Kind::Withdrawal)) || (!matches!(a.currency.as_str(), "CAD" | "USD" | "")) { return None; }
    let amount = kind.signed(amount);
    let room_treatment = "cash";
    let cash = matches!(kind, Kind::Deposit | Kind::Withdrawal);
    let legacy_print = cash.then(|| fingerprint.clone());
    let fingerprint = if cash { format!("{fingerprint}|{}|{currency}|{}",kind.as_str(),a.kind.trim()) } else { fingerprint };
    Some((fingerprint, Row { legacy_print, room_treatment, date, kind, symbol, units, price, amount, currency, notes }))
}

/// Finds the account with this brokerage number, creating it on first sight.
async fn account_for(db: &sqlx::PgPool, user_id: i64, number: &str, label: &str, kind: &str) -> sqlx::Result<i64> {
    let last4: String = number.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    sqlx::query("INSERT INTO accounts (user_id, name, kind, external_id) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(format!("Questrade {label} {last4}"))
        .bind(kind)
        .bind(number)
        .execute(db)
        .await?;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM accounts WHERE user_id = $1 AND external_id = $2").bind(user_id).bind(number).fetch_one(db).await?;
    Ok(id)
}

/// Saves the rows not already in the account. Returns (added, already there).
async fn store(db: &sqlx::PgPool, user_id: i64, account_id: i64, incoming: Vec<(String, Row)>) -> sqlx::Result<(usize, usize)> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT id FROM accounts WHERE id=$1 AND user_id=$2 FOR UPDATE").bind(account_id).bind(user_id).fetch_one(&mut *tx).await?;
    let stored: Vec<(i64,String,String,String)> = sqlx::query_as("SELECT id,fingerprint,source,kind FROM transactions WHERE user_id=$1 AND account_id=$2 AND fingerprint IS NOT NULL ORDER BY id DESC")
        .bind(user_id).bind(account_id).fetch_all(&mut *tx).await?;
    let mut existing = HashMap::<String,i64>::new();
    let mut legacy = HashMap::<String,Vec<_>>::new();
    for (id,fp,source,kind) in stored {
        *existing.entry(fp.clone()).or_default() += 1;
        if matches!(kind.as_str(),"DEPOSIT" | "WITHDRAWAL") { legacy.entry(fp).or_default().push((id,source,kind)); }
    }
    let total = incoming.len();
    let mut fresh = vec![];
    for (fingerprint,r) in new_only(&existing,incoming) {
        if let Some((id,source,kind)) = r.legacy_print.as_ref().and_then(|fp|legacy.get_mut(fp)).and_then(Vec::pop) {
            if source == "manual+questrade" && kind != r.kind.as_str() {
                // A former sign error matched an unrelated manual receipt. Keep the manual entry.
                sqlx::query("UPDATE transactions SET source='manual',fingerprint=NULL,matched_broker_notes=NULL,matched_broker_treatment=NULL,room_treatment=COALESCE(matched_manual_treatment,room_treatment),matched_manual_treatment=NULL WHERE id=$1 AND user_id=$2")
                    .bind(id).bind(user_id).execute(&mut *tx).await?;
            } else {
                sqlx::query("UPDATE transactions SET fingerprint=$1,kind=$2,amount_cents=$3,
                    matched_manual_treatment=CASE WHEN source='manual+questrade' THEN COALESCE(matched_manual_treatment,room_treatment) END,
                    matched_broker_treatment=CASE WHEN source='manual+questrade' THEN $4 ELSE matched_broker_treatment END,
                    room_treatment=CASE WHEN treatment_confirmed OR room_treatment IN ('direct','rrsp_to_fhsa') THEN room_treatment ELSE $4 END
                    WHERE id=$5 AND user_id=$6")
                    .bind(&fingerprint).bind(r.kind.as_str()).bind(r.amount.cents()).bind(r.room_treatment).bind(id).bind(user_id).execute(&mut *tx).await?;
                continue;
            }
        }
        fresh.push((fingerprint,r));
    }
    let mut added = fresh.len();

    for (fingerprint, r) in fresh {
        if matches!(r.kind,Kind::Deposit | Kind::Withdrawal) && r.symbol.is_none() {
            // Claim at most one manual receipt per broker receipt, preserving legitimate repeats.
            let matched = sqlx::query("UPDATE transactions SET source='manual+questrade', fingerprint=$1,
                matched_broker_notes=$2, matched_broker_treatment=$3, matched_manual_treatment=room_treatment,
                room_treatment=CASE WHEN room_treatment IN ('cash','review') AND NOT treatment_confirmed THEN $3 ELSE room_treatment END WHERE id=(
                    SELECT id FROM transactions WHERE user_id=$4 AND account_id=$5 AND date=$6 AND kind=$7
                    AND amount_cents=$8 AND currency=$9 AND source='manual' AND fingerprint IS NULL AND symbol IS NULL
                    ORDER BY id LIMIT 1 FOR UPDATE)")
                .bind(&fingerprint).bind(&r.notes).bind(r.room_treatment).bind(user_id).bind(account_id)
                .bind(r.date).bind(r.kind.as_str()).bind(r.amount.cents()).bind(r.currency)
                .execute(&mut *tx).await?.rows_affected();
            if matched == 1 { added -= 1; continue; }
        }
        if let Some(s) = &r.symbol {
            ledger::ensure_security(&mut *tx, s, r.currency).await?;
        }
        sqlx::query("INSERT INTO transactions (user_id, account_id, date, kind, symbol, units, price, amount_cents, currency, notes, source, fingerprint, room_treatment) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'questrade',$11,$12)")
            .bind(user_id)
            .bind(account_id)
            .bind(r.date)
            .bind(r.kind.as_str())
            .bind(&r.symbol)
            .bind(r.units)
            .bind(r.price)
            .bind(r.amount.cents())
            .bind(r.currency)
            .bind(&r.notes)
            .bind(&fingerprint)
            .bind(r.room_treatment)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok((added, total - added))
}

/// Text cells from an activity export: an Excel workbook (first sheet) or a CSV.
pub fn file_rows(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    if !bytes.starts_with(b"PK") {
        return Ok(stash_core::spend::records(&String::from_utf8_lossy(bytes)));
    }
    let unreadable = |_| "That Excel file could not be read. Try saving it as CSV.".to_string();
    let mut book: Xlsx<_> = calamine::open_workbook_from_rs(std::io::Cursor::new(bytes)).map_err(unreadable)?;
    let range = book.worksheet_range_at(0).ok_or("That Excel file has no sheets.")?.map_err(unreadable)?;
    let cell = |c: &Data| match c {
        Data::DateTime(_) | Data::DateTimeIso(_) => c.as_datetime().map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        c => c.to_string().trim().to_owned(),
    };
    Ok(range.rows().map(|r| r.iter().map(cell).collect()).collect())
}

/// One account's worth of rows from a file. `number` is empty when the file names no account.
pub struct FileAccount {
    pub number: String,
    pub label: String,
    rows: Vec<(String, Row)>,
}

/// Reads Questrade's "export activity" layout. Columns are found by header name, so order and extra columns do not matter.
pub fn parse_export(rows: &[Vec<String>]) -> Result<(Vec<FileAccount>, usize), String> {
    let lower = |r: &Vec<String>| r.iter().map(|c| c.trim().to_lowercase()).collect::<Vec<_>>();
    let (at, header) = rows
        .iter()
        .map(lower)
        .enumerate()
        .find(|(_, h)| h.iter().any(|c| c == "action") && h.iter().any(|c| c == "net amount"))
        .ok_or("This does not look like a Questrade activity export. It needs columns named Transaction Date, Action, Net Amount and Activity Type.")?;
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let need = |names: &[&str]| col(names).ok_or(format!("The file has no \"{}\" column.", names[0]));
    let (date, action, net, kind) = (need(&["transaction date", "trade date", "date"])?, need(&["action"])?, need(&["net amount"])?, need(&["activity type", "type"])?);
    let (symbol, description, quantity, price, currency) = (col(&["symbol"]), col(&["description"]), col(&["quantity"]), col(&["price"]), col(&["currency"]));
    let (number, label) = (col(&["account #", "account number", "account"]), col(&["account type"]));

    let text = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let num = |r: &Vec<String>, i: Option<usize>| {
        let s = text(r, i);
        let digits: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
        digits.parse::<f64>().map(|v| if s.contains('-') || s.starts_with('(') { -v } else { v }).unwrap_or(0.0)
    };
    let mut accounts: Vec<FileAccount> = vec![];
    let mut unread = 0;
    for r in &rows[at + 1..] {
        if r.iter().all(|c| c.is_empty()) { continue; }
        let when = text(r, Some(date));
        let Some(day) = stash_core::spend::date(&when).or_else(|| stash_core::spend::date(when.get(..10).unwrap_or(""))) else {
            unread += 1;
            continue;
        };
        let activity = Activity { trade_date: day.to_string(), kind: text(r, Some(kind)), action: text(r, Some(action)), symbol: text(r, symbol), description: text(r, description), currency: text(r, currency), quantity: num(r, quantity), price: num(r, price), net_amount: num(r, Some(net)) };
        // Rows of a type the ledger does not track (currency conversions, corporate actions) are left out, as in the live sync.
        let Some(row) = to_row(&activity) else {
            unread += 1;
            continue;
        };
        let n = text(r, number);
        match accounts.iter_mut().find(|a| a.number == n) {
            Some(a) => a.rows.push(row),
            None => accounts.push(FileAccount { number: n, label: text(r, label), rows: vec![row] }),
        }
    }
    Ok((accounts, unread))
}

/// Account types as the export writes them ("Individual TFSA", "Group RRSP") mapped to ours.
fn kind_from_label(label: &str) -> &'static str {
    map_account_kind(label)
}

#[derive(Deserialize)]
pub struct ImportQuery {
    account_id: Option<i64>,
}

/// For accounts the API cannot reach, such as a workplace plan: the user uploads the activity file Questrade lets them download.
pub async fn import_file(State(st): State<AppState>, user: AuthUser, Query(q): Query<ImportQuery>, body: Bytes) -> Api<Json<Value>> {
    let (accounts, unread) = parse_export(&file_rows(&body).map_err(ApiError::invalid)?).map_err(ApiError::invalid)?;
    if let Some(id) = q.account_id {
        let owned: Option<(i64,)> = sqlx::query_as("SELECT id FROM accounts WHERE id = $1 AND user_id = $2").bind(id).bind(user.id).fetch_optional(&st.db).await?;
        owned.ok_or(ApiError::not_found())?;
    } else if accounts.iter().any(|a| a.number.is_empty()) {
        return Err(ApiError::invalid("This file does not say which account it is for. Pick the account first."));
    }
    let (mut imported, mut skipped) = (0, 0);
    let count = accounts.len();
    for a in accounts {
        let account_id = match q.account_id {
            Some(id) => id,
            None => account_for(&st.db, user.id, &a.number, &a.label, kind_from_label(&a.label)).await?,
        };
        let (added, dup) = store(&st.db, user.id, account_id, a.rows).await?;
        imported += added;
        skipped += dup;
    }
    market::refresh(&st).await;
    Ok(Json(json!({ "accounts": count, "imported": imported, "skipped": skipped, "unread": unread })))
}

async fn exchange(st: &AppState, refresh_token: &str) -> Result<Tokens, String> {
    let res = st
        .http
        .get(format!("{}/oauth2/token", st.cfg.questrade_login_url))
        .query(&[("grant_type", "refresh_token"), ("refresh_token", refresh_token)])
        .send()
        .await
        .map_err(|_| "Could not reach Questrade.".to_string())?;
    if !res.status().is_success() {
        return Err(format!("Questrade rejected the token ({}). Generate a new one and reconnect.", res.status().as_u16()));
    }
    res.json().await.map_err(|_| "Questrade sent an unexpected reply.".to_string())
}

async fn qt_get<T: serde::de::DeserializeOwned>(st: &AppState, t: &Tokens, path: &str, query: &[(&str, String)]) -> Result<T, String> {
    let url = format!("{}/v1/{path}", t.api_server.trim_end_matches('/'));
    let res = st.http.get(url).bearer_auth(&t.access_token).query(query).send().await.map_err(|_| "Could not reach Questrade.".to_string())?;
    if !res.status().is_success() {
        // Say which request failed and pass on Questrade's own code and message, so the cause can be read off the screen.
        let status = res.status().as_u16();
        let what = std::iter::once(path.rsplit('/').next().unwrap_or(path).to_string()).chain(query.iter().map(|(_, v)| v.chars().take(10).collect())).collect::<Vec<_>>().join(" ");
        let reply: Value = res.json().await.unwrap_or_default();
        let detail = match (&reply["code"], reply["message"].as_str()) {
            (Value::Null, _) | (_, None) => String::new(),
            (code, Some(message)) => format!(": code {code}, {}", message.chars().take(200).collect::<String>()),
        };
        return Err(format!("Questrade returned an error ({status}{detail}) for {what}."));
    }
    res.json().await.map_err(|_| "Questrade sent an unexpected reply.".to_string())
}

fn key(st: &AppState) -> Api<&[u8; 32]> {
    st.cfg.token_key.as_ref().ok_or(ApiError(StatusCode::SERVICE_UNAVAILABLE, "Brokerage connections are not set up on this server.".into()))
}

/// Trades the stored token for a fresh pair and saves the new one immediately.
/// The row lock stops two syncs from spending the same single-use token.
async fn fresh_tokens(st: &AppState, user_id: i64) -> Result<(Tokens, Option<NaiveDate>), String> {
    let key = st.cfg.token_key.as_ref().ok_or("Brokerage connections are not set up on this server.")?;
    let db_err = |e: sqlx::Error| {
        eprintln!("database error: {e}");
        "Something went wrong on our side.".to_string()
    };
    let mut tx = st.db.begin().await.map_err(db_err)?;
    let (enc, last_sync): (Vec<u8>, Option<NaiveDate>) = sqlx::query_as("SELECT refresh_token_enc, last_sync FROM questrade_connections WHERE user_id = $1 FOR UPDATE")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?
        .ok_or("Questrade is not connected.")?;
    let stored = open(key, &enc).ok_or("The stored Questrade token could not be read. Reconnect to fix this.")?;
    match exchange(st, &stored).await {
        Ok(tokens) => {
            sqlx::query("UPDATE questrade_connections SET refresh_token_enc = $2, last_error = NULL, updated_at = now() WHERE user_id = $1")
                .bind(user_id)
                .bind(seal(key, &tokens.refresh_token))
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            tx.commit().await.map_err(db_err)?;
            Ok((tokens, last_sync))
        }
        Err(e) => {
            sqlx::query("UPDATE questrade_connections SET last_error = $2, updated_at = now() WHERE user_id = $1").bind(user_id).bind(&e).execute(&mut *tx).await.map_err(db_err)?;
            tx.commit().await.map_err(db_err)?;
            Err(e)
        }
    }
}

/// Pulls new activity for every Questrade account the user has. Safe to run repeatedly.
pub async fn sync_user(st: &AppState, user_id: i64) -> Result<Value, String> {
    let (tokens, last_sync) = fresh_tokens(st, user_id).await?;
    let db_err = |e: sqlx::Error| {
        eprintln!("database error: {e}");
        "Something went wrong on our side.".to_string()
    };
    let today = Utc::now().date_naive();
    let start = last_sync.map(|d| d - Duration::days(OVERLAP_DAYS)).unwrap_or(today - Duration::days(FULL_HISTORY_DAYS));

    #[derive(Deserialize)]
    struct Accounts {
        accounts: Vec<QtAccount>,
    }
    #[derive(Deserialize)]
    struct Activities {
        #[serde(default)]
        activities: Vec<Activity>,
    }
    let accounts: Accounts = qt_get(st, &tokens, "accounts", &[]).await?;
    let (mut imported, mut skipped, mut unread) = (0usize, 0usize, 0usize);
    let mut examples = Vec::new();

    for qa in &accounts.accounts {
        let account_id = account_for(&st.db, user_id, &qa.number, &qa.kind, map_account_kind(&qa.kind)).await.map_err(db_err)?;

        // Questrade serves at most 31 calendar days per request, counted in Toronto time. These windows end at
        // 23:59:59-05:00, which is the next day there in summer, so each covers 30 dates to stay inside the limit.
        let mut incoming = Vec::new();
        let mut todo = Vec::new();
        let mut from = start;
        while from <= today {
            let to = (from + Duration::days(29)).min(today);
            todo.push((from, to));
            from = to + Duration::days(1);
        }
        todo.reverse();
        while let Some((from, to)) = todo.pop() {
            match qt_get::<Activities>(st, &tokens, &format!("accounts/{}/activities", qa.number), &[("startTime", format!("{from}T00:00:00-05:00")), ("endTime", format!("{to}T23:59:59-05:00"))]).await {
                Ok(page) => for activity in &page.activities {
                    if let Some(row) = to_row(activity) {
                        incoming.push(row);
                    } else {
                        unread += 1;
                        if examples.len() < 5 {
                            examples.push(format!("{} {} {}",activity.trade_date.get(..10).unwrap_or(""),activity.kind,activity.symbol));
                        }
                    }
                },
                // Questrade's own servers time out on some stretches (a 5xx reply). Ask again for half as many days; a single day that still fails is reported.
                Err(e) if e.contains("error (5") && from < to => {
                    let mid = from + (to - from) / 2;
                    todo.extend([(mid + Duration::days(1), to), (from, mid)]);
                }
                Err(e) => return Err(e),
            }
        }

        let (added, dup) = store(&st.db, user_id, account_id, incoming).await.map_err(db_err)?;
        imported += added;
        skipped += dup;
    }
    sqlx::query("UPDATE questrade_connections SET last_sync = $2, last_warning=COALESCE($3,last_warning), updated_at = now() WHERE user_id = $1").bind(user_id).bind(today).bind((unread > 0).then(|| format!("On {today}, {unread} unsupported or incomplete activities required review: {}. Compare your holdings with the statement.", examples.join(", ")))).execute(&st.db).await.map_err(db_err)?;
    Ok(json!({ "accounts": accounts.accounts.len(), "unread": unread, "imported": imported, "skipped": skipped }))
}

pub async fn status(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let row: Option<(Option<NaiveDate>, Option<String>, Option<String>)> = sqlx::query_as("SELECT last_sync, last_error, last_warning FROM questrade_connections WHERE user_id = $1").bind(user.id).fetch_optional(&st.db).await?;
    Ok(Json(match row {
        Some((last_sync, last_error,last_warning)) => json!({ "connected": true, "last_sync": last_sync, "last_warning": last_warning, "last_error": last_error }),
        None => json!({ "connected": false, "available": st.cfg.token_key.is_some() }),
    }))
}

#[derive(Deserialize)]
pub struct Connect {
    refresh_token: String,
}

pub async fn connect(State(st): State<AppState>, user: AuthUser, Json(body): Json<Connect>) -> Api<Json<Value>> {
    let key = key(&st)?;
    let token = body.refresh_token.trim();
    if token.is_empty() || token.len() > 200 {
        return Err(ApiError::invalid("Paste the token from Questrade's API centre."));
    }
    // Store first, then sync: the sync's own exchange proves the token and rotates it.
    sqlx::query("INSERT INTO questrade_connections (user_id, refresh_token_enc) VALUES ($1, $2) ON CONFLICT (user_id) DO UPDATE SET refresh_token_enc = EXCLUDED.refresh_token_enc, last_error = NULL, updated_at = now()")
        .bind(user.id)
        .bind(seal(key, token))
        .execute(&st.db)
        .await?;
    run_sync(&st, user.id).await.inspect_err(|_| {
        // A token Questrade refused was never valid; do not keep it. If the token was accepted and a later
        // request failed, the pasted token is spent and the stored one is its replacement, so that one stays.
        let (db, id) = (st.db.clone(), user.id);
        tokio::spawn(async move { sqlx::query("DELETE FROM questrade_connections WHERE user_id = $1 AND last_sync IS NULL AND last_error IS NOT NULL").bind(id).execute(&db).await });
    })
}

pub async fn sync(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    run_sync(&st, user.id).await
}

async fn run_sync(st: &AppState, user_id: i64) -> Api<Json<Value>> {
    let mut report = sync_user(st, user_id).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    report["market"] = market::refresh(st).await;
    // Look inside any newly held funds now, not at the next morning job.
    report["funds"] = crate::lookthrough::refresh(st).await;
    Ok(Json(report))
}

pub async fn disconnect(State(st): State<AppState>, user: AuthUser) -> Api<StatusCode> {
    sqlx::query("DELETE FROM questrade_connections WHERE user_id = $1").bind(user.id).execute(&st.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_tokens_open_only_with_the_same_key() {
        let (k1, k2) = ([7u8; 32], [8u8; 32]);
        let sealed = seal(&k1, "refresh-abc");
        assert_ne!(sealed, seal(&k1, "refresh-abc"), "each seal uses a fresh nonce");
        assert_eq!(open(&k1, &sealed).as_deref(), Some("refresh-abc"));
        assert_eq!(open(&k2, &sealed), None);
        assert_eq!(open(&k1, b"short"), None);
    }

    #[test]
    fn maps_questrade_activity_to_signed_rows() {
        let buy: Activity = serde_json::from_value(json!({"tradeDate":"2024-03-05T00:00:00.000000-05:00","type":"Trades","action":"Buy","symbol":"VFV.TO","description":"VANGUARD S&P 500","currency":"CAD","quantity":10,"price":112.34,"netAmount":-1123.4})).unwrap();
        let (fp, row) = to_row(&buy).unwrap();
        assert_eq!((row.kind, row.amount, row.units, row.date.to_string().as_str()), (Kind::Buy, Money::from_cents(-112_340), Some(Decimal::from(10)), "2024-03-05"));
        assert_eq!(fp, "2024-03-05|BUY|-112340|VFV.TO|10|112.34|VANGUARD S&P 500");

        let dep: Activity = serde_json::from_value(json!({"tradeDate":"2024-03-01T00:00:00.000000-05:00","type":"Deposits","action":"CON","netAmount":500})).unwrap();
        let (_, row) = to_row(&dep).unwrap();
        assert_eq!((row.kind, row.amount, row.units, row.symbol), (Kind::Deposit, Money::from_cents(50_000), None, None));

        assert_eq!(map_account_kind("Family FRESP"), "RESP");
        assert_eq!(map_account_kind("LIRA"), "REGISTERED");
        assert_eq!(map_account_kind("Future plan"), "REVIEW");
        let transfer: Activity = serde_json::from_value(json!({"tradeDate":"2024-03-01","type":"Transfers","netAmount":-500})).unwrap();
        let (fp, r) = to_row(&transfer).unwrap();
        assert_eq!((r.kind,r.amount,r.room_treatment), (Kind::Withdrawal,Money::from_cents(-50_000),"cash"));
        assert_ne!(Some(fp),r.legacy_print);
        let other: Activity = serde_json::from_value(json!({"tradeDate":"2024-03-01T00:00:00.000000-05:00","type":"FX conversion"})).unwrap();
        assert!(to_row(&other).is_none());
    }
}
