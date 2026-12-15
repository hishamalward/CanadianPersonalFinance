mod common;

use axum::http::{header, Method, StatusCode};
use common::{call, req, test_app, user};
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrations = "../../migrations")]
async fn gains_cover_taxable_accounts_only_in_canadian_dollars(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    sqlx::query("INSERT INTO fx_rates (date, usd_cad) VALUES ('2024-01-02', 1.30), ('2024-06-03', 1.40)").execute(&db).await.unwrap();
    let (_, taxable) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "Margin", "kind": "NON_REG"}))).await;
    let (_, tfsa) = call(&app, Method::POST, "/api/accounts", &ada, Some(json!({"name": "TFSA", "kind": "TFSA"}))).await;
    for (acct, date, kind, units, amount) in [
        (&taxable, "2024-01-02", "BUY", Some("10"), "1000"),
        (&taxable, "2024-06-03", "SELL", Some("4"), "600"),
        (&taxable, "2024-06-04", "DIVIDEND", None, "10"),
        (&tfsa, "2024-01-02", "BUY", Some("10"), "1000"),
        (&tfsa, "2024-06-03", "SELL", Some("10"), "5000"), // sheltered: never reported
    ] {
        let (status, body) = call(&app, Method::POST, "/api/transactions", &ada, Some(json!({"account_id": acct["id"], "date": date, "kind": kind, "symbol": "SMH", "units": units, "amount": amount, "currency": "USD"}))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (_, g) = call(&app, Method::GET, "/api/gains", &ada, None).await;
    assert_eq!(g["sales"].as_array().unwrap().len(), 1);
    // Bought at 1.30: 10 units cost 1,300 CAD, so 4 cost 520. Sold for 600 USD at 1.40 = 840 CAD.
    assert_eq!(g["years"], json!([{"year": 2024, "proceeds_cents": 84_000, "cost_cents": 52_000, "gains_cents": 32_000, "losses_cents": 0, "net_cents": 32_000, "taxable_cents": 16_000, "dividends_cents": 1_400}]));

    let res = app.clone().oneshot(req(Method::GET, "/api/gains.csv", Some(&ada), None)).await.unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/csv; charset=utf-8");
    let body = String::from_utf8(axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
    assert_eq!(body, "Date,Symbol,Units,Proceeds,Adjusted cost base,Gain or loss\n2024-06-03,SMH,4,840.00,520.00,320.00\n");
    call(&app,Method::POST,"/api/transactions",&ada,Some(json!({"account_id":taxable["id"],"kind":"SELL","symbol":"XYZ","units":"1","amount":"5000","date":"2025-03-01"}))).await;
    let (_,g)=call(&app,Method::GET,"/api/gains",&ada,None).await;
    assert!(g["years"][0]["net_cents"].is_null());
    assert_eq!(call(&app,Method::GET,"/api/gains.csv?year=2025",&ada,None).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    let response=app.oneshot(req(Method::GET,"/api/gains.csv?year=2024",Some(&ada),None)).await.unwrap();
    assert_eq!(axum::body::to_bytes(response.into_body(),4096).await.unwrap().as_ref(),body.as_bytes());

}
