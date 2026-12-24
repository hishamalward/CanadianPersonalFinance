mod common;

use axum::{http::{Method, StatusCode}, Router};
use common::{call, req, test_app, user};
use serde_json::{json, Value};
use sqlx::PgPool;

#[sqlx::test(migrations = "../../migrations")]
async fn reconciles_both_sides_once_and_enforces_ownership(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let (_, bob) = user(&db, "bob").await;
    let day = stash_server::today(&db).await.unwrap();
    for body in [
        json!({"name":"Car","amount_cents":1200000,"updated_on":day,"terms":{
            "category":"Loan","rate":6,"frequency":12,"payment":46000,"basis":0,"variable":false,"due":day}}),
        json!({"name":"Cash","amount_cents":100000,"updated_on":day,"asset_type":"Cash"}),
    ] {
        let (status, data) = call(&app, Method::PUT,"/api/debts",&ada,Some(body)).await;
        assert_eq!(status,StatusCode::OK,"{data}");
    }
    let (_, book) = call(&app,Method::GET,"/api/debts",&ada,None).await;
    let loan = &book["accounts"][0];
    let cash = &book["accounts"][1];
    let url = format!("/api/debts/{}/activity",loan["id"]);
    let mut post = json!({"posted":day,"version":loan["version"],"cash_id":cash["id"],
        "cash_version":cash["version"],"paid":46000,"interest":6000,"fees":0,"draw":0,"closing":0});
    assert_eq!(call(&app,Method::POST,&url,&bob,Some(post.clone())).await.0,StatusCode::NOT_FOUND);
    assert_eq!(call(&app,Method::POST,&url,&ada,Some(post.clone())).await.0,StatusCode::UNPROCESSABLE_ENTITY);
    post["closing"] = json!(1160000);
    assert_eq!(call(&app,Method::POST,&url,&ada,Some(post.clone())).await.0,StatusCode::OK);
    assert_eq!(call(&app,Method::POST,&url,&ada,Some(post)).await.0,StatusCode::CONFLICT);
    let (_, export) = call(&app,Method::GET,"/api/export",&ada,None).await;
    assert_eq!(export["balance_history"][0]["net_cents"],-1106000);
    assert_eq!(export["debt_activity"].as_array().unwrap().len(),1);
    let undo = format!("/api/debts/activity/{}",export["debt_activity"][0]["id"]);
    assert_eq!(call(&app,Method::DELETE,&undo,&bob,None).await.0,StatusCode::CONFLICT);
    assert_eq!(call(&app,Method::DELETE,&undo,&ada,None).await.0,StatusCode::NO_CONTENT);
    let (_, restored) = call(&app,Method::GET,"/api/debts",&ada,None).await;
    assert_eq!(restored["accounts"][0]["amount_cents"],1200000);
    assert_eq!(restored["accounts"][1]["amount_cents"],100000);
    assert_eq!(restored["activity"],json!([]));
}

async fn book(app: &Router, cookie: &str) -> Value {
    call(app, Method::GET, "/api/debts", cookie, None).await.1
}

fn named<'a>(book: &'a Value, name: &str) -> &'a Value {
    book["accounts"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()
}

async fn post(app: &Router, cookie: &str, debt: &str, mut body: Value) -> StatusCode {
    let b = book(app, cookie).await;
    let (d, cash) = (named(&b, debt), named(&b, "Cash"));
    body["version"] = d["version"].clone();
    body["cash_id"] = cash["id"].clone();
    body["cash_version"] = cash["version"].clone();
    call(app, Method::POST, &format!("/api/debts/{}/activity", d["id"]), cookie, Some(body)).await.0
}

