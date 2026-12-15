mod common;

use axum::http::Method;
use chrono::Duration;
use common::{call, test_app, user};
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = "../../migrations")]
async fn insights_report_returns_benchmark_and_dividends(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;
    let today = stash_server::today(&db).await.unwrap();
    let day = |ago: i64| (today - Duration::days(ago)).to_string();

    let (_, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    for body in [
        json!({"account_id": acct["id"], "date": day(100), "kind": "DEPOSIT", "amount": "1000"}),
        json!({"account_id": acct["id"], "date": day(100), "kind": "BUY", "symbol": "VFV.TO", "units": "10", "amount": "1000"}),
        json!({"account_id": acct["id"], "date": day(30), "kind": "DIVIDEND", "symbol": "VFV.TO", "amount": "20"}),
    ] {
        call(&app, Method::POST, "/api/transactions", &ada, Some(body)).await;
    }
    // The holding rises 10%; the benchmark doubles.
    sqlx::query("INSERT INTO prices (symbol, date, close) VALUES ('VFV.TO', $1::date, 100), ('VFV.TO', $2::date, 110)").bind(day(100)).bind(day(50)).execute(&db).await.unwrap();
    sqlx::query("INSERT INTO benchmark_prices (symbol, date, close) VALUES ('QQC.TO', $1::date, 20), ('QQC.TO', $2::date, 30), ('XIC.TO', $1::date, 20), ('XIC.TO', $2::date, 40)").bind(day(100)).bind(day(50)).execute(&db).await.unwrap();

    let (_, r) = call(&app, Method::GET, "/api/insights", &ada, None).await;
    assert_eq!((r["value_cents"].as_i64(), r["deposited_cents"].as_i64(), r["gain_cents"].as_i64()), (Some(112_000), Some(100_000), Some(12_000)));
    assert!((r["returns"]["all"].as_f64().unwrap() - 0.12).abs() < 1e-9, "10% price gain plus the dividend: {}", r["returns"]);
    assert!(r["returns"]["yearly"].is_null(), "under a year is not annualized");
    assert!(r["returns"]["money_weighted"].as_f64().unwrap() > 0.12);
    assert_eq!(r["benchmarks"], json!([{"label": "Nasdaq-100 (QQC)", "value_cents": 150_000}, {"label": "Canadian stocks (XIC)", "value_cents": 200_000}]));
    let account = &r["accounts"][0];
    assert_eq!(account["name"], "TFSA");
    assert_eq!(account["gain_cents"], 12_000);
    assert_eq!(account["return"], r["returns"]["all"]);
    assert_eq!(r["points"].as_array().unwrap().last().unwrap()["benchmarks"], json!([150_000, 200_000]));
    assert!(r["accounts"][0]["points"].as_array().unwrap().len() > 1 && r["accounts"][0]["points"][0]["deposited"].is_i64(), "each account has its own weekly history");
    let points = r["points"].as_array().unwrap();
    assert_eq!(points.last().unwrap()["value"], 112_000);
    assert_eq!(points.len(), 15, "101 days sampled weekly");
    assert_eq!(points[14]["fund_returns"], json!([0.5,1.0]));
    for (period,count) in [("1D",2),("1W",8)] {
        let (_,window) = call(&app,Method::GET,&format!("/api/insights?period={period}"),&ada,None).await;
        assert_eq!(window["points"].as_array().unwrap().len(),count);
    }
    let custom = |from:i64,to:i64| format!("/api/insights?period=Custom&start={}&end={}",day(from),day(to));
    let (_,range) = call(&app,Method::GET,&custom(50,50),&ada,None).await;
    assert_eq!(range["opening_cents"],100_000);
    assert_eq!(range["gain_cents"],10_000);
    assert_eq!(range["points"][1]["date"],day(50));
    assert_eq!(range["points"][1]["benchmarks"],json!([150_000,200_000]));
    for url in [custom(1,2),custom(2,-1)] {
        assert!(call(&app,Method::GET,&url,&ada,None).await.0.is_client_error());
    }
    let (_,quarter) = call(&app,Method::GET,"/api/insights?period=3M",&ada,None).await;
    assert_eq!(r["opening_cents"], 0);
    assert_eq!(quarter["opening_cents"], 100_000);
    assert_eq!(quarter["points"][0]["benchmarks"], json!([100_000,100_000]));
    let (_,foreign) = call(&app,Method::GET,&format!("/api/insights?account={}",acct["id"]),&bob,None).await;
    assert_eq!(foreign["accounts"],json!([]));

    let d = &r["dividends"];
    assert_eq!((d["last_12_months_cents"].as_i64(), d["next_12_months_cents"].as_i64()), (Some(2_000), Some(2_000)));
    assert_eq!(d["by_holding"], json!([{"symbol": "VFV.TO", "cents": 2_000}]));
    assert_eq!(d["by_month"].as_array().unwrap().len(), 24);

    assert_eq!(d["total_cents"], 2_000);
    let forecast = d["forecast"].as_array().unwrap();
    assert_eq!((forecast.len(), forecast.iter().map(|m| m["cents"].as_i64().unwrap()).sum::<i64>()), (12, 2_000), "the dividend is expected again in the same month next year");
    assert_eq!(forecast.iter().position(|m| m["cents"] == 2_000), Some(10), "paid 30 days ago, so due in 11 months");

    // A hand-entered balance joins net worth, from the day it was recorded.
    call(&app, Method::PUT, "/api/balances", &ada, Some(json!({"name": "Chequing", "kind": "ASSET", "amount": "500"}))).await;
    let (_, r) = call(&app, Method::GET, "/api/insights", &ada, None).await;
    let points = r["points"].as_array().unwrap();
    assert_eq!((r["net_worth_cents"].as_i64(), points[0]["net_worth"].as_i64(), points[14]["net_worth"].as_i64()), (Some(162_000), Some(100_000), Some(162_000)));
    assert!(r["net_worth_year_change_cents"].is_null(), "the portfolio is younger than a year");
    assert_eq!(r["review"]["month"].as_str().map(str::len), Some(7));

    let (_, r) = call(&app, Method::GET, "/api/insights", &bob, None).await;
    assert_eq!((r["value_cents"].as_i64(), r["points"].as_array().unwrap().len()), (Some(0), 0));
}
