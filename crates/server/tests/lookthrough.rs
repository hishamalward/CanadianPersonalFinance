mod common;

use axum::extract::{Path, Query};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use common::{app_with, call, config, user};
use serde_json::{json, Value};
use sqlx::PgPool;
use stash_server::Config;

/// A stand-in for Yahoo: a fund of funds whose Canadian part is listed without its exchange suffix.
async fn summary(Path(symbol): Path<String>, Query(q): Query<Value>, headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
    if q["crumb"] != "crumb1" || headers.get(header::COOKIE).and_then(|c| c.to_str().ok()) != Some("A3=abc") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let fund = |name: &str, holdings: Value, sectors: Value| json!({"quoteType": {"quoteType": "ETF", "longName": name}, "topHoldings": {"holdings": holdings, "sectorWeightings": sectors}});
    let stock = |name: &str, sector: &str, country: &str| json!({"quoteType": {"quoteType": "EQUITY", "longName": name}, "assetProfile": {"sector": sector, "country": country}});
    let hold = |s: &str, w: f64| json!({"symbol": s, "holdingName": format!("{s} name"), "holdingPercent": {"raw": w}});
    let result = match symbol.as_str() {
        "XEQT.TO" => fund("All Equity", json!([hold("ITOT", 0.6), hold("XIC", 0.4)]), json!([])),
        "ITOT" => fund("US Total Market", json!([hold("AAPL", 0.5)]), json!([{"technology": {"raw": 1.0}}])),
        "XIC.TO" => fund("Canada Composite", json!([hold("RY.TO", 0.25)]), json!([{"financial_services": {"raw": 1.0}}])),
        "VCN.TO" => fund("Canada All Cap", json!([hold("RY.TO", 0.07)]), json!([])),
        "AAPL" => stock("Apple Inc.", "Technology", "United States"),
        "RY.TO" => stock("Royal Bank of Canada", "Financial Services", "Canada"),
        _ => return Err(StatusCode::NOT_FOUND),
    };
    Ok(Json(json!({"quoteSummary": {"result": [result]}})))
}

async fn fake_yahoo() -> Config {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/cookie", get(|| async { ([(header::SET_COOKIE, "A3=abc; Path=/; HttpOnly")], "") }))
        .route("/index.csv", get(|| async { "Fund Holdings as of,\"Nov 10, 2026\"\n\nTicker,Name,Sector,Asset Class,Market Value,Weight (%)\n\"RY\",\"ROYAL BANK OF CANADA\",\"Financials\",\"Equity\",\"1,000.00\",\"50.00\"\n\"T\",\"TELUS CORP\",\"Communication\",\"Equity\",\"1\",\"30.00\"\n\"BBD.B\",\"BOMBARDIER CLASS B\",\"Industrials\",\"Equity\",\"1\",\"19.50\"\n\"CAD\",\"CAD CASH\",\"Cash and/or Derivatives\",\"Cash\",\"1\",\"0.50\"\n" }))
        .route("/v1/test/getcrumb", get(|| async { "crumb1" }))
        .route("/v10/finance/quoteSummary/{symbol}", get(summary))
        .route("/v8/finance/chart/{symbol}", get(|| async { Json(json!({"chart":{"result":[{"meta":{"currency":"CAD","gmtoffset":0},"timestamp":[1704205800],"indicators":{"quote":[{"close":[10.0]}],"adjclose":[{"adjclose":[10.0]}]}}]}})) }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Config { index_files: vec![(&["VCN.TO"], format!("{base}/index.csv"), ".TO")], yahoo_url: base.clone(), yahoo_cookie_url: format!("{base}/cookie"), ..config() }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_daily_job_resolves_funds_to_companies(db: PgPool) {
    let app = app_with(db.clone(), fake_yahoo().await);
    let (_, ada) = user(&db, "ada").await;
    let (_, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": "2024-01-02", "kind": "BUY", "symbol": "XEQT.TO", "units": "100", "amount": "900"}))).await;

    let (_, e) = call(&app, Method::GET, "/api/exposure", &ada, None).await;
    assert_eq!((e["pending"].as_i64(), e["stocks"][0]["symbol"].as_str()), (Some(1), Some("XEQT.TO")), "before the job runs the fund stands for itself");

    let daily = || axum::http::Request::builder().method(Method::POST).uri("/internal/daily").header("authorization", "Bearer s3cret").body(axum::body::Body::empty()).unwrap();
    let report = common::body_json(tower::ServiceExt::oneshot(app.clone(), daily()).await.unwrap()).await;
    // The demo's sample holdings are looked up too, and are unknown to this stand-in.
    assert_eq!(report["funds"]["failed"], 0, "{report}");
    let again = common::body_json(tower::ServiceExt::oneshot(app.clone(), daily()).await.unwrap()).await;
    assert_eq!(again["funds"]["fetched"], 0, "fresh profiles are not fetched again");

    let (_, e) = call(&app, Method::GET, "/api/exposure", &ada, None).await;
    assert_eq!((e["total_cents"].as_i64(), e["pending"].as_i64(), e["companies"].as_i64()), (Some(100_000), Some(0), Some(2)), "100 units at the fetched close of 10");
    let stock = |symbol: &str, rest: bool| e["stocks"].as_array().unwrap().iter().find(|s| s["symbol"] == symbol && s["rest"] == rest).map(|s| s["cents"].as_i64().unwrap());
    assert_eq!(stock("AAPL", false), Some(30_000));
    assert_eq!(stock("RY.TO", false), Some(10_000));
    assert_eq!(stock("XIC", true), Some(30_000), "found under its Toronto listing; the unlisted 75% stays visible");
    assert_eq!(e["stocks"][0]["via"], json!([{"symbol": "XEQT.TO", "cents": 30_000}]));
    assert_eq!(e["held"]["XEQT.TO"],100_000);
    assert_eq!(e["sector_sources"]["Technology"]["XEQT.TO"],60_000);
    assert_eq!(e["country_sources"]["United States"]["XEQT.TO"],60_000);
    assert_eq!(e["sectors"], json!([{"name": "Technology", "cents": 60_000, "share": 0.6}, {"name": "Financials", "cents": 40_000, "share": 0.4}]));
    assert_eq!(e["countries"][0], json!({"name": "United States", "cents": 60_000, "share": 0.6}));
    assert!((e["seen_share"].as_f64().unwrap() - 0.4).abs() < 1e-9);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_index_fund_is_read_from_the_full_published_list(db: PgPool) {
    let app = app_with(db.clone(), fake_yahoo().await);
    let (_, ada) = user(&db, "ada").await;
    let (_, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": "2024-01-02", "kind": "BUY", "symbol": "VCN.TO", "units": "100", "amount": "900"}))).await;
    let daily = axum::http::Request::builder().method(Method::POST).uri("/internal/daily").header("authorization", "Bearer s3cret").body(axum::body::Body::empty()).unwrap();
    tower::ServiceExt::oneshot(app.clone(), daily).await.unwrap();

    // Yahoo lists one holding at 7%; the published file lists everything. Toronto tickers get their suffix, cash is left out.
    let (_, e) = call(&app, Method::GET, "/api/exposure", &ada, None).await;
    let stock = |symbol: &str, rest: bool| e["stocks"].as_array().unwrap().iter().find(|s| s["symbol"] == symbol && s["rest"] == rest).map(|s| s["cents"].as_i64().unwrap());
    assert_eq!((stock("RY.TO", false), stock("T.TO", false), stock("BBD-B.TO", false), stock("VCN.TO", true)), (Some(50_000), Some(30_000), Some(19_500), Some(500)), "{e}");
}
