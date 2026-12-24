//! Sign-in. Google proves who you are; we store no passwords.
//! The demo user gets a session without credentials and can never write.

use axum::extract::{FromRequestParts, Query, State};
use axum::http::{request::Parts, Method, StatusCode};
use axum::response::Redirect;
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{AppState, Config};

const SESSION_COOKIE: &str = "ms_session";
const STATE_COOKIE: &str = "ms_oauth_state";
const USER_SESSION_HOURS: i32 = 24 * 30;
const DEMO_SESSION_HOURS: i32 = 24;

type Fail = StatusCode;
const ISE: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn random_token() -> String {
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn is_allowed(allowed: &[String], email: &str) -> bool {
    allowed.contains(&email.trim().to_lowercase())
}

/// Creates a session row and returns the raw token for the cookie.
pub async fn new_session(db: &PgPool, user_id: i64, hours: i32) -> sqlx::Result<String> {
    let token = random_token();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES ($1, $2, now() + make_interval(hours => $3))")
        .bind(hash(&token))
        .bind(user_id)
        .bind(hours)
        .execute(db)
        .await?;
    Ok(token)
}

fn cookie(cfg: &Config, name: &'static str, value: String, hours: i64) -> Cookie<'static> {
    Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax) // Lax blocks cross-site POSTs, which is our CSRF defence
        .secure(cfg.cookie_secure)
        .max_age(time::Duration::hours(hours))
        .build()
}

#[derive(Serialize, sqlx::FromRow)]
pub struct AuthUser {
    pub id: i64,
    pub email: String,
    pub display_name: String,
    pub is_demo: bool,
}

/// Every protected handler takes `AuthUser`. This is the single place that
/// enforces "signed in" and "the demo account is read-only".
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, StatusCode> {
        let jar = CookieJar::from_headers(&parts.headers);
        let token = jar.get(SESSION_COOKIE).ok_or(StatusCode::UNAUTHORIZED)?.value().to_owned();
        let user: AuthUser = sqlx::query_as(
            "SELECT u.id, u.email, u.display_name, u.is_demo FROM sessions s \
             JOIN users u ON u.id = s.user_id WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(hash(&token))
        .fetch_optional(&st.db)
        .await
        .map_err(|_| ISE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
        if !user.is_demo && !is_allowed(&st.cfg.allowed_emails, &user.email) { return Err(StatusCode::UNAUTHORIZED); }
        if user.is_demo && !matches!(parts.method, Method::GET | Method::HEAD) {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(user)
    }
}

pub async fn me(user: AuthUser) -> Json<AuthUser> {
    Json(user)
}

#[derive(Deserialize)]
pub struct UpdateMe {
    display_name: String,
}

pub async fn update_me(State(st): State<AppState>, user: AuthUser, Json(body): Json<UpdateMe>) -> Result<StatusCode, Fail> {
    let name = body.display_name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    sqlx::query("UPDATE users SET display_name = $1 WHERE id = $2")
        .bind(name)
        .bind(user.id)
        .execute(&st.db)
        .await
        .map_err(|_| ISE)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn demo_login(State(st): State<AppState>, jar: CookieJar) -> Result<(CookieJar, StatusCode), Fail> {
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE is_demo").fetch_one(&st.db).await.map_err(|_| ISE)?;
    crate::debt::refresh_demo(&st.db, id).await.map_err(|_| ISE)?;
    let token = new_session(&st.db, id, DEMO_SESSION_HOURS).await.map_err(|_| ISE)?;
    Ok((jar.add(cookie(&st.cfg, SESSION_COOKIE, token, DEMO_SESSION_HOURS as i64)), StatusCode::NO_CONTENT))
}

pub async fn logout(State(st): State<AppState>, jar: CookieJar) -> Result<(CookieJar, StatusCode), Fail> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(hash(c.value())).execute(&st.db).await.map_err(|_| ISE)?;
    }
    Ok((jar.remove(Cookie::build(SESSION_COOKIE).path("/")), StatusCode::NO_CONTENT))
}

fn redirect_uri(cfg: &Config) -> String {
    format!("{}/auth/google/callback", cfg.app_url.trim_end_matches('/'))
}

pub async fn google_start(State(st): State<AppState>, jar: CookieJar) -> Result<(CookieJar, Redirect), Fail> {
    let (client_id, _) = st.cfg.google.as_ref().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let state = random_token();
    let url = reqwest::Url::parse_with_params(
        "https://accounts.google.com/o/oauth2/v2/auth",
        &[
            ("client_id", client_id.as_str()),
            ("redirect_uri", &redirect_uri(&st.cfg)),
            ("response_type", "code"),
            ("scope", "openid email profile"),
            ("state", &state),
        ],
    )
    .map_err(|_| ISE)?;
    Ok((jar.add(cookie(&st.cfg, STATE_COOKIE, state, 1)), Redirect::to(url.as_str())))
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
struct GoogleUser {
    sub: String,
    email: String,
    #[serde(default)]
    email_verified: bool,
    name: Option<String>,
}

/// Every failure lands back on the sign-in page with a reason, never a raw error.
pub async fn google_callback(State(st): State<AppState>, jar: CookieJar, Query(q): Query<Callback>) -> (CookieJar, Redirect) {
    let jar_out = jar.clone().remove(Cookie::build(STATE_COOKIE).path("/"));
    match google_sign_in(&st, &jar, q).await {
        Ok(token) => (jar_out.add(cookie(&st.cfg, SESSION_COOKIE, token, USER_SESSION_HOURS as i64)), Redirect::to("/")),
        Err(reason) => (jar_out, Redirect::to(&format!("/?error={reason}"))),
    }
}

async fn google_sign_in(st: &AppState, jar: &CookieJar, q: Callback) -> Result<String, &'static str> {
    let (client_id, client_secret) = st.cfg.google.as_ref().ok_or("google_off")?;
    let (code, state) = q.code.zip(q.state).ok_or("cancelled")?;
    // The state must match the one we set in this browser, or someone else started this flow.
    if jar.get(STATE_COOKIE).map(|c| c.value()) != Some(state.as_str()) {
        return Err("state");
    }
    let tokens: TokenResponse = st
        .http
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code.as_str()),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", &redirect_uri(&st.cfg)),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "google")?
        .json()
        .await
        .map_err(|_| "google")?;
    // Identity comes straight from Google over TLS using the token we were just issued.
    let g: GoogleUser = st
        .http
        .get("https://openidconnect.googleapis.com/v1/userinfo")
        .bearer_auth(&tokens.access_token)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "google")?
        .json()
        .await
        .map_err(|_| "google")?;
    if !g.email_verified || !is_allowed(&st.cfg.allowed_emails, &g.email) {
        return Err("not_allowed");
    }
    let name = g.name.unwrap_or_else(|| g.email.clone());
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO users (google_sub, email, display_name) VALUES ($1, $2, $3) \
         ON CONFLICT (google_sub) DO UPDATE SET email = EXCLUDED.email RETURNING id",
    )
    .bind(&g.sub)
    .bind(g.email.to_lowercase())
    .bind(name)
    .fetch_one(&st.db)
    .await
    .map_err(|_| "server")?;
    new_session(&st.db, id, USER_SESSION_HOURS).await.map_err(|_| "server")
}

#[cfg(test)]
mod tests {
    use super::is_allowed;

    #[test]
    fn allowlist_is_case_insensitive_and_closed_by_default() {
        let list = vec!["me@example.com".to_string()];
        assert!(is_allowed(&list, " Me@Example.com "));
        assert!(!is_allowed(&list, "other@example.com"));
        assert!(!is_allowed(&[], "me@example.com"));
    }
}
