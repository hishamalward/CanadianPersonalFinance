#![allow(dead_code)]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use serde_json::Value;
use sqlx::PgPool;
use stash_server::{app, auth, AppState, Config};
use tower::ServiceExt;

pub fn config() -> Config {
    Config {
        app_url: "http://localhost".into(),
        google: None,
        allowed_emails: ["ada@example.com", "bob@example.com", "a@example.com", "calendar-fixture@example.com"].map(String::from).to_vec(),
        job_secret: Some("s3cret".into()),
        static_dir: "does-not-exist".into(),
        cookie_secure: false,
        token_key: Some([9u8; 32]),
        // Unroutable by default so a test can never reach a real service by accident.
        questrade_login_url: "http://127.0.0.1:1".into(),
        yahoo_url: "http://127.0.0.1:1".into(),
        yahoo_cookie_url: "http://127.0.0.1:1".into(),
        vanguard_url: "http://127.0.0.1:1".into(),
        index_files: vec![],
        valet_url: "http://127.0.0.1:1".into(),
    }
}

pub fn app_with(db: PgPool, cfg: Config) -> Router {
    app(AppState { db, cfg: Arc::new(cfg), http: reqwest::Client::new() })
}

pub fn test_app(db: PgPool) -> Router {
    app_with(db, config())
}

pub fn req(method: Method, uri: &str, cookie: Option<&str>, json: Option<&str>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if json.is_some() {
        b = b.header(header::CONTENT_TYPE, "application/json");
    }
    b.body(Body::from(json.unwrap_or("").to_owned())).unwrap()
}

pub async fn body_json(res: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Sends a request and returns (status, parsed body).
pub async fn call(app: &Router, method: Method, uri: &str, cookie: &str, json: Option<Value>) -> (StatusCode, Value) {
    let body = json.map(|v| v.to_string());
    let res = app.clone().oneshot(req(method, uri, Some(cookie), body.as_deref())).await.unwrap();
    let status = res.status();
    (status, body_json(res).await)
}

/// Creates a real (non-demo) user and returns (id, session cookie).
pub async fn user(db: &PgPool, tag: &str) -> (i64, String) {
    let (id,): (i64,) = sqlx::query_as("INSERT INTO users (google_sub, email, display_name) VALUES ($1, $2, $1) RETURNING id")
        .bind(tag)
        .bind(format!("{tag}@example.com"))
        .fetch_one(db)
        .await
        .unwrap();
    (id, format!("ms_session={}", auth::new_session(db, id, 1).await.unwrap()))
}
