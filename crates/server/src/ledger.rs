//! Accounts, transactions and holdings. Every query filters by the signed-in user.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use stash_core::ledger::{positions, valuate, Kind, Txn};
use stash_core::Money;

use crate::auth::AuthUser;
use crate::{Api, ApiError, AppState};

pub const ACCOUNT_KINDS: [&str; 12] = ["TFSA", "RRSP", "FHSA", "DCPP", "NON_REG", "CHEQUING", "SAVINGS", "CREDIT", "CASH", "RESP", "REGISTERED", "REVIEW"];

#[derive(Serialize, sqlx::FromRow)]
pub struct Account {
    id: i64,
    name: String,
    kind: String,
}

pub async fn list_accounts(State(st): State<AppState>, user: AuthUser) -> Api<Json<Vec<Account>>> {
    let rows = sqlx::query_as("SELECT id, name, kind FROM visible_accounts WHERE user_id = $1 ORDER BY id").bind(user.id).fetch_all(&st.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewAccount {
    name: String,
    kind: String,
}

pub async fn create_account(State(st): State<AppState>, user: AuthUser, Json(body): Json<NewAccount>) -> Api<(StatusCode, Json<Account>)> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::invalid("Give the account a name of up to 60 characters."));
    }
    if !ACCOUNT_KINDS.contains(&body.kind.as_str()) {
        return Err(ApiError::invalid("Unknown account type."));
    }
    let row = sqlx::query_as("INSERT INTO accounts (user_id, name, kind) VALUES ($1, $2, $3) ON CONFLICT (user_id, name) DO NOTHING RETURNING id, name, kind")
        .bind(user.id)
        .bind(name)
        .bind(&body.kind)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError(StatusCode::CONFLICT, "You already have an account with that name.".into()))?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct ManagedAccount {
    id: i64,
    name: String,
    kind: String,
    brokerage: bool,
    entries: i64,
    hidden: bool,
}

