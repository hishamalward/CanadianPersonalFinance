pub mod auth;
pub mod debt;
pub mod home;
pub mod insight;
pub mod ledger;
pub mod lookthrough;
pub mod market;
pub mod questrade;
pub mod room;
pub mod schedule;
pub mod spend;
pub mod tax;
pub mod xlsx;

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower_http::services::{ServeDir, ServeFile};

pub struct Config {
    /// Public origin of the app, used to build the Google redirect URI.
    pub app_url: String,
    /// (client id, client secret). None disables Google sign-in; the demo still works.
    pub google: Option<(String, String)>,
    /// Lowercased emails allowed to sign in. Empty means nobody but the demo.
    pub allowed_emails: Vec<String>,
    pub job_secret: Option<String>,
    pub static_dir: String,
    pub cookie_secure: bool,
    /// Encrypts stored brokerage tokens. None disables brokerage connections.
    pub token_key: Option<[u8; 32]>,
    // Outside services. Overridden in tests to point at a local stand-in.
    pub questrade_login_url: String,
    pub yahoo_url: String,
    pub yahoo_cookie_url: String,
    pub vanguard_url: String,
    /// Funds that follow a broad index, a public file listing everything in it, and the exchange suffix its tickers need.
    pub index_files: Vec<(&'static [&'static str], String, &'static str)>,
    pub valet_url: String,
}

impl Config {
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let app_url = var("APP_URL").unwrap_or_else(|| "http://localhost:5173".into());
        Config {
            cookie_secure: app_url.starts_with("https://"),
            app_url,
            google: var("GOOGLE_CLIENT_ID").zip(var("GOOGLE_CLIENT_SECRET")),
            allowed_emails: var("ALLOWED_EMAILS")
                .map(|v| v.split(',').map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).collect())
                .unwrap_or_default(),
            job_secret: var("JOB_SECRET"),
            static_dir: var("STATIC_DIR").unwrap_or_else(|| "frontend/dist".into()),
            token_key: var("TOKEN_KEY").and_then(|h| hex::decode(h.trim()).ok()).and_then(|b| b.try_into().ok()),
            questrade_login_url: "https://login.questrade.com".into(),
            yahoo_url: "https://query1.finance.yahoo.com".into(),
            yahoo_cookie_url: "https://fc.yahoo.com".into(),
            vanguard_url: "https://investor.vanguard.com".into(),
            index_files: lookthrough::index_files(),
            valet_url: "https://www.bankofcanada.ca/valet".into(),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub cfg: Arc<Config>,
    pub http: reqwest::Client,
}

/// An error the user can read. Database details never leave the server.
pub struct ApiError(pub StatusCode, pub String);
pub type Api<T> = Result<T, ApiError>;

impl ApiError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        ApiError(StatusCode::UNPROCESSABLE_ENTITY, msg.into())
    }
    pub fn not_found() -> Self {
        ApiError(StatusCode::NOT_FOUND, "Not found.".into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("database error: {e}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on our side.".into())
    }
}

pub async fn today(db: &sqlx::PgPool) -> sqlx::Result<chrono::NaiveDate> {
    sqlx::query_scalar("SELECT (now() AT TIME ZONE 'America/Toronto')::date").fetch_one(db).await
}

