mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use common::{app_with, body_json, config, req, test_app};
use sqlx::PgPool;
use stash_server::{auth, Config};
use tower::ServiceExt;

fn app_with_static(db: PgPool, static_dir: &str) -> Router {
    app_with(db, Config { static_dir: static_dir.into(), ..config() })
}

#[sqlx::test(migrations = "../../migrations")]
async fn anonymous_requests_are_rejected(db: PgPool) {
    let res = test_app(db).oneshot(req(Method::GET, "/api/me", None, None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn demo_can_read_but_never_write(db: PgPool) {
    let app = test_app(db);
    let res = app.clone().oneshot(req(Method::POST, "/auth/demo", None, None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let set = res.headers()[header::SET_COOKIE].to_str().unwrap().to_owned();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax"));
    let cookie = set.split(';').next().unwrap().to_owned();

    let res = app.clone().oneshot(req(Method::GET, "/api/me", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["is_demo"], true);

    let res = app.oneshot(req(Method::PUT, "/api/me", Some(&cookie), Some(r#"{"display_name":"Hacked"}"#))).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../migrations")]
async fn real_user_can_write_and_sign_out(db: PgPool) {
    let (id,): (i64,) = sqlx::query_as("INSERT INTO users (google_sub, email, display_name) VALUES ('g1', 'a@example.com', 'A') RETURNING id")
        .fetch_one(&db)
        .await
        .unwrap();
    let cookie = format!("ms_session={}", auth::new_session(&db, id, 1).await.unwrap());
    let app = test_app(db);

    let res = app.clone().oneshot(req(Method::PUT, "/api/me", Some(&cookie), Some(r#"{"display_name":"Ada"}"#))).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = app.clone().oneshot(req(Method::GET, "/api/me", Some(&cookie), None)).await.unwrap();
    assert_eq!(body_json(res).await["display_name"], "Ada");

    let res = app.clone().oneshot(req(Method::POST, "/auth/logout", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = app.oneshot(req(Method::GET, "/api/me", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn expired_sessions_stop_working_and_the_daily_job_prunes_them(db: PgPool) {
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE is_demo").fetch_one(&db).await.unwrap();
    let cookie = format!("ms_session={}", auth::new_session(&db, id, -1).await.unwrap());
    let app = test_app(db);

    let res = app.clone().oneshot(req(Method::GET, "/api/me", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = app.clone().oneshot(req(Method::POST, "/internal/daily", None, None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let job = Request::builder().method(Method::POST).uri("/internal/daily").header(header::AUTHORIZATION, "Bearer s3cret").body(Body::empty()).unwrap();
    let res = app.oneshot(job).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["sessions_pruned"], 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn web_app_is_served_at_root_and_on_deep_links(db: PgPool) {
    let dir = std::env::temp_dir().join(format!("maple-stash-spa-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<title>Maple Stash</title>").unwrap();
    let app = app_with_static(db, dir.to_str().unwrap());
    for path in ["/", "/room"] {
        let res = app.clone().oneshot(req(Method::GET, path, None, None)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let body = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        assert_eq!(&body[..], b"<title>Maple Stash</title>", "{path}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn google_sign_in_is_off_without_credentials(db: PgPool) {
    let res = test_app(db).oneshot(req(Method::GET, "/auth/google", None, None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrations = "../../migrations")]
async fn withdrawn_invitation_denies_an_existing_session(db: PgPool) {
    let (_,cookie)=common::user(&db,"ada").await;
    let res=test_app(db.clone()).oneshot(req(Method::GET,"/api/me",Some(&cookie),None)).await.unwrap();
    assert_eq!(res.status(),StatusCode::OK);
    let app=app_with(db,Config {allowed_emails:vec![],..config()});
    let res=app.oneshot(req(Method::GET,"/api/export",Some(&cookie),None)).await.unwrap();
    assert_eq!(res.status(),StatusCode::UNAUTHORIZED);
}