#[sqlx::test(migrations = "../../migrations")]
async fn identical_statements_post_and_undo_follows_revisions(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let day = stash_server::today(&db).await.unwrap();
    for body in [
        json!({"name":"Car","amount_cents":1200000,"updated_on":day,"terms":{
            "category":"Loan","rate":6,"frequency":12,"payment":46000,"basis":0,"variable":false,"due":day,"day":40}}),
        json!({"name":"Line","amount_cents":0,"updated_on":day,"terms":{"category":"Line of credit","initial":100000,
            "rate":7.5,"frequency":12,"payment":30000,"basis":365,"variable":true,"due":day}}),
        json!({"name":"Cash","amount_cents":100000,"updated_on":day,"asset_type":"Cash"}),
    ] {
        let (status, data) = call(&app, Method::PUT, "/api/debts", &ada, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{data}");
    }
    let b = book(&app, &ada).await;
    assert_eq!(named(&b, "Car")["terms"]["day"], json!(chrono::Datelike::day(&day)), "the server sets the due day, not the client");

    let draw = json!({"posted":day,"paid":0,"interest":0,"fees":0,"draw":20000});
    assert_eq!(post(&app, &ada, "Line", draw.clone()).await, StatusCode::OK);
    assert_eq!(post(&app, &ada, "Line", draw).await, StatusCode::OK, "a second identical draw is real activity");
    assert_eq!(post(&app, &ada, "Car", json!({"posted":day,"paid":46000,"interest":6000,"fees":0,"draw":0})).await, StatusCode::OK);

    let b = book(&app, &ada).await;
    assert_eq!(named(&b, "Line")["amount_cents"], 40000);
    assert_eq!(named(&b, "Cash")["amount_cents"], 94000);
    let rows = b["activity"].as_array().unwrap();
    let flags: Vec<_> = rows.iter().map(|e| (e["balance_id"].clone(), e["undoable"].as_bool().unwrap())).collect();
    let (car, line) = (named(&b, "Car")["id"].clone(), named(&b, "Line")["id"].clone());
    assert_eq!(flags, [(car, true), (line.clone(), false), (line, false)], "only the entry both balances still reflect");
    let undo = |e: &Value| format!("/api/debts/activity/{}", e["id"]);
    assert_eq!(call(&app, Method::DELETE, &undo(&rows[1]), &ada, None).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, Method::DELETE, &undo(&rows[0]), &ada, None).await.0, StatusCode::NO_CONTENT);
    let b = book(&app, &ada).await;
    assert_eq!((b["activity"].as_array().unwrap().len(), named(&b, "Car")["amount_cents"].clone()), (2, json!(1200000)));
}

#[sqlx::test(migrations = "../../migrations")]
async fn demo_loans_move_to_the_current_month(db: PgPool) {
    // Simulate a deployment seven months ago.
    for sql in [
        "UPDATE balances SET updated_on=(updated_on-interval '7 months')::date, opened=(opened-interval '7 months')::date,
            terms=terms || jsonb_build_object('due',((terms->>'due')::date-interval '7 months')::date)
            WHERE terms IS NOT NULL AND user_id IN (SELECT id FROM users WHERE is_demo)",
        "UPDATE debt_activity SET posted=(posted-interval '7 months')::date, previous_date=(previous_date-interval '7 months')::date
            WHERE user_id IN (SELECT id FROM users WHERE is_demo)",
    ] {
        sqlx::query(sql).execute(&db).await.unwrap();
    }
    let (first, next): (chrono::NaiveDate, chrono::NaiveDate) = sqlx::query_as("SELECT d, (d+interval '1 month')::date
        FROM (SELECT date_trunc('month',now() AT TIME ZONE 'America/Toronto')::date AS d) x").fetch_one(&db).await.unwrap();
    let app = test_app(db.clone());
    for _ in 0..2 {
        let res = tower::ServiceExt::oneshot(app.clone(), req(Method::POST, "/auth/demo", None, None)).await.unwrap();
        let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let b = book(&app, &cookie).await;
        for a in b["accounts"].as_array().unwrap().iter().filter(|a| a["terms"].is_object()) {
            assert_eq!((a["updated_on"].clone(), a["terms"]["due"].clone()), (json!(first), json!(next)), "{a}");
        }
        assert_eq!(b["activity"][0]["posted"], json!(first), "a second login does not move the demo again");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn foreign_debts_keep_native_inputs_and_use_rounded_cad(db: PgPool) {
    let app = test_app(db.clone());
    let (_, ada) = user(&db, "ada").await;
    let day = stash_server::today(&db).await.unwrap();
    for currency in ["MYR", "CNY", "EUR", "AUD"] {
        let mut body = json!({"name":currency,"amount_cents":5000,"updated_on":day,"terms":{
            "category":"Loan","rate":0,"frequency":12,"payment":101,"basis":0,"variable":false,
            "comments":"A friend\nRepay in June","fx":{"currency":currency,"quoted":day,
                "micros":500000,"balance":10001,"initial":12000,"payment":101}}});
        assert_eq!(call(&app,Method::PUT,"/api/debts",&ada,Some(body.clone())).await.0,StatusCode::UNPROCESSABLE_ENTITY);
        body["amount_cents"] = json!(5001);
        assert_eq!(call(&app,Method::PUT,"/api/debts",&ada,Some(body)).await.0,StatusCode::OK);
        let b = book(&app,&ada).await;
        let a = named(&b,currency);
        assert_eq!(a["amount_cents"],5001);
        assert_eq!(a["terms"]["initial"],6000);
        assert_eq!(a["terms"]["payment"],51);
        assert_eq!(a["terms"]["fx"]["balance"],10001);
        assert_eq!(a["terms"]["comments"],"A friend\nRepay in June");
    }
    let (_, export) = call(&app,Method::GET,"/api/export",&ada,None).await;
    assert_eq!(export["balance_history"][0]["net_cents"],-20004);
}