pub async fn manage_accounts(State(st): State<AppState>, user: AuthUser) -> Api<Json<Vec<ManagedAccount>>> {
    let rows = sqlx::query_as(
        "SELECT a.id,a.name,a.kind,a.external_id IS NOT NULL AS brokerage,
                count(t.id) AS entries,a.hide_when_empty AND count(t.id)=0 AS hidden
         FROM accounts a LEFT JOIN transactions t ON t.account_id=a.id AND t.user_id=a.user_id
         WHERE a.user_id=$1 GROUP BY a.id ORDER BY a.id")
        .bind(user.id).fetch_all(&st.db).await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct Profile { name: Option<String>, hidden: Option<bool> }

pub async fn set_profile(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(body): Json<Profile>) -> Api<StatusCode> {
    let name = body.name.as_deref().map(str::trim);
    if name.is_some_and(|n| n.is_empty() || n.chars().count()>60) {
        return Err(ApiError::invalid("Give the account a name of up to 60 characters."));
    }
    let result = sqlx::query(
        "UPDATE accounts a SET name=COALESCE($1,name),hide_when_empty=COALESCE($2,hide_when_empty)
         WHERE id=$3 AND user_id=$4 AND ($2 IS NOT TRUE OR NOT EXISTS
         (SELECT 1 FROM transactions t WHERE t.account_id=a.id AND t.user_id=a.user_id))")
        .bind(name).bind(body.hidden).bind(id).bind(user.id).execute(&st.db).await;
    match result {
        Err(e) if e.as_database_error().is_some_and(|err| err.is_unique_violation()) =>
            Err(ApiError(StatusCode::CONFLICT, "That account name is already in use.".into())),
        Ok(r) if r.rows_affected()==0 => Err(ApiError::invalid("Account unavailable or already has activity.")),
        other => { other?; Ok(StatusCode::NO_CONTENT) }
    }
}

#[derive(Deserialize)]
pub struct AccountType { kind: String }
pub async fn set_kind(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>, Json(body): Json<AccountType>) -> Api<StatusCode> {
    if !ACCOUNT_KINDS.contains(&body.kind.as_str()) { return Err(ApiError::invalid("Unknown account type.")); }
    let result = sqlx::query("UPDATE accounts SET kind=$1 WHERE id=$2 AND user_id=$3").bind(body.kind).bind(id).bind(user.id).execute(&st.db).await?;
    if result.rows_affected() == 0 { return Err(ApiError::not_found()); }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, sqlx::FromRow)]
pub struct TxnRow {
    id: i64,
    date: NaiveDate,
    account_id: i64,
    account: String,
    kind: String,
    symbol: Option<String>,
    units: Option<Decimal>,
    price: Option<Decimal>,
    amount_cents: i64,
    currency: String,
    notes: String,
    source: String,
    room_treatment: String,
    account_kind: String,
    employer: bool,
}

#[derive(Deserialize)]
pub struct Page { before: Option<NaiveDate>, id: Option<i64>, review: Option<bool>, symbol: Option<String>, start: Option<NaiveDate>, end: Option<NaiveDate> }

pub async fn list_transactions(State(st): State<AppState>, user: AuthUser, Query(p): Query<Page>) -> Api<Json<Vec<TxnRow>>> {
    let rows = sqlx::query_as(
        "SELECT t.id, t.date, t.account_id, a.name AS account, t.kind, t.symbol, t.units, t.price, t.amount_cents, t.currency, t.notes, t.source, t.room_treatment, a.kind AS account_kind, t.employer \
         FROM transactions t JOIN accounts a ON a.id = t.account_id WHERE t.user_id = $1 AND ($2::date IS NULL OR (t.date,t.id)<($2,$3)) AND (NOT $4 OR t.room_treatment='review')
         AND ($5::date IS NULL OR t.date >= $5) AND ($6::date IS NULL OR t.date <= $6)
         AND ($7::text IS NULL OR strpos(upper(t.symbol), upper($7)) > 0) ORDER BY t.date DESC, t.id DESC LIMIT 500",
    )
    .bind(user.id).bind(p.before).bind(p.id).bind(p.review.unwrap_or(false))
    .bind(p.start).bind(p.end).bind(p.symbol.as_deref().map(str::trim).filter(|v| !v.is_empty()))
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct NewTxn {
    account_id: i64,
    date: NaiveDate,
    kind: String,
    symbol: Option<String>,
    units: Option<Decimal>,
    /// Dollars, any sign. The kind decides the direction.
    amount: Decimal,
    currency: Option<String>,
    notes: Option<String>,
}

pub async fn create_transaction(State(st): State<AppState>, user: AuthUser, Json(body): Json<NewTxn>) -> Api<StatusCode> {
    let kind = Kind::parse(&body.kind).ok_or(ApiError::invalid("Unknown transaction type."))?;
    let currency = body.currency.as_deref().unwrap_or("CAD");
    if !matches!(currency, "CAD" | "USD") {
        return Err(ApiError::invalid("Currency must be CAD or USD."));
    }
    if body.amount.is_zero() {
        return Err(ApiError::invalid("Enter an amount."));
    }
    let symbol = body.symbol.as_deref().map(|s| s.trim().to_uppercase()).filter(|s| !s.is_empty());
    let units = body.units.map(|u| u.abs()).filter(|u| !u.is_zero());
    if kind.is_trade() && (symbol.is_none() || units.is_none()) {
        return Err(ApiError::invalid("A buy or sell needs a symbol and a number of units."));
    }
    if symbol.as_ref().is_some_and(|s| s.len() > 20) {
        return Err(ApiError::invalid("That symbol is too long."));
    }
    let owns: Option<(i64,)> = sqlx::query_as("SELECT id FROM accounts WHERE id = $1 AND user_id = $2").bind(body.account_id).bind(user.id).fetch_optional(&st.db).await?;
    if owns.is_none() {
        return Err(ApiError::not_found());
    }
    let amount = kind.signed(Money::from_dollars(body.amount));
    let units = if kind.is_trade() { units } else { None };
    let price = units.map(|u| amount.abs().dollars() / u);
    if let Some(s) = &symbol {
        ensure_security(&st.db, s, currency).await?;
    }
    sqlx::query("INSERT INTO transactions (user_id, account_id, date, kind, symbol, units, price, amount_cents, currency, notes) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(user.id)
        .bind(body.account_id)
        .bind(body.date)
        .bind(kind.as_str())
        .bind(&symbol)
        .bind(units)
        .bind(price)
        .bind(amount.cents())
        .bind(currency)
        .bind(body.notes.unwrap_or_default().chars().take(200).collect::<String>())
        .execute(&st.db)
        .await?;
    Ok(StatusCode::CREATED)
}

pub async fn ensure_security<'e>(db: impl sqlx::PgExecutor<'e>, symbol: &str, currency: &str) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO securities (symbol, name, currency) VALUES ($1, $1, $2) ON CONFLICT (symbol) DO NOTHING").bind(symbol).bind(currency).execute(db).await?;
    Ok(())
}

pub async fn delete_transaction(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let n = sqlx::query("DELETE FROM transactions WHERE id = $1 AND user_id = $2").bind(id).bind(user.id).execute(&st.db).await?.rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// USD to CAD on a given day: the latest published rate on or before it, else the earliest known.
/// shortcut: with no rates stored at all this returns 1; the market refresh fills rates before any USD holding is valued.
pub struct Fx(pub BTreeMap<NaiveDate, Decimal>);

impl Fx {
    pub async fn load(db: &sqlx::PgPool) -> sqlx::Result<Fx> {
        let rows: Vec<(NaiveDate, Decimal)> = sqlx::query_as("SELECT date, usd_cad FROM fx_rates").fetch_all(db).await?;
        Ok(Fx(rows.into_iter().collect()))
    }
    pub fn on(&self, date: NaiveDate) -> Decimal {
        self.0.range(..=date).next_back().or_else(|| self.0.iter().next()).map(|(_, r)| *r).unwrap_or(Decimal::ONE)
    }
    pub fn latest(&self) -> Decimal {
        self.0.values().next_back().copied().unwrap_or(Decimal::ONE)
    }
    pub fn to_cad(&self, currency: &str, date: NaiveDate) -> Decimal {
        if currency == "USD" { self.on(date) } else { Decimal::ONE }
    }
}

#[derive(sqlx::FromRow)]
struct LedgerRow {
    account_id: i64,
    date: NaiveDate,
    kind: String,
    symbol: Option<String>,
    units: Option<Decimal>,
    price: Option<Decimal>,
    amount_cents: i64,
    currency: String,
}

/// The user's transactions, oldest first, converted to CAD at each day's rate.
pub async fn load_txns_cad(db: &sqlx::PgPool, user_id: i64, fx: &Fx) -> sqlx::Result<Vec<(NaiveDate, Txn)>> {
    let rows: Vec<LedgerRow> =
        sqlx::query_as("SELECT account_id, date, kind, symbol, units, price, amount_cents, currency FROM transactions WHERE user_id = $1 AND date <= (now() AT TIME ZONE 'America/Toronto')::date ORDER BY date, id").bind(user_id).fetch_all(db).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let rate = fx.to_cad(&r.currency, r.date);
            Some((
                r.date,
                Txn {
                    account: r.account_id,
                    usd_amount: (r.currency == "USD").then(|| Money::from_cents(r.amount_cents)),
                    kind: Kind::parse(&r.kind)?,
                    symbol: r.symbol,
                    units: r.units,
                    amount: Money::from_dollars(Money::from_cents(r.amount_cents).dollars() * rate),
                    price: r.price.map(|p| p * rate),
                },
            ))
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct SecurityRow {
    symbol: String,
    name: String,
    currency: String,
    is_cash_equiv: bool,
    close: Option<Decimal>,
    as_of: Option<NaiveDate>,
}

pub struct Valued {
    pub values: Vec<stash_core::ledger::AccountValue>,
    /// symbol -> display name
    pub names: HashMap<String, String>,
    pub as_of: Option<NaiveDate>,
    /// Symbols priced in US dollars.
    pub usd: HashSet<String>,
    pub usd_cash: Money,
    pub fx_date: Option<NaiveDate>,
    pub native_prices: HashMap<String, Decimal>,
    pub quote_dates: HashMap<String, Option<NaiveDate>>,
}

/// The user's open positions at the latest stored prices.
pub async fn valued(db: &sqlx::PgPool, user_id: i64) -> sqlx::Result<Valued> {
    let fx = Fx::load(db).await?;
    let txns: Vec<Txn> = load_txns_cad(db, user_id, &fx).await?.into_iter().map(|(_, t)| t).collect();
    let mut book = positions(&txns);
    let mut usd_cash = Money::ZERO;
    for (account,usd) in &book.usd_cash {
        let cad = Money::from_dollars(usd.dollars() * fx.latest());
        usd_cash += cad;
        *book.cash.entry(*account).or_default() += cad;
    }

    let symbols: Vec<String> = book.lots.iter().filter(|(_,lot)| !lot.units.is_zero()).map(|((_, s),_)| s.clone()).collect::<HashSet<_>>().into_iter().collect();
    let secs: Vec<SecurityRow> = sqlx::query_as(
        "SELECT s.symbol, s.name, s.currency, s.is_cash_equiv, p.close, p.date AS as_of FROM securities s \
         LEFT JOIN LATERAL (SELECT close, date FROM prices WHERE symbol = s.symbol ORDER BY date DESC LIMIT 1) p ON s.priced \
         WHERE s.symbol = ANY($1)",
    )
    .bind(&symbols)
    .fetch_all(db)
    .await?;

    let prices: HashMap<String, Decimal> = secs.iter().filter_map(|s| Some((s.symbol.clone(), s.close? * if s.currency == "USD" { fx.latest() } else { Decimal::ONE }))).collect();
    let cash_equiv: HashSet<String> = secs.iter().filter(|s| s.is_cash_equiv).map(|s| s.symbol.clone()).collect();
    let usd = secs.iter().filter(|s| s.currency == "USD").map(|s| s.symbol.clone()).collect();
    let native_prices = secs.iter().filter_map(|s| Some((s.symbol.clone(), s.close?.round_dp(4)))).collect();
    Ok(Valued { native_prices, usd, usd_cash, fx_date: fx.0.keys().next_back().copied(), quote_dates: secs.iter().map(|s| (s.symbol.clone(),s.as_of)).collect(), values: valuate(&book, &prices, &cash_equiv), as_of: secs.iter().filter_map(|s| s.as_of).min(), names: secs.into_iter().map(|s| (s.symbol, s.name)).collect() })
}

pub async fn holdings(State(st): State<AppState>, user: AuthUser) -> Api<Json<Value>> {
    let Valued { native_prices, values, names, as_of, usd, usd_cash, fx_date, quote_dates } = valued(&st.db, user.id).await?;
    let accounts: Vec<Account> = sqlx::query_as("SELECT id, name, kind FROM visible_accounts WHERE user_id = $1 ORDER BY id").bind(user.id).fetch_all(&st.db).await?;
    let sum = |f: fn(&stash_core::ledger::AccountValue) -> Money| values.iter().map(f).sum::<Money>();

    let by_account: Vec<Value> = accounts
        .iter()
        .map(|a| {
            let v = values.iter().find(|v| v.account == a.id);
            let positions: Vec<Value> = v
                .map(|v| v.positions.iter().map(|p| json!({ "symbol": p.symbol, "quote_date": quote_dates.get(&p.symbol).copied().flatten(), "name": names.get(&p.symbol).unwrap_or(&p.symbol), "units": p.units.normalize(), "price": p.price.round_dp(4), "native_price": native_prices.get(&p.symbol).map(|v| v.normalize().to_string()), "book_cents": p.book, "market_cents": p.market, "gain_cents": p.gain, "is_cash_equiv": p.is_cash_equiv, "currency": if usd.contains(&p.symbol) { "USD" } else { "CAD" } })).collect())
                .unwrap_or_default();
            json!({ "id": a.id, "name": a.name, "kind": a.kind, "total_cents": v.map(|v| v.total).unwrap_or_default(), "cash_cents": v.map(|v| v.cash).unwrap_or_default(), "invested_cents": v.map(|v| v.invested).unwrap_or_default(), "gain_cents": v.map(|v| v.gain).unwrap_or_default(), "positions": positions })
        })
        .collect();

    Ok(Json(json!({
        "total_cents": sum(|v| v.total),
        "invested_cents": sum(|v| v.invested),
        "book_cents": sum(|v| v.book),
        "gain_cents": sum(|v| v.gain),
        "cash_cents": sum(|v| v.cash),
        "prices_as_of": as_of, "usd_cash_cad_cents": usd_cash, "fx_as_of": fx_date,
        "accounts": by_account,
    })))
}


/// Restore a second ledger entry when equal manual and broker amounts were separate receipts.
pub async fn split_match(State(st): State<AppState>, user: AuthUser, Path(id): Path<i64>) -> Api<StatusCode> {
    let mut tx = st.db.begin().await?;
    let account: Option<i64> = sqlx::query_scalar("SELECT a.id FROM accounts a JOIN transactions t ON t.account_id=a.id WHERE t.id=$1 AND a.user_id=$2 AND t.user_id=$2 FOR UPDATE OF a")
        .bind(id).bind(user.id).fetch_optional(&mut *tx).await?;
    if account.is_none() { return Err(ApiError::not_found()); }
    let result = sqlx::query("INSERT INTO transactions(user_id,account_id,date,kind,amount_cents,currency,notes,room_treatment,source,fingerprint)
        SELECT user_id,account_id,date,kind,amount_cents,currency,matched_broker_notes,matched_broker_treatment,'questrade',fingerprint
        FROM transactions WHERE user_id=$1 AND id=$2 AND source='manual+questrade'")
        .bind(user.id).bind(id).execute(&mut *tx).await?;
    if result.rows_affected() == 0 { return Err(ApiError::invalid("This receipt is already separate.")); }
    sqlx::query("UPDATE transactions SET source='manual', fingerprint=NULL, matched_broker_notes=NULL, matched_broker_treatment=NULL,
        room_treatment=CASE WHEN treatment_confirmed THEN room_treatment ELSE COALESCE(matched_manual_treatment,room_treatment) END, matched_manual_treatment=NULL WHERE user_id=$1 AND id=$2")
        .bind(user.id).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