pub fn app(state: AppState) -> Router {
    let index = format!("{}/index.html", state.cfg.static_dir);
    let spa = ServeDir::new(&state.cfg.static_dir).fallback(ServeFile::new(index));
    Router::new()
        // Not /healthz: Cloud Run's front end reserves that path and answers 404 itself.
        .route("/health", get(|| async { "ok" }))
        .route("/auth/google", get(auth::google_start))
        .route("/auth/google/callback", get(auth::google_callback))
        .route("/auth/demo", post(auth::demo_login))
        .route("/auth/logout", post(auth::logout))
        .route("/api/me", get(auth::me).put(auth::update_me))
        .route("/api/accounts/manage", get(ledger::manage_accounts))
        .route("/api/accounts/{id}/profile", put(ledger::set_profile))
        .route("/api/room/history", put(room::set_history))
        .route("/api/accounts/{id}/kind", put(ledger::set_kind))
        .route("/api/accounts", get(ledger::list_accounts).post(ledger::create_account))
        .route("/api/transactions", get(ledger::list_transactions).post(ledger::create_transaction))
        .route("/api/transactions/{id}", delete(ledger::delete_transaction))
        .route("/api/transactions/{id}/split-match", post(ledger::split_match))
        .route("/api/transactions/{id}/room-treatment", put(room::set_treatment))
        .route("/api/transactions/{id}/employer", put(room::set_employer))
        .route("/api/holdings", get(ledger::holdings))
        .route("/api/insights", get(insight::insights))
        .route("/api/exposure", get(lookthrough::exposure))
        .route("/api/spend", get(spend::overview))
        .route("/api/spend/import-file", post(spend::import_file).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)))
        .route("/api/spend/import", post(spend::import))
        .route("/api/spend/txns", get(spend::search_txns).post(spend::create_txn))
        .route("/api/spend/txns.csv", get(spend::export_txns_csv))
        .route("/api/spend/txns.xlsx", get(spend::export_txns_xlsx))
        .route("/api/spend/txns/{id}", put(spend::relabel).delete(spend::delete_txn))
        .route("/api/spend/groups", post(spend::create_group))
        .route("/api/spend/groups/{id}", put(spend::update_group).delete(spend::delete_group))
        .route("/api/spend/categories", post(spend::create_category))
        .route("/api/spend/categories/{id}", put(spend::set_budget).delete(spend::delete_category))
        .route("/api/spend/categories/{id}/meta", put(spend::update_category_meta))
        .route("/api/spend/payroll", put(spend::put_payroll))
        .route("/api/spend/extra-income", post(spend::create_extra_income))
        .route("/api/spend/extra-income/{id}", delete(spend::delete_extra_income))
        .route("/api/spend/rules", post(spend::create_rule))
        .route("/api/spend/rules/{id}", delete(spend::delete_rule))
        .route("/api/spend/reclassify", post(spend::reclassify))
        .route("/api/debts/rates/{code}", get(market::debt_rate))
        .route("/api/debts", get(debt::book).put(debt::save))
        .route("/api/debts/{id}/forecast", get(debt::forecast))
        .route("/api/debts/{id}/activity", post(debt::post))
        .route("/api/debts/activity/{id}", delete(debt::undo))
        .route("/api/balances", get(home::balances).put(home::put_balance))
        .route("/api/balances/{id}", delete(home::delete_balance))
        .route("/api/goals", get(home::goals).put(home::put_goal))
        .route("/api/goals/{id}", delete(home::delete_goal))
        .route("/api/export", get(home::export))
        .route("/api/export.csv", get(home::export_csv))
        .route("/api/export.xlsx", get(home::export_xlsx))
        .route("/api/gains", get(tax::gains))
        .route("/api/gains.csv", get(tax::gains_csv))
        .route("/api/room", get(room::get))
        .route("/api/room/schedule", post(schedule::preview).put(schedule::save))
        .route("/api/room/try", post(room::try_plan))
        .route("/api/room/plans/{id}/revisions", get(room::revisions))
        .route("/api/room/plans/{id}/revisions/{revision}", get(room::revision))
        .route("/api/room/plans", post(room::create_plan))
        .route("/api/room/plans/{id}", put(room::put_plan).delete(room::delete_plan))
        .route("/api/room/settings", put(room::put_settings))
        .route("/api/room/overrides/{year}", put(room::put_override))
        .route("/api/questrade", get(questrade::status).delete(questrade::disconnect))
        .route("/api/questrade/connect", post(questrade::connect))
        .route("/api/questrade/sync", post(questrade::sync))
        .route("/api/questrade/import", post(questrade::import_file))
        .route("/internal/daily", post(daily))
        .fallback_service(spa)
        .with_state(state)
}

/// Daily job, called by an external scheduler because the host sleeps when idle.
/// shortcut: shared bearer secret, swap for Cloud Scheduler's signed OIDC token if this ever guards more than refreshes.
async fn daily(State(st): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    let secret = st.cfg.job_secret.as_deref().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let sent = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    // Compare hashes so the check does not leak the secret through timing.
    if sent.map(auth::hash) != Some(auth::hash(secret)) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let ise = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let pruned = sqlx::query("DELETE FROM sessions WHERE expires_at <= now()").execute(&st.db).await.map_err(ise)?.rows_affected();

    // Syncing daily also keeps each brokerage token alive: they lapse within days when unused.
    let users: Vec<(i64,)> = sqlx::query_as("SELECT user_id FROM questrade_connections").fetch_all(&st.db).await.map_err(ise)?;
    let (mut synced, mut failed) = (0, 0);
    for (user_id,) in users {
        match questrade::sync_user(&st, user_id).await {
            Ok(_) => synced += 1,
            Err(e) => {
                eprintln!("daily sync failed for user {user_id}: {e}");
                failed += 1;
            }
        }
    }
    let market = market::refresh(&st).await;
    let funds = lookthrough::refresh(&st).await;
    let report = json!({ "sessions_pruned": pruned, "brokerages_synced": synced, "brokerages_failed": failed, "market": market, "funds": funds });
    println!("daily: {report}"); // counts only, no personal data; this is how a failed price fetch gets noticed
    Ok(Json(report))
}
