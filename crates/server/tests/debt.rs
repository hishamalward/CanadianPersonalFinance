mod common;

use axum::http::{Method, StatusCode};
use common::{call, test_app, user};
use serde_json::json;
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
