mod common;

use axum::http::{Method, StatusCode};
use calamine::Reader;
use common::{call, test_app, user};
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = "../../migrations")]
async fn balances_and_export_stay_with_their_owner(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;

    for body in [json!({"name": "Chequing", "kind": "ASSET", "amount": "1200"}), json!({"name": "Car loan", "kind": "DEBT", "amount": "8000"}), json!({"name": "Chequing", "kind": "ASSET", "amount": "1500.50"})] {
        let (status, r) = call(&app, Method::PUT, "/api/balances", &ada, Some(body)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{r}");
    }
    let (status, _) = call(&app, Method::PUT, "/api/balances", &ada, Some(json!({"name": "Loan", "kind": "DEBT", "amount": "-5"}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, list) = call(&app, Method::GET, "/api/balances", &ada, None).await;
    assert_eq!(list.as_array().unwrap().len(), 2, "saving the same name again updates it");
    assert_eq!((list[0]["name"].as_str(), list[0]["amount_cents"].as_i64()), (Some("Chequing"), Some(150_050)));

    let id = list[1]["id"].as_i64().unwrap();
    let (status, _) = call(&app, Method::DELETE, &format!("/api/balances/{id}"), &bob, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, acct) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": "2025-01-02", "kind": "DEPOSIT", "amount": "100"}))).await;
    call(&app, Method::POST, "/api/spend/txns", &ada, Some(json!({"date": "2025-01-03", "description": "Coffee", "amount": "4"}))).await;

    // A goal counts chosen accounts and balances, and paces itself on the last six months of deposits.
    let today = stash_server::today(&db).await.unwrap();
    call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": today.to_string(), "kind": "DEPOSIT", "amount": "600"}))).await;
    let goal = json!({"name": "Trip", "target": "5000", "account_ids": [acct["id"]], "balance_ids": [list[0]["id"]]});
    let (status, _) = call(&app, Method::PUT, "/api/goals", &bob, Some(goal.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a goal cannot count someone else's account");
    let (status, _) = call(&app, Method::PUT, "/api/goals", &ada, Some(json!({"name": "Trip", "target": "0", "account_ids": [acct["id"]]}))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    for _ in 0..2 {
        let (status, r) = call(&app, Method::PUT, "/api/goals", &ada, Some(goal.clone())).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{r}");
    }
    let (_, goals) = call(&app, Method::GET, "/api/goals", &ada, None).await;
    assert_eq!(goals.as_array().unwrap().len(), 1, "saving the same name again updates it");
    // 100 + 600 in the account and 1,500.50 in chequing; 600 over six months is 100 a month; 2,799.50 short takes 28 months.
    assert_eq!((goals[0]["saved_cents"].as_i64(), goals[0]["monthly_cents"].as_i64()), (Some(220_050), Some(10_000)));
    assert_eq!(goals[0]["reach"].as_str().unwrap(), (today + chrono::Months::new(28)).format("%Y-%m").to_string());
    let (status, _) = call(&app, Method::DELETE, &format!("/api/goals/{}", goals[0]["id"]), &bob, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, none) = call(&app, Method::GET, "/api/goals", &bob, None).await;
    assert_eq!(none, json!([]));

    let (status, e) = call(&app, Method::GET, "/api/export", &ada, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((e["accounts"][0]["name"].as_str(), e["transactions"][0]["amount_cents"].as_i64(), e["spending"][0]["description"].as_str(), e["balances"].as_array().unwrap().len()), (Some("TFSA"), Some(10_000), Some("Coffee"), 2));
    assert_eq!(e["goals"][0]["name"], "Trip");
    assert!(e["balances"][0]["id"].is_number());
    assert!(e["room_plans"].is_array() && e["room_plan_revisions"].is_array());
    assert!(e["balance_history"][0]["net_cents"].is_number());
    assert_eq!(e["transactions"][0]["room_treatment"], "cash");
    assert!(e.get("questrade_connections").is_none() && e.get("sessions").is_none());
    assert_eq!(e["categories"].as_array().unwrap().len(), 18);
    let (_, e) = call(&app, Method::GET, "/api/export", &bob, None).await;
    assert_eq!((e["transactions"].as_array().unwrap().len(), e["balances"].as_array().unwrap().len(), e["spending"].as_array().unwrap().len()), (0, 0, 0));
}

/// The sample data must add up to something sensible, since it is the first thing a visitor sees.
#[sqlx::test(migrations = "../../migrations")]
async fn demo_account_is_fully_populated_and_consistent(db: PgPool) {
    let app = test_app(db.clone());
    let res = tower::ServiceExt::oneshot(app.clone(), common::req(Method::POST, "/auth/demo", None, None)).await.unwrap();
    let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();

    let (_, h) = call(&app, Method::GET, "/api/holdings", &cookie, None).await;
    for a in h["accounts"].as_array().unwrap() {
        assert!(a["cash_cents"].as_i64().unwrap() >= 0, "no demo account is overdrawn: {a}");
    }
    let (_, room) = call(&app, Method::GET, "/api/room?year=2026", &cookie, None).await;
    assert_eq!(room["summary"]["penalty"]["total_monthly"], 0, "{}", room["summary"]);
    assert!(room["claim"]["refund"].as_i64().unwrap() > 0, "{}", room["claim"]);
    let (_, spend) = call(&app, Method::GET, "/api/spend", &cookie, None).await;
    assert_eq!((spend["month"].as_str(), spend["income_cents"].as_i64(), spend["unlabelled"].as_i64()), (Some("2026-10"), Some(490_000), Some(1)));
    assert!(spend["spending_cents"].as_i64().unwrap() > 250_000);
    let (_, gains) = call(&app, Method::GET, "/api/gains", &cookie, None).await;
    assert_eq!(gains["sales"].as_array().unwrap().len(), 1);
    let (_, balances) = call(&app, Method::GET, "/api/balances", &cookie, None).await;
    assert_eq!(balances.as_array().unwrap().len(), 8);
    let (_, goals) = call(&app, Method::GET, "/api/goals", &cookie, None).await;
    assert!(goals[0]["saved_cents"].as_i64().unwrap() > 0 && goals[0]["saved_cents"].as_i64() < goals[0]["target_cents"].as_i64(), "the sample goal is under way, not finished: {goals}");
    let bills: Vec<&str> = spend["recurring"]["items"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect();
    assert!(bills.contains(&"RENT PAYMENT") && bills.contains(&"NETFLIX.COM") && !bills.contains(&"METRO #212") && !bills.contains(&"TRANSFER TO INVESTMENTS"), "{bills:?}");
    let (status, _) = call(&app, Method::PUT, "/api/balances", &cookie, Some(json!({"name": "x", "kind": "ASSET", "amount": "1"}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (_, book) = call(&app, Method::GET, "/api/debts", &cookie, None).await;
    assert_eq!(book["activity"].as_array().unwrap().len(), 18);
    let loans: Vec<_> = book["accounts"].as_array().unwrap().iter().filter(|a| a["terms"].is_object()).collect();
    assert_eq!(loans.len(), 3);
    assert_eq!(loans.iter().map(|a| a["amount_cents"].as_i64().unwrap()).sum::<i64>(), 32_030_000);
    assert!(book["activity"].as_array().unwrap().iter().any(|e| e["draw"] == 75000));
    assert_eq!(call(&app, Method::PUT, "/api/debts", &cookie, Some(json!({}))).await.0, StatusCode::FORBIDDEN);

    // Demo user can export both CSV and Excel (.xlsx) read-only.
    let res = tower::ServiceExt::oneshot(app.clone(), common::req(Method::GET, "/api/export.csv", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let csv_bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    let csv_text = std::str::from_utf8(&csv_bytes).unwrap();
    assert!(csv_text.contains("Spending") && csv_text.contains("Investment") && csv_text.contains("Balance"));

    let res = tower::ServiceExt::oneshot(app.clone(), common::req(Method::GET, "/api/export.xlsx", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let xlsx_bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    let wb = calamine::Xlsx::new(std::io::Cursor::new(xlsx_bytes)).unwrap();
    assert_eq!(calamine::Reader::sheet_names(&wb), &["Spending", "Budgets", "Investments", "Net Worth"]);

    let res = tower::ServiceExt::oneshot(app.clone(), common::req(Method::GET, "/api/spend/txns.xlsx?all_dates=true", Some(&cookie), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let spend_xlsx = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    let wb = calamine::Xlsx::new(std::io::Cursor::new(spend_xlsx)).unwrap();
    assert_eq!(calamine::Reader::sheet_names(&wb), &["Transactions", "Budgets"]);
}
